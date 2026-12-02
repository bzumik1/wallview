#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
LOG_TOOL=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/sbin/wallview-log
TEST_SHELL=${TEST_SHELL:-sh}
BOOT_ID=1a2b3c4d-0000-4000-8000-000000000001
FAILED=0
CURRENT=

fail() {
	echo "FAIL [$CURRENT] $1"
	FAILED=$((FAILED + 1))
}

stub() {
	cat > "$ROOT/bin/$1"
	chmod +x "$ROOT/bin/$1"
}

setup() {
	CURRENT=$1
	ROOT=$(mktemp -d)
	export WALLVIEW_LOG_ROOT=$ROOT
	export WALLVIEW_LOG_SYNC=yes
	cd "$ROOT" || exit 1
	mkdir -p bin proc/sys/kernel/random proc/1111 proc/2222 run/wallview/log data/wallview etc/init.d dev \
		sys/fs/pstore sys/class/block/misc sys/class/thermal/thermal_zone0 stub
	echo "$BOOT_ID" > proc/sys/kernel/random/boot_id
	echo "10.00 5.00" > proc/uptime
	echo "/dev/loop1 /data ext4 rw,noatime 0 0" > proc/mounts
	echo "MemAvailable:    1048576 kB" > proc/meminfo
	echo "console=ttyS2 wallview.slot=primary" > proc/cmdline
	echo 'VERSION_ID=2026.02' > etc/os-release
	echo 1111 > run/syslogd.pid
	echo 2222 > run/klogd.pid
	echo "1111 (syslogd) S 1 1111" > proc/1111/stat
	echo "2222 (klogd) S 1 2222" > proc/2222/stat
	echo 45000 > sys/class/thermal/thermal_zone0/temp
	printf 'PARTNAME=misc\nDEVNAME=misc\n' > sys/class/block/misc/uevent
	dd if=/dev/zero of=dev/misc bs=512 count=2048 2>/dev/null
	printf 'WALLVIEW-TRIES=1' | dd of=dev/misc bs=512 seek=2046 conv=notrunc 2>/dev/null
	: > dev/kmsg
	: > messages
	cp /dev/null run/wallview/log/messages
	echo 2026 > stub/year
	echo 50000 > stub/free
	: > calls
	stub logger <<EOF
#!/bin/sh
priority=user.notice
tag=logger
while [ \$# -gt 0 ]; do
	case "\$1" in
	-t) tag=\$2; shift ;;
	-p) priority=\$2; shift ;;
	*) break ;;
	esac
	shift
done
priority=\$(echo "\$priority" | sed 's/warning/warn/')
[ -e "$ROOT/stub/syslogd-dead" ] && exit 0
echo "Dec  2 01:02:03 wallview \$priority \$tag: \$*" >> "$ROOT/run/wallview/log/messages"
EOF
	stub date <<EOF
#!/bin/sh
case "\$*" in
*%Y-%m-%dT*) echo "\$(cat "$ROOT/stub/year")-12-02T01:02:03Z" ;;
*%Y*) cat "$ROOT/stub/year" ;;
*) /bin/date "\$@" ;;
esac
EOF
	stub df <<EOF
#!/bin/sh
echo "Filesystem 1K-blocks Used Available Use% Mounted on"
echo "/dev/loop1 56037 1000 \$(cat "$ROOT/stub/free") 2% /data"
EOF
	stub mountpoint <<EOF
#!/bin/sh
[ ! -e "$ROOT/stub/unmounted" ]
EOF
	stub fsync <<EOF
#!/bin/sh
echo "fsync \$*" >> "$ROOT/calls"
EOF
	stub timeout <<'EOF'
#!/bin/sh
shift
exec "$@"
EOF
	for script in S01syslogd S02klogd; do
		printf '#!/bin/sh\necho "%s $1" >> "%s/calls"\n' "$script" "$ROOT" > "etc/init.d/$script"
		chmod +x "etc/init.d/$script"
	done
	export PATH="$ROOT/bin:$ORIGINAL_PATH"
}

