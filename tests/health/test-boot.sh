#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
BOOT_TOOL=$HERE/../../initramfs/wallview-boot
TEST_SHELL=${TEST_SHELL:-sh}
REAL_SLEEP=$(command -v sleep)
ORIGINAL_PATH=$PATH
TOOL_PATH=$PATH
FAILED=0
CURRENT=

if [ "$(id -u)" = 0 ]; then
	echo "run as an unprivileged user: wallview-boot writes /proc/sysrq-trigger and /dev/watchdog"
	exit 1
fi

if [ -n "$TEST_BUSYBOX" ]; then
	APPLETS=$(mktemp -d)
	trap 'rm -rf "$APPLETS"' EXIT
	for applet in ash cat cut dd grep head hexdump mkdir od rm sed sha1sum sha256sum sync tr wc; do
		busybox --list | grep -qx "$applet" || { echo "busybox has no $applet applet"; exit 1; }
		ln -s "$(command -v busybox)" "$APPLETS/$applet"
	done
	busybox --list | grep -qx flock && ln -s "$(command -v busybox)" "$APPLETS/flock"
	TEST_SHELL=$APPLETS/ash
	TOOL_PATH=$APPLETS:$ORIGINAL_PATH
fi

fail() {
	echo "FAIL [$CURRENT] $1"
	FAILED=$((FAILED + 1))
}

stub() {
	cat > "$ROOT/bin/$1"
	chmod +x "$ROOT/bin/$1"
}

real_paths() {
	grep -o -E '[^ "<>(=]*(/proc/[^ "<>);]*|/dev/watchdog|/dev/kmsg|/dev/\$|/sys/class/block|/sys/kernel/reboot|/run/wallview)' "$1" |
		grep -v -e "^$ROOT/" -e '^/proc/\$child/stat$' -e '^/proc/sys/vm/drop_caches$'
}

legacy_partition() {
	name=mmcblk0p$1
	dir=sys/class/block/$name
	mkdir -p "$dir"
	printf 'PARTNAME=%s\nDEVNAME=%s\n' "$2" "$name" > "$dir/uevent"
	echo "$3" > "$dir/start"
	echo "$4" > "$dir/size"
	[ -f "dev/$name" ] || truncate -s 8192 "dev/$name"
}

put_bytes() {
	printf '%b' "$3" | dd of="dev/mmcblk0p$1" bs=1 seek="$2" conv=notrunc 2>/dev/null
}

legacy_fixture() {
	legacy_partition 3 misc 32768 8192
	legacy_partition 7 recovery 204800 131072
	legacy_partition 8 backup 335872 229376
	legacy_partition 10 cache 573440 786432
	legacy_partition 11 system 1359872 3145728
	legacy_partition 12 metadata 4505600 32768
	legacy_partition 19 stback 5883904 2097152
	echo 'rdinit=/init wallview.slot=primary' > proc/cmdline
	for slot in 10 11 19; do truncate -s 67110400 "dev/mmcblk0p$slot"; done
	put_bytes 10 0 'ANDROID!'
	put_bytes 10 36 '\000\010\000\000'
	put_bytes 10 64 'rdinit=/init'
	put_bytes 10 67109888 '\342\341\365\340'
	put_bytes 11 1080 '\123\357'
}

setup() {
	CURRENT=$1
	ROOT=$(mktemp -d)
	cd "$ROOT" || exit 1
	mkdir -p bin proc sys/kernel/reboot sys/class/block/mmcblk0p3 dev run/wallview stub
	echo "1000.00 0.00" > proc/uptime
	echo "/dev/root / erofs ro 0 0" > proc/mounts
	printf 'PARTNAME=misc\nDEVNAME=mmcblk0p3\n' > sys/class/block/mmcblk0p3/uevent
	dd if=/dev/zero of=dev/mmcblk0p3 bs=512 count=2048 2>/dev/null
	legacy_fixture
	: > dev/kmsg
	echo warm > sys/kernel/reboot/mode
	: > proc/sysrq-trigger
	: > calls
	sed -e "s|> */dev/kmsg|>> /dev/kmsg|g" \
		-e "s|/dev/kmsg|$ROOT/dev/kmsg|g" \
		-e "s|/dev/watchdog|$ROOT/dev/watchdog|g" \
		-e "s|/dev/\\\$|$ROOT/dev/\$|g" \
		-e "s|/proc/sysrq-trigger|$ROOT/proc/sysrq-trigger|g" \
		-e "s|/proc/cmdline|$ROOT/proc/cmdline|g" \
		-e "s|/proc/sys/vm/drop_caches|$ROOT/drop_caches|g" \
		-e "s|/tmp/promote.img|$ROOT/promote.img|g" \
		-e 's/\[ -b /[ -f /g' \
		-e "s|/proc/uptime|$ROOT/proc/uptime|g" \
		-e "s|/proc/mounts|$ROOT/proc/mounts|g" \
		-e "s|/proc/\\[0-9\\]\\*/comm|$ROOT/proc/[0-9]*/comm|g" \
		-e "s|/proc/\\\$1/|$ROOT/proc/\$1/|g" \
		-e "s|/sys/class/block|$ROOT/sys/class/block|g" \
		-e "s|/sys/kernel/reboot|$ROOT/sys/kernel/reboot|g" \
		-e "s|/run/wallview|$ROOT/run/wallview|g" \
		-e "s|conv=\([a-z,]*\)|conv=\1,notrunc|g" \
		"$BOOT_TOOL" > bin/wallview-boot
	if [ -n "$TEST_BUSYBOX" ]; then
		{
			echo '#!/bin/sh'
			echo "sleep() { \"$ROOT/bin/sleep\" \"\$@\"; }"
			sed 1d bin/wallview-boot
		} > bin/wallview-boot.busybox
		mv bin/wallview-boot.busybox bin/wallview-boot
	fi
	if real_paths bin/wallview-boot; then
		echo "the copy of wallview-boot still names the paths above, not running it"
		exit 1
	fi
	stub reboot <<EOF
#!/bin/sh
echo "reboot \$*" >> "$ROOT/calls"
EOF
	stub dmesg <<EOF
#!/bin/sh
cat "$ROOT/stub/dmesg" 2>/dev/null
EOF
	stub sync <<EOF
#!/bin/sh
EOF
	stub pidof <<EOF
#!/bin/sh
echo "pidof \$*" >> "$ROOT/calls"
exit 1
EOF
	stub sleep <<EOF
#!/bin/sh
case "\$1" in
60 | 120) echo "sleep \$1" >> "$ROOT/calls"; exit 0 ;;
esac
exec "$REAL_SLEEP" "\$@"
EOF
	stub wallview-log <<EOF
