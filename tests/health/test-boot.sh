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
	grep -o -E '[^ "<>(=]*(/proc/[^ "<>);]*|/dev/watchdog|/dev/kmsg|/dev/\$|/sys/class/block|/run/wallview)' "$1" |
		grep -v -e "^$ROOT/" -e '^/proc/\$child/stat$' -e '^/proc/\$pid/comm$' -e '^/proc/sys/vm/drop_caches$'
}

setup() {
	CURRENT=$1
	ROOT=$(mktemp -d)
	cd "$ROOT" || exit 1
	mkdir -p bin proc sys/class/block/mmcblk0p3 dev run/wallview stub
	echo "1000.00 0.00" > proc/uptime
	echo "/dev/root / erofs ro 0 0" > proc/mounts
	printf 'PARTNAME=misc\nDEVNAME=mmcblk0p3\n' > sys/class/block/mmcblk0p3/uevent
	dd if=/dev/zero of=dev/mmcblk0p3 bs=512 count=2048 2>/dev/null
	: > dev/kmsg
	: > proc/sysrq-trigger
	: > calls
	sed -e "s|> */dev/kmsg|>> /dev/kmsg|g" \
		-e "s|/dev/kmsg|$ROOT/dev/kmsg|g" \
		-e "s|/dev/watchdog|$ROOT/dev/watchdog|g" \
		-e "s|/dev/\\\$|$ROOT/dev/\$|g" \
		-e "s|/proc/sysrq-trigger|$ROOT/proc/sysrq-trigger|g" \
		-e "s|/proc/uptime|$ROOT/proc/uptime|g" \
		-e "s|/proc/mounts|$ROOT/proc/mounts|g" \
		-e "s|/sys/class/block|$ROOT/sys/class/block|g" \
		-e "s|/run/wallview|$ROOT/run/wallview|g" \
		-e "s|conv=sync,fsync|conv=sync,fsync,notrunc|g" \
		"$BOOT_TOOL" > bin/wallview-boot
	if real_paths bin/wallview-boot; then
		echo "the copy of wallview-boot still names the paths above, not running it"
		exit 1
	fi
	stub reboot <<EOF
#!/bin/sh
echo "reboot \$*" >> "$ROOT/calls"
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

teardown() {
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
expect_before "^wallview-log shutdown" "^pidof watchdog"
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