teardown() {
	cd /
	rm -rf "$ROOT"
}

set_uptime() {
	echo "$1.00 5.00" > "$ROOT/proc/uptime"
}

line() {
	echo "Dec  2 01:02:03 wallview $1" >> "$ROOT/run/wallview/log/messages"
}

run() {
	"$TEST_SHELL" "$LOG_TOOL" "$@"
}

tick_at() {
	set_uptime "$1"
	run tick
}

target() {
	cat "$ROOT/data/wallview/log/messages" 2>/dev/null
}

expect_target() {
	target | grep -qE -- "$1" || fail "expected '$1' in the log on /data"
}

reject_target() {
	target | grep -qE -- "$1" && fail "did not expect '$1' in the log on /data"
}

state() {
	sed -n "s/^$1=//p" "$ROOT/run/wallview/log-state/state"
}

headers() {
	target | grep -c '^@ boot='
}

ORIGINAL_PATH=$PATH

setup boot-id
run boot-id
grep -qx '<14>wallview-boot: id=1a2b3c4d slot=primary version=2026.02' "$ROOT/dev/kmsg" || fail "boot identity line: $(cat "$ROOT/dev/kmsg")"
teardown

setup first-tick-heartbeat
line "user.info test: hello"
tick_at 10
grep -q '^<14>wallview-alive: id=1a2b3c4d seq=1 tries=1 up=10 utc=2026-12-02T01:02:03Z temp=45 mem=1024$' "$ROOT/dev/kmsg" || fail "heartbeat: $(cat "$ROOT/dev/kmsg")"
[ -e "$ROOT/data/wallview/log/messages" ] && fail "flushed before the period"
[ "$(state SEQ)" = 1 ] || fail "sequence $(state SEQ)"
teardown

setup periodic-flush
line "user.info test: one"
tick_at 10
line "user.info wallview-log: probe"
line "user.notice test: two"
tick_at 200
[ -e "$ROOT/data/wallview/log/messages" ] && fail "flushed before 300 s"
tick_at 311
expect_target '^@ boot=1a2b3c4d seq=1 tries=1 up=311 utc=2026-12-02T01:02:03Z time=ntp ino=[0-9]+ to=[0-9]+ window=311 today=[0-9]+ kiosk=0 day=2026-12-02$'
expect_target 'test: one$'
expect_target 'test: two$'
reject_target 'wallview-log: probe'
grep -q "fsync $ROOT/data/wallview/log/messages" "$ROOT/calls" || fail "no fsync"
teardown

setup immediate-flush
tick_at 10
line "user.info test: message mentions .warn but is info"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages" ] && fail "flushed for a message text match"
line "daemon.err test: real error"
tick_at 14
expect_target 'daemon.err test: real error'
[ "$(state TOKENS)" = 11 ] || fail "tokens $(state TOKENS)"
teardown

setup token-bucket
tick_at 10
uptime=10
count=0
while [ "$count" -lt 13 ]; do
	uptime=$((uptime + 2))
	line "user.warn test: warning $count"
	tick_at "$uptime"
	count=$((count + 1))
done
[ "$(headers)" = 12 ] || fail "expected 12 immediate flushes, got $(headers)"
target | grep -q 'warning 12$' && fail "flushed without a token"
[ "$(state TOKENS)" = 0 ] || fail "tokens $(state TOKENS)"
tick_at 320
[ "$(state TOKENS)" = 1 ] || fail "no refill: $(state TOKENS)"
target | grep -q 'warning 12$' && fail "flushed before the periodic flush"
tick_at 340
expect_target 'warning 12$'
teardown

setup reset-flush-without-token
tick_at 10
sed -i 's/^TOKENS=.*/TOKENS=0/' "$ROOT/run/wallview/log-state/state"
line "user.notice kernel: [   65.123456] wallview-tries: reset"
tick_at 66
expect_target 'wallview-tries: reset'
[ "$(state RESET_DONE)" = yes ] || fail "reset not marked done"
headers_before=$(headers)
line "user.notice kernel: [   70.000000] wallview-tries: reset"
tick_at 70
[ "$(headers)" = "$headers_before" ] || fail "second reset flushed again"
teardown