#!/bin/sh
echo "wallview-log \$*" >> "$ROOT/calls"
echo "<15>stub: wallview-log \$1" >> "$ROOT/dev/kmsg"
if [ -e "$ROOT/stub/log-hangs" ]; then
	echo \$\$ > "$ROOT/stub/log-pid"
	exec "$REAL_SLEEP" 30
fi
exit 0
EOF
	PATH=$ROOT/bin:$ORIGINAL_PATH
	export PATH
	guarded="reboot sync sleep pidof"
	if [ -n "$TEST_BUSYBOX" ]; then
		guarded="reboot sync pidof"
		"$TEST_SHELL" -c "$(sed -n 2p bin/wallview-boot); sleep 60"
		if [ "$(cat calls)" != "sleep 60" ]; then
			echo "$TEST_SHELL does not run the sleep stub, not running wallview-boot"
			exit 1
		fi
		: > calls
	fi
	for command in $guarded; do
		if [ "$("$TEST_SHELL" -c "command -v $command")" != "$ROOT/bin/$command" ]; then
			echo "$TEST_SHELL does not run $command from PATH, not running wallview-boot"
			exit 1
		fi
	done
}

feeder() {
	"$REAL_SLEEP" 60 &
	pid=$!
	echo "$pid" >> "$ROOT/stub/feeders"
	mkdir -p "$ROOT/proc/$pid"
	echo "$1" > "$ROOT/proc/$pid/comm"
	echo "$pid ($1) ${2:-S} 1 $pid $pid 0 -1" > "$ROOT/proc/$pid/stat"
	FEEDER=$pid
}

alive() {
	state=$(ps -o stat= -p "$1")
	[ -n "$state" ] && [ "${state#Z}" = "$state" ]
}

armed() {
	grep -E '^<[0-9]+>wallview-watchdog: ' "$ROOT/dev/kmsg"
}

expect_armed() {
	[ "$(armed)" = "$1" ] || fail "arming '$(armed)', expected '$1'"
}

teardown() {
	if [ -s "$ROOT/stub/feeders" ]; then
		while read -r pid; do
			kill -9 "$pid" 2>/dev/null
			wait "$pid" 2>/dev/null
		done < "$ROOT/stub/feeders"
	fi
	if [ -s "$ROOT/stub/log-pid" ]; then
		kill -9 "$(cat "$ROOT/stub/log-pid")" 2>/dev/null
	fi
	cd /
	rm -rf "$ROOT"
}

boot() {
	PATH=$ROOT/bin:$TOOL_PATH "$TEST_SHELL" "$ROOT/bin/wallview-boot" "$@" > "$ROOT/out" 2>&1
	STATUS=$?
	"$REAL_SLEEP" 0.3
}

sector() {
	dd if="$ROOT/dev/mmcblk0p3" bs=512 skip="$1" count=1 2>/dev/null | tr -d '\0'
}

set_sector() {
	printf '%s' "$2" | dd of="$ROOT/dev/mmcblk0p3" bs=512 seek="$1" count=1 conv=sync,notrunc 2>/dev/null
}

expect_status() {
	[ "$STATUS" = "$1" ] || fail "status $STATUS, expected $1 ($(cat "$ROOT/out"))"
}

expect_call() {
	grep -qx -- "$1" "$ROOT/calls" || fail "expected call '$1', calls: $(cat "$ROOT/calls")"
}

logged() {
	grep -E '^<[0-9]+>wallview-(reboot|tries): ' "$ROOT/dev/kmsg"
}

expect_kmsg() {
	[ "$(logged)" = "$1" ] || fail "kernel log '$(logged)', expected '$1'"
}

line_of() {
	grep -n -- "$1" "$ROOT/calls" | head -n 1 | cut -d: -f1
}

expect_before() {
	first=$(line_of "$1")
	second=$(line_of "$2")
	[ -n "$first" ] && [ -n "$second" ] && [ "$first" -lt "$second" ] || fail "'$1' did not come before '$2'"
}

setup "a supervisor reboot names the supervisor and leaves a marker before arming"
boot reboot --health 3 "Wi-Fi fast for 1300 s (no IPv4 address)"
expect_status 0
expect_kmsg "<13>wallview-reboot: by=wallview-health reason=Wi-Fi fast for 1300 s (no IPv4 address)"
expect_call "wallview-log shutdown --by wallview-health Wi-Fi fast for 1300 s (no IPv4 address)"
kmsg_line=$(grep -n 'stub: wallview-log shutdown' "$ROOT/dev/kmsg" | cut -d: -f1)
armed_line=$(grep -n 'wallview-watchdog: ' "$ROOT/dev/kmsg" | cut -d: -f1)
[ -n "$kmsg_line" ] && [ -n "$armed_line" ] && [ "$kmsg_line" -lt "$armed_line" ] ||
	fail "the shutdown marker did not come before the arming"
expect_call "sleep 60"
expect_before "^wallview-log shutdown" "^reboot"
expect_call "reboot "
[ "$(sector 2045)" = "WALLVIEW-HEALTH=3" ] || fail "health counter '$(sector 2045)'"
teardown

setup "any other reboot is requested by wallview-boot"
echo "100.00 0.00" > "$ROOT/proc/uptime"
: > "$ROOT/proc/mounts"
boot reboot --force install-panel
expect_status 0
expect_kmsg "<13>wallview-reboot: by=wallview-boot reason=install-panel"
expect_call "wallview-log shutdown --by wallview-boot install-panel"
expect_call "reboot -f"
teardown

mode() {
	[ "$(cat "$ROOT/sys/kernel/reboot/mode")" = "$1" ] || fail "reboot mode '$(cat "$ROOT/sys/kernel/reboot/mode")', expected '$1'"
}

setup "a manual reboot in the rescue system is planned and goes through the RK809"
echo "rootfs / rootfs rw 0 0" > "$ROOT/proc/mounts"
boot reboot --force rescue
expect_status 0
grep -qx "reboot -f" "$ROOT/calls" || fail "no forced reboot"
mode cold
[ ! -e "$ROOT/run/wallview/unplanned-restart" ] || fail "a manual reboot is marked as unplanned"
teardown

setup "a supervisor reboot stays a reset of the SoC"
echo "rootfs / rootfs rw 0 0" > "$ROOT/proc/mounts"
boot reboot --force --health 2 "display stuck"
expect_status 0
mode warm
[ -e "$ROOT/run/wallview/unplanned-restart" ] || fail "a supervisor reboot is not marked as unplanned"
teardown

