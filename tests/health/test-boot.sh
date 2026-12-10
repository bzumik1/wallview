#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
BOOT_TOOL=$HERE/../../initramfs/wallview-boot
TEST_SHELL=${TEST_SHELL:-sh}
REAL_SLEEP=$(command -v sleep)
ORIGINAL_PATH=$PATH
FAILED=0
CURRENT=

if [ "$(id -u)" = 0 ]; then
	echo "run as an unprivileged user: wallview-boot writes /proc/sysrq-trigger and /dev/watchdog"
	exit 1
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

setup() {
	CURRENT=$1
	ROOT=$(mktemp -d)
	cd "$ROOT" || exit 1
	mkdir -p bin proc sys/kernel/reboot sys/class/block/mmcblk0p3 dev run/wallview stub
	echo "1000.00 0.00" > proc/uptime
	echo "/dev/root / erofs ro 0 0" > proc/mounts
	printf 'PARTNAME=misc\nDEVNAME=mmcblk0p3\n' > sys/class/block/mmcblk0p3/uevent
	dd if=/dev/zero of=dev/mmcblk0p3 bs=512 count=2048 2>/dev/null
	: > dev/kmsg
	echo warm > sys/kernel/reboot/mode
	: > proc/sysrq-trigger
	: > calls
	sed -e "s|> */dev/kmsg|>> /dev/kmsg|g" \
		-e "s|/dev/kmsg|$ROOT/dev/kmsg|g" \
		-e "s|/dev/watchdog|$ROOT/dev/watchdog|g" \
		-e "s|/dev/\\\$|$ROOT/dev/\$|g" \
		-e "s|/proc/sysrq-trigger|$ROOT/proc/sysrq-trigger|g" \
		-e "s|/proc/uptime|$ROOT/proc/uptime|g" \
		-e "s|/proc/mounts|$ROOT/proc/mounts|g" \
		-e "s|/proc/\\[0-9\\]\\*/comm|$ROOT/proc/[0-9]*/comm|g" \
		-e "s|/proc/\\\$1/|$ROOT/proc/\$1/|g" \
		-e "s|/sys/class/block|$ROOT/sys/class/block|g" \
		-e "s|/sys/kernel/reboot|$ROOT/sys/kernel/reboot|g" \
		-e "s|/run/wallview|$ROOT/run/wallview|g" \
		-e "s|conv=\([a-z,]*\)|conv=\1,notrunc|g" \
		"$BOOT_TOOL" > bin/wallview-boot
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
	for command in reboot sync sleep pidof; do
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
	"$TEST_SHELL" "$ROOT/bin/wallview-boot" "$@" > "$ROOT/out" 2>&1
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

if [ "$FAILED" -eq 0 ]; then
	echo "all boot tool tests passed"
else
	echo "$FAILED boot tool test checks failed"
	exit 1
fi