setup flush-request
tick_at 10
line "user.info test: before shutdown"
echo 10 > "$ROOT/run/wallview/log/flush-now"
tick_at 11
expect_target 'before shutdown'
[ ! -e "$ROOT/run/wallview/log/flush-now" ] || fail "request not consumed"
[ "$(cat "$ROOT/run/wallview/log-state/flushed")" = 10 ] || fail "request not acknowledged"
teardown

setup syslogd-rotation
tick_at 10
line "user.info test: old one"
tick_at 12
line "user.info test: old two"
mv "$ROOT/run/wallview/log/messages" "$ROOT/run/wallview/log/messages.0"
line "user.info test: new one"
tick_at 14
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 15
order=$(target | grep -o 'test: [a-z]* [a-z]*' | tr '\n' ',')
[ "$order" = "test: old one,test: old two,test: new one," ] || fail "order after rotation: $order"
reject_target '^@ lost'
teardown

setup daemon-restart-same-boot
tick_at 10
line "user.info test: first"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 11
line "user.info test: second"
echo 2 > "$ROOT/run/wallview/log/flush-now"
tick_at 13
[ "$(target | grep -c 'test: first')" = 1 ] || fail "duplicate after a second flush"
expect_target 'test: second'
teardown

setup new-boot-ignores-old-position
tick_at 10
line "user.info test: previous boot line"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 11
rm -rf "$ROOT/run/wallview/log-state"
cp /dev/null "$ROOT/run/wallview/log/messages"
echo "1a2b3c4e-0000-4000-8000-000000000002" > "$ROOT/proc/sys/kernel/random/boot_id"
line "user.info test: new boot early line"
line "user.info test: new boot second line"
tick_at 5
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 6
expect_target 'new boot early line'
expect_target '^@ boot=1a2b3c4e seq=2 '
teardown

setup data-missing-then-back
touch "$ROOT/stub/unmounted"
tick_at 10
line "user.err test: error while /data is away"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages" ] && fail "wrote without /data"
rm "$ROOT/stub/unmounted"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 14
expect_target 'error while /data is away'
teardown

setup log-off
touch "$ROOT/data/wallview/log-off"
tick_at 10
line "user.err test: nothing"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages" ] && fail "wrote with log-off"
teardown

setup low-space
echo 4000 > "$ROOT/stub/free"
tick_at 10
line "user.info test: ordinary"
line "user.err test: important"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
expect_target 'test: important'
reject_target 'test: ordinary'
expect_target '^@ dropped=1 reason=space$'
teardown

setup no-space
echo 1000 > "$ROOT/stub/free"
tick_at 10
line "user.err test: lost"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages" ] && fail "wrote below 2 MiB"
echo 50000 > "$ROOT/stub/free"
line "user.err test: later"
tick_at 14
expect_target '^@ skipped=1 reason=space$'
reject_target 'test: lost'
expect_target 'test: later'
teardown

setup daily-budget
tick_at 10
mkdir -p "$ROOT/data/wallview/log"
echo "@ boot=1a2b3c4d seq=1 tries=1 up=5 utc=- time=none ino=1 to=0 window=100 today=3145700 kiosk=1048570 day=2026-12-02" > "$ROOT/data/wallview/log/messages"
rm -rf "$ROOT/run/wallview/log-state"
tick_at 10
line "user.info test: over the budget"
line "user.notice wallview-kiosk: kiosk chatter"
line "user.err test: still kept"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
reject_target 'over the budget'
reject_target 'kiosk chatter'
expect_target 'still kept'
expect_target '^@ dropped=2 reason=budget$'
teardown