setup "a reboot after a thermal emergency stays a reset of the SoC"
echo "rootfs / rootfs rw 0 0" > "$ROOT/proc/mounts"
echo "reboot: HARDWARE PROTECTION reboot (Temperature too high)" > "$ROOT/stub/dmesg"
boot reboot --force rescue
expect_status 0
mode warm
teardown

setup "init arms the watchdog before it plans the restart"
awk '/^arm_at_shutdown\(\)/,/^}/' "$ROOT/bin/wallview-boot" | grep -A 1 -x "	arm_watchdog shutdown" | grep -qx "	plan_restart" ||
	fail "the shutdown action does not arm first and then plan the restart"
teardown

setup "a refused reboot leaves neither a requester line nor a marker"
echo "100.00 0.00" > "$ROOT/proc/uptime"
boot reboot --health 1 "Wi-Fi fast"
expect_status 75
echo "1000.00 0.00" > "$ROOT/proc/uptime"
echo 2000 > "$ROOT/run/wallview/no-reboot"
boot reboot "slot write"
expect_status 75
rm "$ROOT/run/wallview/no-reboot"
touch "$ROOT/run/wallview/health-off-persistent"
boot reboot --health 1 "Wi-Fi fast"
expect_status 75
expect_kmsg ""
[ -s "$ROOT/calls" ] && fail "refused reboot ran: $(cat "$ROOT/calls")"
teardown

setup "a hanging log tool holds the reboot up for at most 5 s"
touch "$ROOT/stub/log-hangs"
started=$(date +%s)
boot reboot --force "hang test"
elapsed=$(($(date +%s) - started))
expect_status 0
expect_call "reboot "
[ "$elapsed" -ge 4 ] && [ "$elapsed" -le 8 ] || fail "reboot after $elapsed s"
teardown

setup "without the log tool the reboot goes on"
rm "$ROOT/bin/wallview-log"
boot reboot --force rescue
expect_status 0
expect_kmsg "<13>wallview-reboot: by=wallview-boot reason=rescue"
expect_call "reboot "
teardown

setup "control characters in the reason cannot add kernel log lines"
boot reboot --force "$(printf 'one\ntwo\tthree\r')"
expect_status 0
expect_kmsg "<13>wallview-reboot: by=wallview-boot reason=onetwothree"
expect_call "wallview-log shutdown --by wallview-boot onetwothree"
: > "$ROOT/dev/kmsg"
boot reboot --force 'one\ntwo\c'
[ "$(logged)" = '<13>wallview-reboot: by=wallview-boot reason=one\ntwo\c' ] ||
	fail "a backslash in the reason changed the line ($(logged | wc -l) lines)"
teardown

setup "a reboot that resets the counter logs the reset after the requester"
set_sector 2046 "WALLVIEW-TRIES=1"
boot reboot --health 1 --reset-tries "display stuck"
expect_status 0
expect_kmsg "<13>wallview-reboot: by=wallview-health reason=display stuck
<13>wallview-tries: reset"
reset_line=$(grep -n 'wallview-tries: reset' "$ROOT/dev/kmsg" | cut -d: -f1)
armed_line=$(grep -n 'wallview-watchdog: ' "$ROOT/dev/kmsg" | cut -d: -f1)
[ -n "$reset_line" ] && [ -n "$armed_line" ] && [ "$reset_line" -lt "$armed_line" ] ||
	fail "the watchdog was armed before the counter write"
teardown

setup "a busy metadata lock skips only the supervisor counter reset"
set_sector 2046 "WALLVIEW-TRIES=2"
exec 8< dev/mmcblk0p12
flock -xn 8 || fail "could not hold the state lock"
boot reboot --health 1 --reset-tries "display stuck"
exec 8<&-
expect_status 0
expect_call "reboot "
[ "$(sector 2046)" = "WALLVIEW-TRIES=2" ] || fail "counter changed"
[ "$(sector 2045)" = "WALLVIEW-HEALTH=1" ] || fail "health counter missing"
teardown

setup "a reboot kills both feeders, not zombies or other processes"
feeder watchdog
watchdog=$FEEDER
feeder wallview-guard
guard=$FEEDER
feeder wallview-guard Z
leader=$FEEDER
mkdir -p "$ROOT/proc/$leader/task/1" "$ROOT/proc/$leader/task/2"
feeder watchdog Z
zombie=$FEEDER
feeder watchdogd
other=$FEEDER
boot reboot --force arm-test
expect_status 0
alive "$watchdog" && fail "the watchdog daemon is still running"
alive "$guard" && fail "the guard is still running"
alive "$leader" && fail "a zombie leader with live threads is still running"
alive "$zombie" || fail "a zombie feeder was killed"
alive "$other" || fail "a process named watchdogd was killed"
armed | grep -q "killed watchdog $watchdog" || fail "arming '$(armed)' does not name the daemon"
armed | grep -q "killed wallview-guard $guard" || fail "arming '$(armed)' does not name the guard"
armed | grep -q "^<14>wallview-watchdog: armed, .* (wallview-boot)$" || fail "arming '$(armed)' does not name wallview-boot"
[ -s "$ROOT/run/wallview/watchdog-armed" ] || fail "no armed marker after killing the feeders"
grep -q '^pidof' "$ROOT/calls" && fail "pidof was run"
teardown

setup "without a feeder or a device the reboot is not armed and leaves no marker"
boot reboot --force no-feeder
expect_status 0
expect_armed "<14>wallview-watchdog: not armed, no device (wallview-boot)"
[ -e "$ROOT/run/wallview/watchdog-armed" ] && fail "armed marker without arming"
expect_call "reboot "
teardown

setup "without a feeder the reboot opens and closes the device and leaves a marker"
ln -s /dev/null "$ROOT/dev/watchdog"
boot reboot --force open-close
expect_status 0
expect_armed "<14>wallview-watchdog: armed, opened and closed (wallview-boot)"
[ -s "$ROOT/run/wallview/watchdog-armed" ] || fail "no armed marker after opening the device"
teardown

setup "a second arming without a feeder reports the earlier one"
ln -s /dev/null "$ROOT/dev/watchdog"
echo 900 > "$ROOT/run/wallview/watchdog-armed"
boot reboot --force again
expect_status 0
expect_armed "<14>wallview-watchdog: already armed (wallview-boot)"
[ "$(cat "$ROOT/run/wallview/watchdog-armed")" = 900 ] || fail "the armed marker was rewritten"
teardown

setup "arm runs only from init"
feeder watchdog
watchdog=$FEEDER
boot arm
expect_status 2
alive "$watchdog" || fail "arm outside init killed the daemon"
expect_armed ""
teardown

setup "confirm writes the reset, then logs it"
set_sector 2046 "WALLVIEW-TRIES=1"
boot confirm
expect_status 0
[ "$(sector 2046)" = "WALLVIEW-TRIES=0" ] || fail "counter '$(sector 2046)'"
expect_kmsg "<13>wallview-tries: reset"
teardown

setup "confirm with a pending rescue boot logs nothing"
set_sector 2046 "WALLVIEW-TRIES=99"
boot confirm
expect_status 0
[ "$(sector 2046)" = "WALLVIEW-TRIES=99" ] || fail "counter '$(sector 2046)'"
expect_kmsg ""
teardown

setup "reset logs the reset"
set_sector 2046 "WALLVIEW-TRIES=7"
boot reset
expect_status 0
[ "$(sector 2046)" = "WALLVIEW-TRIES=0" ] || fail "counter '$(sector 2046)'"
expect_kmsg "<13>wallview-tries: reset"
teardown

setup "a failed counter write fails and logs no reset"
set_sector 2046 "WALLVIEW-TRIES=1"
chmod 444 "$ROOT/dev/mmcblk0p3"
boot confirm
[ "$STATUS" != 0 ] || fail "confirm succeeded without writing"
boot reset
[ "$STATUS" != 0 ] || fail "reset succeeded without writing"
expect_kmsg ""
teardown

setup "an unwritable kernel log does not fail the reset"
set_sector 2046 "WALLVIEW-TRIES=1"
chmod 444 "$ROOT/dev/kmsg"
boot confirm
expect_status 0
[ "$(sector 2046)" = "WALLVIEW-TRIES=0" ] || fail "counter '$(sector 2046)'"
teardown

setup "legacy writes refuse A/B and ambiguous media"
mkdir -p repo/tools repo/initramfs
cp "$HERE/../../tools/install-panel.sh" repo/tools/
cp bin/wallview-boot repo/initramfs/
printf 'ANDROID!test image' > image
checksum=$(sha256sum image | cut -d' ' -f1)
set_sector 2046 'WALLVIEW-TRIES=2'
set_sector 0 'boot-recovery'
set_sector 32 'second-copy'
echo 'rootfs / rootfs rw 0 0' > proc/mounts
stub ssh <<'EOF'
#!/bin/sh
for command do :; done
case "$command" in
legacy_layout\(\)*)
	echo probe >> ssh.calls
	[ ! -f stub/no-response ] || exit 0
	sh -c "$command"
	;;
'cat > /tmp/wallview-boot') echo tool >> ssh.calls; cat > stub/tool ;;
'grep -q " / erofs " /proc/mounts') [ -f stub/rescue ] ;;
'sh /tmp/wallview-boot rescue') echo rescue >> ssh.calls ;;
*'reboot --force install-panel'*) echo reboot >> ssh.calls; echo 'rauc.slot=A wallview.slot=primary' > proc/cmdline ;;
true) ;;
'cat > /tmp/install.img') echo image >> ssh.calls; cat > stub/upload ;;
'sh /tmp/wallview-boot install '*) echo install >> ssh.calls ;;
*) echo unexpected >> ssh.calls; exit 1 ;;
esac
EOF
stub sleep <<'EOF'
#!/bin/sh
exit 0
EOF
refuse_boot() {
	if PATH=$ROOT/bin:$TOOL_PATH "$TEST_SHELL" "$ROOT/bin/wallview-boot" "$@" > out 2>&1 || ! grep -q 'legacy layout' out; then
		fail "$layout: $* did not refuse the layout ($(head -c 100 out))"
	fi
}
for layout in cache-header cache-root split-disk slot golden test no-role second-record slot-a slot-b patched unknown short duplicate geometry decoder locked; do
	echo 'rdinit=/init wallview.slot=golden' > proc/cmdline
	case $layout in
	cache-header) put_bytes 10 0 'X' ;;
	cache-root) put_bytes 10 67109888 'X' ;;
	split-disk)
		truncate -s 67110400 dev/mmcblk1p19
		mv sys/class/block/mmcblk0p19 sys/class/block/mmcblk1p19
		printf 'PARTNAME=stback\nDEVNAME=mmcblk1p19\n' > sys/class/block/mmcblk1p19/uevent
		;;
	slot) echo 'rauc.slot=A wallview.slot=primary' > proc/cmdline ;;
	no-role) echo 'rdinit=/init' > proc/cmdline ;;
	locked) exec 8< dev/mmcblk0p12; flock -xn 8 || fail "could not hold the state lock" ;;
	golden) put_bytes 12 0 'WVAB' ;;
	test) echo 'wallview.test=1 wallview.slot=primary' > proc/cmdline ;;
	second-record) put_bytes 12 4096 'WVAB' ;;
	slot-a) put_bytes 19 0 'ANDROID!' ;;
	slot-b) put_bytes 11 67109888 '\342\341\365\340' ;;
	patched) put_bytes 10 64 'rauc.slot=A ' ;;
	unknown) put_bytes 11 1080 '\000\000' ;;
	short) truncate -s 4097 dev/mmcblk0p12 ;;
	geometry) echo 1 > sys/class/block/mmcblk0p10/start ;;
	decoder) printf '#!/bin/sh\nexit 1\n' > bin/hexdump; chmod +x bin/hexdump ;;
	duplicate) mkdir -p sys/class/block/mmcblk1p3; cp sys/class/block/mmcblk0p3/uevent sys/class/block/mmcblk1p3/uevent ;;
	esac
	sha256sum dev/mmcblk* > before
	for target in loader primary golden; do
		refuse_boot install "$target" image "$checksum"
		: > ssh.calls
		if IMAGE=$ROOT/image bash repo/tools/install-panel.sh example "$target" > out 2>&1 || [ "$(cat ssh.calls)" != probe ]; then
			fail "$layout: host $target did not stop at the read-only probe ($(cat ssh.calls))"
		fi
	done
	for command in promote android linux rescue reset confirm; do
		refuse_boot "$command"
		case "$command" in
		linux) grep -q 'leave the BCB unchanged' out || fail "missing BCB warning" ;;
		rescue | reset) grep -q 'wallview-state --admin tries 99.*wallview-state --admin tries 0' out || fail "missing A/B alternatives" ;;
		esac
	done
	refuse_boot reboot --force --reset-tries legacy
	sha256sum -c --status before || fail "$layout: disk changed"
	[ "$(sector 2046)" = 'WALLVIEW-TRIES=2' ] || fail "$layout: counter changed"
	if [ -e run/wallview/no-reboot ] || [ -s calls ] || [ -s proc/sysrq-trigger ]; then fail "$layout: reboot or hold attempted"; fi
	if [ "$layout" = locked ]; then exec 8<&-; fi
	rm -f bin/hexdump
	rm -rf sys/class/block/mmcblk1p3 sys/class/block/mmcblk1p19 dev/mmcblk1p19
	rm -f dev/mmcblk0p10 dev/mmcblk0p11 dev/mmcblk0p12 dev/mmcblk0p19
	legacy_fixture