setup budget-day-resets
tick_at 10
mkdir -p "$ROOT/data/wallview/log"
echo "@ boot=1a2b3c4d seq=1 tries=1 up=5 utc=- time=none ino=1 to=0 window=86000 today=3145700 kiosk=0 day=2026-12-01" > "$ROOT/data/wallview/log/messages"
rm -rf "$ROOT/run/wallview/log-state"
tick_at 10
line "user.info test: new day"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
expect_target 'new day'
teardown

setup rotation
tick_at 10
mkdir -p "$ROOT/data/wallview/log"
head -c 1100000 /dev/zero | tr '\0' 'x' | fold -w 100 > "$ROOT/data/wallview/log/messages"
line "user.info test: after"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages.1.gz" ] || fail "not rotated"
zcat "$ROOT/data/wallview/log/messages.1.gz" | grep -q 'test: after' || fail "rotated file misses the last chunk"
[ "$(headers)" = 1 ] || fail "new file does not start with a header"
[ "$(wc -c < "$ROOT/data/wallview/log/messages")" -lt 1000 ] || fail "current file not truncated"
teardown

setup syslogd-gone
rm "$ROOT/proc/1111/stat"
tick_at 10
grep -q "S01syslogd start" "$ROOT/calls" || fail "syslogd not restarted"
: > "$ROOT/calls"
tick_at 12
grep -q "S01syslogd start" "$ROOT/calls" && fail "restarted again within 60 s"
teardown

setup syslogd-silent
tick_at 10
line "user.info kernel: [   10.000000] wallview-alive: id=1a2b3c4d seq=1 tries=1 up=10 x"
tick_at 12
tick_at 75
grep -q "wallview-log: probe" "$ROOT/run/wallview/log/messages" || fail "no probe after 60 s of silence"
tick_at 77
grep -q "S01syslogd" "$ROOT/calls" && fail "restarted although the probe arrived"
touch "$ROOT/stub/syslogd-dead"
tick_at 140
tick_at 142
tick_at 146
grep -q "S01syslogd start" "$ROOT/calls" || fail "probe lost but syslogd not restarted"
teardown

setup klogd-heartbeat-missing
tick_at 10
tick_at 12
tick_at 16
grep -q "S02klogd start" "$ROOT/calls" || fail "klogd not restarted after a missing heartbeat"
teardown

setup klogd-heartbeat-seen
tick_at 10
line "user.info kernel: [   10.100000] wallview-alive: id=1a2b3c4d seq=1 tries=1 up=10 utc=x temp=45 mem=1024"
tick_at 12
tick_at 16
grep -q "S02klogd" "$ROOT/calls" && fail "klogd restarted although the heartbeat arrived"
teardown

setup stopping
touch "$ROOT/run/wallview/stopping"
rm "$ROOT/proc/1111/stat"
tick_at 10
grep -q "S01syslogd" "$ROOT/calls" && fail "syslogd restarted while stopping"
grep -q "wallview-alive" "$ROOT/dev/kmsg" && fail "heartbeat while stopping"
teardown

setup pmsg
: > "$ROOT/dev/pmsg0"
tick_at 10
line "user.info test: quiet"
line "kern.warn kernel: [   11.000000] something odd"
tick_at 12
grep -q 'wallview-alive: id=1a2b3c4d' "$ROOT/dev/pmsg0" || fail "heartbeat not in pmsg"
grep -q 'something odd' "$ROOT/dev/pmsg0" || fail "warning not in pmsg"
grep -q 'test: quiet' "$ROOT/dev/pmsg0" && fail "ordinary line in pmsg"
teardown

setup seq-from-console
echo "[  100.0] wallview-alive: id=99999999 seq=7 tries=0 up=100" > "$ROOT/sys/fs/pstore/console-ramoops-0"
tick_at 10
[ "$(state SEQ)" = 8 ] || fail "sequence from the console record: $(state SEQ)"
teardown

if [ "$FAILED" -eq 0 ]; then
	echo "all log tests passed"
else
	echo "$FAILED log test failures"
	exit 1
fi