done
layout=standalone-erofs
put_bytes 11 1080 '\000\000'
put_bytes 11 1024 '\342\341\365\340'
refuse_boot android
[ "$(sector 0)" = boot-recovery ] || fail "BCB cleared without ext4"
: > ssh.calls
IMAGE=$ROOT/image bash repo/tools/install-panel.sh example 'primary extra' > out 2>&1 && fail "an invalid target was accepted"
[ ! -s ssh.calls ] || fail "an invalid target reached SSH"
touch stub/no-response
IMAGE=$ROOT/image bash repo/tools/install-panel.sh example primary > out 2>&1 && fail "an empty probe reply allowed upload"
[ "$(cat ssh.calls)" = probe ] || fail "an empty reply did not stop the host"
rm stub/no-response
: > ssh.calls
IMAGE=$ROOT/image bash repo/tools/install-panel.sh example golden > out 2>&1 || fail "legacy host install refused: $(cat out)"
[ "$(tr '\n' ' ' < ssh.calls)" = "probe tool image install " ] || fail "legacy host call order: $(cat ssh.calls)"
cmp -s image stub/upload || fail "legacy image was not uploaded"
: > ssh.calls
touch stub/rescue
IMAGE=$ROOT/image bash repo/tools/install-panel.sh example primary > out 2>&1 && fail "a changed layout after reboot allowed upload"
[ "$(tr '\n' ' ' < ssh.calls)" = "probe tool rescue reboot probe " ] || fail "no second probe before re-upload: $(cat ssh.calls)"
echo 'wallview.slot=golden' > proc/cmdline
boot install golden image "$checksum"
expect_status 0
[ "$(head -c 18 dev/mmcblk0p8)" = 'ANDROID!test image' ] || fail "legacy golden write failed"
teardown

REAL_DD=$(PATH=$TOOL_PATH; command -v dd)
REAL_HEXDUMP=$(PATH=$TOOL_PATH; command -v hexdump)
REAL_HEAD=$(PATH=$TOOL_PATH; command -v head)

make_image() {
	python3 -I "$ROOT/mkimage.py" "$HERE/../../tools" "$@" || fail "no test image"
}

ab_setup() {
	setup "$1"
	cat > mkimage.py <<'EOF'
import struct
import sys

sys.dont_write_bytecode = True
tools, out, *options = sys.argv[1:]
sys.path.insert(0, tools)
import mkbootimg

values = {"tree": "vendor", "kernel": "5000", "ramdisk": "3000", "block": "13", "entries": "1"}
patches = []
for option in options:
    key, value = option.split("=", 1)
    if key in ("patch", "raw"):
        patches.append((key, value))
    else:
        values[key] = value
model = b"Sonoff NSPanel Pro" if values["tree"] == "mainline" else b"Rockchip PX30 evb ddr3 board"
magic = b"\0\0\0\0" if values["tree"] == "nomagic" else b"\xd0\x0d\xfe\xed"
tree = magic + b"\0" * 36 + b"model\0" + model + b"\0" + b"t" * 900
if values["tree"] == "other":
    tree = tree[:-1] + b"u"
entries = [("rk-kernel.dtb", tree)] + [(f"logo{i}.bmp", b"l" * 600) for i in range(int(values["entries"]) - 1)]
second = bytearray(mkbootimg.make_resource(entries))
block = int(values["block"])
if block != 13:
    second[13 * 512:13 * 512] = bytes((block - 13) * 512)
    struct.pack_into("<I", second, 512 + 260, block)
kernel = b"k" * int(values["kernel"])
ramdisk = b"r" * int(values["ramdisk"])
image = bytearray(mkbootimg.make_boot_image(kernel, ramdisk, bytes(second), "rdinit=/init"))


def apply(kind):
    for key, value in patches:
        if key == kind:
            offset, data = value.split(":")
            data = bytes.fromhex(data)
            image[int(offset):int(offset) + len(data)] = data


apply("patch")
parts, offset = [], 2048
for field in (8, 16, 24):
    size = struct.unpack_from("<I", image, field)[0]
    parts.append(bytes(image[offset:offset + size]))
    offset += size + (-size) % 2048
image[576:608] = mkbootimg.boot_id(*parts)
apply("raw")
open(out, "wb").write(image)
EOF
	make_image loader.img
	make_image boot.img kernel=9000 ramdisk=2000 entries=12
	stub dd <<EOF
#!/bin/sh
target=
seek=
for argument do
	case \$argument in
	of=$ROOT/dev/mmcblk0p3) target=misc ;;
	seek=*) seek=\${argument#seek=} ;;
	esac
done
[ "\$target" = misc ] || exec "$REAL_DD" "\$@"
echo "\$seek" >> "$ROOT/writes"
fault=
at=
[ ! -f "$ROOT/stub/dd-fault" ] || read -r fault at < "$ROOT/stub/dd-fault"
[ "\$at" = "\$seek" ] || fault=
case \$fault in
drop) cat > /dev/null; exit 0 ;;
error) cat > /dev/null; exit 1 ;;
cut) "$REAL_DD" "\$@"; kill -9 \$PPID; exit 0 ;;
short) cat > /dev/null; printf boot-recovery | "$REAL_DD" "\$@"; exit 0 ;;
tail) "$REAL_DD" "\$@"; printf x | "$REAL_DD" of="$ROOT/dev/mmcblk0p3" bs=1 seek=\$((seek * 2048 + 2047)) conv=notrunc; exit 0 ;;
esac
exec "$REAL_DD" "\$@"
EOF
	stub hexdump <<EOF
#!/bin/sh
for last do :; done
if [ -f "$ROOT/stub/bad-read" ] && grep -qx "\$3 \${last##*/}" "$ROOT/stub/bad-read"; then
	exit 1
fi
if [ -f "$ROOT/stub/short-read" ]; then
	while read -r offset device kind; do
		[ "\$offset \$device" = "\$3 \${last##*/}" ] || continue
		[ "\$kind" = nothing ] || "$REAL_HEXDUMP" "\$@" | head -c 1000
		exit 0
	done < "$ROOT/stub/short-read"
fi
exec "$REAL_HEXDUMP" "\$@"
EOF
	ab_media
}

use_loader() {
	cp "$1" dev/mmcblk0p7
	printf 'left over from an older loader' >> dev/mmcblk0p7
	LOADER_SHA=$(sha256sum "$1" | cut -d' ' -f1)
}

ab_media() {
	rm -rf dev/mmcblk* sys/class/block/mmcblk* drop_caches stub/bad-read stub/short-read stub/dd-fault
	mkdir -p sys/class/block/mmcblk0p3
	dd if=/dev/zero of=dev/mmcblk0p3 bs=512 count=2048 2>/dev/null
	legacy_fixture
	legacy_partition 6 boot 139264 65536
	echo 'rauc.slot=A rdinit=/init wallview.slot=primary' > proc/cmdline
	put_bytes 12 0 WVAB
	put_bytes 12 4096 WVAB
	use_loader loader.img
	cp boot.img dev/mmcblk0p6
	: > writes
}

loader_with() {
	ab_media
	make_image variant.img "$@"
	use_loader variant.img
}

on_golden() {
	echo 'rdinit=/init wallview.slot=golden' > proc/cmdline
}

misc_put() {
	printf '%b' "$2" | dd of=dev/mmcblk0p3 bs=1 seek="$1" conv=notrunc 2>/dev/null
}

misc_surroundings() {
	LC_ALL=C tr '\0' x < /dev/zero | head -c 1048576 > dev/mmcblk0p3
	for block in 0 8; do
		dd if=/dev/zero of=dev/mmcblk0p3 bs=2048 seek="$block" count=1 conv=notrunc 2>/dev/null
	done
	set_sector 2046 'WALLVIEW-TRIES=2'
}

expect_writes() {
	[ "$(tr '\n' ' ' < writes)" = "$1" ] || fail "writes '$(tr '\n' ' ' < writes)', expected '$1'"
}

long_command() {
	printf boot-recovery
	head -c 51 /dev/zero
	printf 'recovery\n'
}

put_short() {
	misc_put "$1" boot-recovery
}

put_long() {
	long_command | dd of=dev/mmcblk0p3 bs=1 seek="$1" conv=notrunc 2>/dev/null
}

expect_long() {
	cp dev/mmcblk0p3 misc.expected
	for seek; do
		long_command | dd of=misc.expected bs=1 seek="$seek" conv=notrunc 2>/dev/null
	done
}

checked() {
	cp dev/mmcblk0p3 misc.before
	: > writes
	boot linux --check "$LOADER_SHA"
	expect_status 0
	grep -qx 'check passed; nothing written' out || fail "$1: '$(cat out)'"
	grep -qx "misc at offset 0: $2" out || fail "$1: offset 0 is not reported as $2"
	grep -qx "misc at offset 16384: $3" out || fail "$1: offset 16384 is not reported as $3"
	cmp -s misc.before dev/mmcblk0p3 && [ ! -s writes ] || fail "$1: --check wrote misc"
}

restored() {
	: > writes
	boot linux "$LOADER_SHA"
	expect_status 0
	grep -q '^boot command: ok' out || fail "$1: '$(cat out)'"
	cmp -s misc.expected dev/mmcblk0p3 || fail "$1: misc is not the old one with the two commands"
	expect_writes "$2"
}

refused() {
	reason=$1
	shift
	[ $# -gt 0 ] || set -- "$LOADER_SHA"
	cp dev/mmcblk0p3 misc.before
	: > writes
	boot linux "$@"
	expect_status 1
	grep -qF -- "refusing linux: $reason; nothing written" out || fail "expected '$reason': '$(tail -n 3 out)'"
	cmp -s misc.before dev/mmcblk0p3 && [ ! -s writes ] || fail "$reason: misc was written"
	! grep -qF -- "$LOADER_SHA" out || fail "$reason: the output suggests the current SHA-256"
}

ab_setup "A/B: the boot command is restored in slot A, slot B and golden, and nothing else changes"
for system in A B golden; do
	ab_media
	case $system in
	golden) on_golden ;;
	*) echo "rauc.slot=$system rdinit=/init wallview.slot=primary" > proc/cmdline ;;
	esac
	misc_surroundings
	expect_long 0 16384
	restored "$system" "8 0 "
done
teardown

ab_setup "A/B: only a missing place is written, in the long form, and nothing when both are there"
for form in short long; do
	ab_media
	put_$form 0
	expect_long 16384
	restored "$form at 0, offset 16384 missing" "8 "
	ab_media
	put_$form 16384
	expect_long 0
	restored "$form at 16384, offset 0 missing" "0 "
done
for first in short long; do
	for second in short long; do
		ab_media
		put_$first 0
		put_$second 16384
		expect_long
		restored "$first and $second" ""
		grep -qx 'boot command: ok, nothing to do' out || fail "$first and $second: '$(cat out)'"
		boot status
		grep -qx 'boot command: ok' out || fail "$first and $second: status '$(grep 'boot command' out)'"
	done
done
refused "the loader image in recovery does not have the given SHA-256" "$(printf '%064d' 0)"
teardown

ab_setup "A/B: the whole command reaches misc even when it comes through the pipe in parts"
stub head <<EOF
#!/bin/sh
case "\$*" in */dev/zero) "$REAL_SLEEP" 0.5 ;; esac
exec "$REAL_HEAD" "\$@"
EOF
misc_surroundings
expect_long 0 16384
restored "slow writer" "8 0 "
teardown

ab_setup "A/B: a failing part of the writer leaves an accepted form that a second run finishes"
misc_surroundings
cp dev/mmcblk0p3 misc.expected
printf boot-recovery | dd of=misc.expected bs=1 seek=16384 conv=notrunc 2>/dev/null
stub head <<EOF
#!/bin/sh
case "\$*" in *"51 /dev/zero") exit 1 ;; esac
exec "$REAL_HEAD" "\$@"
EOF
: > writes
boot linux "$LOADER_SHA"
expect_status 3
expect_writes "8 "
cmp -s misc.expected dev/mmcblk0p3 || fail "not exactly the short command at offset 16384"
rm bin/head
expect_long 0
restored "second run" "0 "
teardown

ab_setup "A/B: linux --check makes every check and never writes"
for system in A golden; do
	for first in command empty; do
		for second in command empty; do
			ab_media
			[ "$system" = A ] || on_golden
			misc_surroundings
			[ "$first" = empty ] || put_long 0
			[ "$second" = empty ] || put_long 16384
			checked "$system, $first and $second" "$first" "$second"
		done
	done
done
for offset in 0 16384; do
	ab_media
	misc_put "$offset" bootonce-bootloader
	refused "misc holds something else than boot-recovery at offset $offset" --check "$LOADER_SHA"
	grep -qx "misc at offset $offset: other" out || fail "--check: offset $offset is not reported"
	[ "$(grep -c '^misc at offset' out)" = 2 ] || fail "--check: both places are not reported: '$(cat out)'"
done
ab_media
refused "the loader image in recovery does not have the given SHA-256" --check "$(printf '%064d' 0)"
refused "expected one SHA-256 of 64 characters" --check
refused "expected one SHA-256 of 64 characters" --check "$LOADER_SHA" again
refused "expected one SHA-256 of 64 characters" --check --check "$LOADER_SHA"
loader_with tree=other
refused "the device tree in recovery differs from the one in boot" --check "$LOADER_SHA"
teardown

ab_setup "A/B: an unknown option refuses"
for option in --chek --force -c -; do
	ab_media
	refused "unknown option" "$option" "$LOADER_SHA"
done
ab_media
refused "unknown option" "$LOADER_SHA" --check
refused "unknown option" --force
teardown

ab_setup "A/B: the argument is the one SHA-256 of the loader"
refused "expected one SHA-256 of 64 characters" ""
refused "expected one SHA-256 of 64 characters" "${LOADER_SHA%?}"
refused "expected one SHA-256 of 64 characters" "$LOADER_SHA" again
refused "the SHA-256 must be lower-case hex" "$(printf '%s' "$LOADER_SHA" | sed 's/./A/')"
refused "the loader image in recovery does not have the given SHA-256" "$(printf '%064d' 0)"
boot linux
expect_status 1
grep -q 'leave the BCB unchanged' out || fail "no argument: '$(cat out)'"
grep -q 'wallview-boot linux <SHA-256 of the installed loader' out || fail "no argument: the A/B command is not named"
teardown

ab_setup "A/B: only an A/B slot or golden, outside a test boot"
while IFS='|' read -r cmdline reason; do
	ab_media
	echo "$cmdline" > proc/cmdline
	refused "$reason"
done <<'EOF'
rauc.slot=A wallview.slot=primary wallview.test=1|this is a test boot (wallview.test=)
rauc.slot=A rauc.slot=B wallview.slot=primary|the kernel command line names a slot twice
rauc.slot=A wallview.slot=primary wallview.slot=golden|the kernel command line names a slot twice
rauc.slot=A|an A/B slot without wallview.slot=primary
rauc.slot=A wallview.slot=golden|an A/B slot without wallview.slot=primary
rauc.slot=C wallview.slot=primary|unknown rauc.slot=
rdinit=/init wallview.slot=primary|neither an A/B slot nor golden
EOF
teardown

ab_setup "A/B: the partition table, the state lock and the record in golden"
for number in 3 6 7 8 10 11 12 19; do
	ab_media
	echo 1 > "sys/class/block/mmcblk0p$number/start"
	refused "the partitions are not the panel's"
done
ab_media
echo 1 > sys/class/block/mmcblk0p6/size
refused "the partitions are not the panel's"
ab_media
chmod 000 dev/mmcblk0p12
refused "metadata cannot be opened"
chmod 644 dev/mmcblk0p12
ab_media
exec 8< dev/mmcblk0p12
flock -xn 8 || fail "could not hold the state lock"
refused "the state lock is busy, try again"
exec 8<&-
ab_media
on_golden
put_bytes 10 64 'rauc.slot=A '
put_bytes 12 0 '\000\000\000\000'
put_bytes 12 4096 '\000\000\000\000'
refused "golden without a state record, this is not confirmed as an A/B panel"
for offset in 0 4096; do
	ab_media
	on_golden
	put_bytes 12 "$offset" '\000\000\000\000'
	expect_long 0 16384
	restored "golden, record copy at $offset lost" "8 0 "
	ab_media
	on_golden
	echo "$offset mmcblk0p12" > stub/bad-read
	expect_long 0 16384
	restored "golden, record copy at $offset unreadable" "8 0 "
done
teardown

ab_setup "A/B: anything else than boot-recovery in misc stays"
for offset in 0 16384; do
	for text in 0:bootonce-bootloader 0:boot-recoverx 64:boot-recovery 0:boot-recovery,64:recovery 0:boot-recovery,2047:x \
		'64:recovery\012' '0:boot-recovery,65:recovery\012' '0:boot-recovery,63:recovery\012' '0:boot-recovery,64:recoverx\012' \
		'0:boot-recovery,64:recovery\012x' '0:boot-recovery,64:recovery\012,2047:x' '0:boot-recovery,32:x,64:recovery\012'; do
		ab_media
		for part in $(printf '%s' "$text" | tr , ' '); do
			misc_put $((offset + ${part%%:*})) "${part#*:}"
		done
		refused "misc holds something else than boot-recovery at offset $offset"
		grep -q '|.*[a-z].*|' out || fail "$text: the bytes are not printed"
	done
done
teardown

ab_setup "A/B: the loader header and its whole content"
loader_with patch=0:58
refused "recovery has no usable loader image header"
loader_with patch=36:00100000
refused "recovery has no usable loader image header"
loader_with patch=12:00000800
refused "recovery has no usable loader image header"
loader_with kernel=0
refused "recovery has no usable loader image header"
loader_with ramdisk=0
refused "recovery has no usable loader image header"
loader_with kernel=67108864
refused "recovery has no usable loader image header"
for offset in 2048 8192 18990; do
	loader_with "raw=$offset:00"
	installed=$(sha256sum loader.img | cut -d' ' -f1)
	refused "the loader image in recovery does not have the given SHA-256" "$installed"
	refused "the id in the loader header does not match its content"
done
teardown

ab_setup "A/B: the vendor device tree at block 13 of the loader, the same as in boot"
for change in patch=12288:58 patch=12800:58 patch=12816:78 patch=13060:0e000000 patch=24:041a0000 block=14 tree=nomagic; do
	loader_with "$change"
	refused "recovery has no device tree at block 13 of its resource image"
done
loader_with tree=mainline
make_image dev/mmcblk0p6 kernel=9000 ramdisk=2000 entries=12 tree=mainline
refused "the device tree in recovery is not the vendor's"
loader_with tree=other
refused "the device tree in recovery differs from the one in boot"
ab_media
make_image dev/mmcblk0p6 kernel=9000 ramdisk=2000 entries=12 tree=other
refused "the device tree in recovery differs from the one in boot"
ab_media
dd if=/dev/zero of=dev/mmcblk0p6 bs=2048 count=1 conv=notrunc 2>/dev/null
refused "the boot partition has no device tree to compare with"
teardown

ab_setup "A/B: a read error refuses"
while read -r offset device reason; do
	ab_media
	echo "$offset $device" > stub/bad-read
	refused "$reason"
done <<'EOF'
16384 mmcblk0p3 misc cannot be read at offset 16384
0 mmcblk0p3 misc cannot be read at offset 0
0 mmcblk0p7 recovery has no usable loader image header
12 mmcblk0p7 recovery has no usable loader image header
576 mmcblk0p7 the id in the loader header does not match its content
18944 mmcblk0p7 recovery has no device tree at block 13 of its resource image
20992 mmcblk0p6 the boot partition has no device tree to compare with
EOF
ab_media
on_golden
printf '0 mmcblk0p12\n4096 mmcblk0p12\n' > stub/bad-read
refused "golden without a state record, this is not confirmed as an A/B panel"
teardown

ab_setup "A/B: a read that prints nothing or too little and still succeeds refuses"
for kind in nothing half; do
	for offset in 16384 0; do
		ab_media
		misc_put $((offset + 2000)) x
		echo "$offset mmcblk0p3 $kind" > stub/short-read
		refused "misc cannot be read at offset $offset"
		boot status
		grep -qx 'boot command: unexpected' out || fail "$kind at $offset: status '$(grep 'boot command' out)'"
	done
	ab_media
	printf '18944 mmcblk0p7 %s\n20992 mmcblk0p6 %s\n' "$kind" "$kind" > stub/short-read
	refused "recovery has no device tree at block 13 of its resource image"
	ab_media
	echo "20992 mmcblk0p6 $kind" > stub/short-read
	refused "the boot partition has no device tree to compare with"
done
teardown

ab_setup "A/B: a missing program refuses"
programs="cat cut dd flock grep head hexdump sed sha1sum sha256sum sync"
shell=$(command -v "$TEST_SHELL")
full_path=$PATH
for missing in $programs; do
	ab_media
	rm -rf only
	mkdir only
	for program in $programs; do
		[ "$program" = "$missing" ] || ln -s "$(PATH=$ROOT/bin:$TOOL_PATH; command -v "$program")" "only/$program"
	done
	cp dev/mmcblk0p3 misc.before
	PATH=$ROOT/only "$shell" bin/wallview-boot linux "$LOADER_SHA" > out 2>&1
	STATUS=$?
	PATH=$full_path
	expect_status 1
	grep -qF "refusing linux: the program $missing is missing; nothing written" out || fail "$missing: '$(cat out)'"
	cmp -s misc.before dev/mmcblk0p3 || fail "$missing: misc was written"
done
teardown

ab_setup "A/B: a failed write exits 3 and warns, a cut between the writes is finished by a second run"
for fault in "drop 8" "error 8" "short 8" "tail 8" "drop 0" "error 0" "short 0" "tail 0" caches; do
	ab_media
	case $fault in
	caches) mkdir drop_caches ;;
	*) echo "$fault" > stub/dd-fault ;;
	esac
	boot linux "$LOADER_SHA"
	expect_status 3
	grep -q 'do not restart and do not cut power' out || fail "$fault: no warning: '$(cat out)'"
	grep -q '^boot command: ok' out && fail "$fault: reported ok"
	case $fault in
	*" 0") expect_writes "8 0 " ;;
	*) expect_writes "8 " ;;
	esac
done
ab_media
misc_surroundings
expect_long 16384
echo "cut 8" > stub/dd-fault
: > writes
boot linux "$LOADER_SHA"
expect_status 137
expect_writes "8 "
cmp -s misc.expected dev/mmcblk0p3 || fail "after the cut, not exactly offset 16384 is written"
rm stub/dd-fault
expect_long 0
restored "second run" "0 "
teardown

ab_setup "status prints the state of the boot command and writes nothing"
while IFS='|' read -r first second expected; do
	ab_media
	[ -z "$first" ] || misc_put 0 "$first"
	[ -z "$second" ] || misc_put 16384 "$second"
	cp dev/mmcblk0p3 misc.before
	boot status
	expect_status 0
	grep -qx "boot command: $expected" out || fail "'$first' '$second': '$(grep 'boot command' out)', expected $expected"
	cmp -s misc.before dev/mmcblk0p3 && [ ! -s writes ] || fail "status wrote misc"
done <<'EOF'
boot-recovery|boot-recovery|ok
||missing
boot-recovery||missing
|boot-recovery|missing
bootonce-bootloader||unexpected
|bootonce-bootloader|unexpected
boot-recovery|boot-recoverx|unexpected
EOF
for offset in 0 16384; do
	ab_media
	echo "$offset mmcblk0p3" > stub/bad-read
	boot status
	expect_status 0
	grep -qx 'boot command: unexpected' out || fail "unreadable misc at $offset: '$(grep 'boot command' out)'"
done
teardown

ab_setup "A/B: the other BCB, counter and slot commands still refuse"
for system in A golden; do
	ab_media
	[ "$system" = A ] || on_golden
	sha256sum dev/mmcblk* > before
	for command in android reset confirm rescue promote "install loader loader.img $LOADER_SHA"; do
		boot $command
		expect_status 1
		grep -q 'cannot confirm the legacy layout' out || fail "$system: $command: '$(cat out)'"
	done
	sha256sum -c --status before || fail "$system: disk changed"
done
teardown

setup "legacy: linux without an argument writes the boot command as before"
boot linux
expect_status 0
[ "$(sector 0)" = boot-recovery ] && [ "$(sector 32)" = boot-recovery ] || fail "legacy linux: '$(cat out)'"
teardown

setup "legacy: linux with any argument writes nothing"
sha=$(printf '%064d' 0)
long_dash=$(printf '\342\200\224check')
cp dev/mmcblk0p3 misc.before
for arguments in "$sha" anything "check $sha" "$long_dash $sha" "--check $sha" --check "--chek $sha" "$sha --check" -x ""; do
	if [ -n "$arguments" ]; then
		boot linux $arguments
	else
		boot linux ""
	fi
	expect_status 1
	grep -qx 'refusing linux: on the legacy layout linux takes no argument; nothing written' out || fail "legacy linux '$arguments': '$(cat out)'"
	cmp -s misc.before dev/mmcblk0p3 || fail "legacy linux '$arguments': misc was written"
done
teardown

if [ "$FAILED" -eq 0 ]; then
	echo "all boot tool tests passed"
else
	echo "$FAILED boot tool test checks failed"
	exit 1
fi
