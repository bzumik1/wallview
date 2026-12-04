#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
LOG_TOOL=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/sbin/wallview-log
LOG_INIT=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S07wallview-log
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
	echo 1764640000 > stub/epoch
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
*%s*) cat "$ROOT/stub/epoch" ;;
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

setup storage-not-ready
printf '#!/bin/sh\ntouch /run/wallview/storage-ready\n' > "$ROOT/etc/init.d/S05wallview-data"
tick_at 10
line "user.err test: before storage is ready"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages" ] && fail "wrote before S05 reported storage ready"
touch "$ROOT/run/wallview/storage-ready"
echo 2 > "$ROOT/run/wallview/log/flush-now"
tick_at 14
expect_target 'before storage is ready'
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

setup background-child
export WALLVIEW_LOG_SYNC=no
tick_at 10
line "user.info test: written by a child"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
waited=0
while [ ! -e "$ROOT/run/wallview/log-state/result" ] && [ "$waited" -lt 50 ]; do
	sleep 0.1
	waited=$((waited + 1))
done
tick_at 14
expect_target 'written by a child'
[ -z "$(state CHILD)" ] || fail "child not collected"
[ "$(cat "$ROOT/run/wallview/log-state/flushed")" = 1 ] || fail "request not acknowledged by the background child"
teardown

setup tokens-kept-without-data
touch "$ROOT/stub/unmounted"
tick_at 10
for n in 1 2 3; do
	line "user.err test: error $n"
	tick_at $((10 + n * 2))
done
[ "$(state TOKENS)" = 12 ] || fail "tokens used without a write: $(state TOKENS)"
teardown

setup reset-beats-immediate
tick_at 10
sed -i 's/^TOKENS=.*/TOKENS=0/' "$ROOT/run/wallview/log-state/state"
line "user.err test: error"
line "user.notice kernel: [   65.123456] wallview-tries: reset"
tick_at 66
expect_target 'wallview-tries: reset'
[ "$(state RESET_DONE)" = yes ] || fail "reset still $(state RESET_DONE)"
teardown

setup immediate-without-token-falls-to-period
tick_at 10
sed -i 's/^TOKENS=.*/TOKENS=0/' "$ROOT/run/wallview/log-state/state"
uptime=10
while [ "$uptime" -lt 314 ]; do
	uptime=$((uptime + 2))
	line "user.warn test: at $uptime"
	tick_at "$uptime"
done
expect_target 'test: at 310'
teardown

setup no-space-counts-attempts
echo 1000 > "$ROOT/stub/free"
tick_at 10
uptime=10
while [ "$uptime" -lt 320 ]; do
	uptime=$((uptime + 2))
	line "user.info test: at $uptime"
	tick_at "$uptime"
done
[ "$(state SKIPPED)" -lt 10 ] || fail "skipped counts cycles: $(state SKIPPED)"
teardown

setup double-rotation
tick_at 10
line "user.info test: first file"
tick_at 12
exec 7< "$ROOT/run/wallview/log/messages"
mv "$ROOT/run/wallview/log/messages" "$ROOT/run/wallview/log/messages.0"
line "user.info test: second file"
mv "$ROOT/run/wallview/log/messages" "$ROOT/run/wallview/log/messages.0"
line "user.info test: third file"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 14
expect_target '^@ lost reason=rotated$'
expect_target 'second file'
expect_target 'third file'
exec 7<&-
teardown

setup truncated-source
tick_at 10
line "user.info test: a long line that will be cut away by a truncation of the file"
tick_at 12
: > "$ROOT/run/wallview/log/messages"
line "user.info test: short"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 14
expect_target 'test: short'
expect_target '^@ lost reason=rotated$'
teardown

setup hostile-header
mkdir -p "$ROOT/data/wallview/log"
printf '%s\n' "@ boot=\$(touch $ROOT/pwned) seq=1' up=5 ino=1 to=0 window=1 today=1 kiosk=1 day=\$(touch $ROOT/pwned2)" > "$ROOT/data/wallview/log/messages"
line "user.info test: still works"
tick_at 10
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
[ -e "$ROOT/pwned" ] || [ -e "$ROOT/pwned2" ] && fail "header text was executed"
expect_target 'still works'
teardown

setup corrupt-state
tick_at 10
echo "SEQ=\$(touch $ROOT/pwned)" >> "$ROOT/run/wallview/log-state/state"
line "user.info test: after corruption"
tick_at 12
[ -e "$ROOT/pwned" ] && fail "state file was executed"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 14
expect_target 'after corruption'
teardown

setup file-modes
umask 022
tick_at 10
mkdir -p "$ROOT/data/wallview/log"
head -c 1100000 /dev/zero | tr '\0' 'x' | fold -w 100 > "$ROOT/data/wallview/log/messages"
chmod 0600 "$ROOT/data/wallview/log/messages"
line "user.info test: modes"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
[ "$(stat -c %a "$ROOT/data/wallview/log")" = 700 ] || fail "log directory mode $(stat -c %a "$ROOT/data/wallview/log")"
[ "$(stat -c %a "$ROOT/data/wallview/log/messages.1.gz")" = 600 ] || fail "rotated file mode"
[ "$(stat -c %a "$ROOT/run/wallview/log-state")" = 700 ] || fail "state directory mode"
[ "$(stat -c %a "$ROOT/run/wallview/log-state/state")" = 600 ] || fail "state file mode"
teardown

setup missing-applets
mkdir -p "$ROOT/limited"
for cmd in sh cat sed grep awk logger mountpoint gzip timeout flock date df tr head tail mv rm mkdir sleep; do
	target_cmd=$(command -v "$cmd")
	[ -n "$target_cmd" ] && ln -s "$target_cmd" "$ROOT/limited/$cmd"
done
shell_path=$(command -v "$TEST_SHELL")
PATH="$ROOT/limited" /usr/bin/timeout 5 "$shell_path" "$LOG_TOOL" daemon
grep -q '^<12>wallview-log: not running, missing: stat fsync' "$ROOT/dev/kmsg" || fail "missing applets not reported: $(cat "$ROOT/dev/kmsg")"
[ -e "$ROOT/run/wallview/log-state/state" ] && fail "daemon ran without its applets"
teardown

setup heartbeat-anchored
tick_at 10
line "user.notice wallview-kiosk: kernel: [   10.1] wallview-alive: id=1a2b3c4d seq=1 tries=1 up=10 forged"
tick_at 12
tick_at 16
grep -q "S02klogd start" "$ROOT/calls" || fail "a forged heartbeat hid a dead klogd"
teardown

setup stopping-only-requests
tick_at 10
touch "$ROOT/run/wallview/stopping"
line "user.err test: error while stopping"
tick_at 12
[ -e "$ROOT/data/wallview/log/messages" ] && fail "flushed without a request while stopping"
echo 12 > "$ROOT/run/wallview/log/flush-now"
tick_at 13
expect_target 'error while stopping'
teardown

CURRENT=kiosk-url-filter
. "$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/lib/wallview/log-pipe"
filtered=$(printf '%s\n' \
	'** Message: 01:02:03.456: <file:///usr/share/wallview/launcher.html?sign-in=1&pairing=S3CRET#https://h:8123> Load started.' \
	'<https://h/api/wallview/pair#tokens=%7B%22refresh_token%22%3A%22R3FRESH%22%7D&next=x> Loading...' \
	'<https://h/?auth_callback=1&code=C0DE&state=e30> Load started.' \
	"URI 'https://h/?code=C0DE2' is invalid" | log_pipe_filter)
echo "$filtered" | grep -qE 'S3CRET|R3FRESH|C0DE|pairing|tokens|state=' && fail "secret survived the filter: $filtered"
[ "$(echo "$filtered" | grep -c 'Load started.$')" = 2 ] || fail "filter removed the message text: $filtered"
echo "$filtered" | grep -q '<https://h/api/wallview/pair> Loading...' || fail "address path lost: $filtered"

CURRENT=log-pipe-loop
PIPE_ROOT=$(mktemp -d)
mkdir -p "$PIPE_ROOT/bin" "$PIPE_ROOT/pipes"
cat > "$PIPE_ROOT/bin/logger" <<EOF
#!/bin/sh
while read -r line; do
	echo "\$line" >> "$PIPE_ROOT/received"
done
EOF
chmod +x "$PIPE_ROOT/bin/logger"
(
	export PATH="$PIPE_ROOT/bin:$ORIGINAL_PATH"
	export WALLVIEW_LOG_PIPE_DIR=$PIPE_ROOT/pipes
	. "$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/lib/wallview/log-pipe"
	wait_received() {
		tries=0
		until grep -qx "$1" "$PIPE_ROOT/received" 2>/dev/null || [ "$tries" -ge 50 ]; do
			sleep 0.1
			tries=$((tries + 1))
		done
	}
	log_pipe_start test-service
	echo "$LOG_PIPE_STATE" > "$PIPE_ROOT/state-after-start"
	log_pipe_check
	echo "first line" >&3
	wait_received "first line"
	old_pid=$LOG_PIPE_PID
	kill "$LOG_PIPE_PID"
	tries=0
	while kill -0 "$old_pid" 2>/dev/null && [ "$(sed 's/.*) \(.\).*/\1/' "/proc/$old_pid/stat" 2>/dev/null)" != Z ] && [ "$tries" -lt 50 ]; do
		sleep 0.1
		tries=$((tries + 1))
	done
	log_pipe_check
	echo "second line" >&3
	wait_received "second line"
	kill "$LOG_PIPE_PID"
	exec 3>&-
) &
pipe_loop=$!
waited=0
while kill -0 "$pipe_loop" 2>/dev/null && [ "$waited" -lt 150 ]; do
	sleep 0.1
	waited=$((waited + 1))
done
kill -0 "$pipe_loop" 2>/dev/null && { fail "log pipe loop hung"; kill "$pipe_loop"; }
[ "$(cat "$PIPE_ROOT/state-after-start" 2>/dev/null)" = logger ] || fail "logger not running after start: $(cat "$PIPE_ROOT/state-after-start" 2>/dev/null)"
grep -qx "first line" "$PIPE_ROOT/received" || fail "first line not logged"
grep -qx "second line" "$PIPE_ROOT/received" || fail "logger not restarted"
[ "$(stat -c %a "$PIPE_ROOT/pipes/test-service")" = 600 ] || fail "fifo mode"
rm -rf "$PIPE_ROOT"

setup stuck-writer-from-earlier-daemon
tick_at 10
exec 8> "$ROOT/run/wallview/log-state/flush.lock"
flock -n 8
for n in 1 2 3; do
	line "user.err test: error $n"
	tick_at $((10 + n * 2))
done
exec 8>&-
[ "$(state TOKENS)" = 12 ] || fail "tokens used while the lock is held: $(state TOKENS)"
[ "$(grep -c 'writing to /data is stuck' "$ROOT/run/wallview/log/messages")" = 1 ] || fail "stuck warning not logged once"
line "user.err test: after the lock"
tick_at 20
expect_target 'test: error 1'
expect_target 'after the lock'
teardown

PREV=aaaaaaaa

record_setup() {
	setup "$1"
	export WALLVIEW_LOG_DATA_WAIT=0
	mkdir -p "$ROOT/run/wallview/log-state" "$ROOT/data/wallview/log"
	echo 5 > "$ROOT/run/wallview/log-state/seq"
}

EMPTY_SLOT=$(printf '' | cksum | cut -d' ' -f1)

previous_boot() {
	echo "boot=$PREV seq=4 prev=- reason=first_start by=- ending=- tries=${1:-1} health=${2:-0} slots=${3:-$EMPTY_SLOT,$EMPTY_SLOT} alive_utc=- alive_up=- utc=- detail=" > "$ROOT/data/wallview/log/boots"
}

console() {
	printf '%s\n' "$@" > "$ROOT/sys/fs/pstore/console-ramoops-0"
}

marker() {
	echo "boot=$1 by=$2 up=100 utc=- reason=$3" > "$ROOT/data/wallview/log/shutdown"
}

tries_now() {
	printf 'WALLVIEW-TRIES=%s' "$1" | dd of="$ROOT/dev/misc" bs=512 seek=2046 conv=notrunc 2>/dev/null
}

health_now() {
	printf 'WALLVIEW-HEALTH=%s' "$1" | dd of="$ROOT/dev/misc" bs=512 seek=2045 conv=notrunc 2>/dev/null
}

record() {
	run boot-record
}

last_boot() {
	sed -n "s/^$1=//p" "$ROOT/run/wallview/last-boot"
}

expect_reason() {
	[ "$(last_boot reason)" = "$1" ] || fail "reason '$(last_boot reason)', expected '$1' (detail: $(last_boot detail))"
}

events_of() {
	grep -l "^kind=$1$" "$ROOT"/run/wallview/events/* 2>/dev/null | wc -l
}

expect_event() {
	[ "$(events_of "$1")" -ge 1 ] || fail "no $1 incident"
}

expect_no_events() {
	[ -z "$(ls "$ROOT/run/wallview/events" 2>/dev/null | grep -v delivered)" ] || fail "unexpected incident: $(cat "$ROOT"/run/wallview/events/* 2>/dev/null)"
}

record_setup record-first-start
record
expect_reason "first start"
expect_no_events
grep -q "^boot=1a2b3c4d seq=5 " "$ROOT/data/wallview/log/boots" || fail "no boot line"
teardown

record_setup record-history-lost
echo "boot=x" > "$ROOT/data/wallview/storage-reset"
record
expect_reason "log history lost"
expect_event storage_problem
teardown

record_setup record-supervisor
previous_boot
marker $PREV wallview-health "Wi-Fi down for 1200 s"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  600.0] wallview-alive: id=$PREV seq=4 tries=0 up=600 utc=2026-12-02T01:00:00Z temp=50 mem=900" "[ 1300.0] reboot: Restarting system"
record
expect_reason "restart by supervisor"
expect_event supervisor_restart
grep -q 'Wi-Fi down for 1200 s' "$ROOT/run/wallview/last-boot" || fail "supervisor reason missing"
[ -e "$ROOT/data/wallview/log/shutdown.used" ] || fail "marker not consumed"
[ "$(last_boot alive_utc)" = 2026-12-02T01:00:00Z ] || fail "last sign of life $(last_boot alive_utc)"
teardown

record_setup record-manual
previous_boot
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
record
expect_reason "manual restart"
expect_no_events
[ "$(cat "$ROOT/data/wallview/log/fault-restarts")" = 0 ] || fail "fault counter not created as 0"
[ "$(cat "$ROOT/data/wallview/log/power-cuts")" = 0 ] || fail "power counter not created as 0"
teardown

record_setup record-home-assistant
previous_boot
echo 7 > "$ROOT/data/wallview/log/fault-restarts"
echo 3 > "$ROOT/data/wallview/log/power-cuts"
marker $PREV home-assistant "Restart button"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
record
expect_reason "restart from Home Assistant"
[ "$(cat "$ROOT/data/wallview/log/fault-restarts")" = 7 ] || fail "existing fault counter changed"
[ "$(cat "$ROOT/data/wallview/log/power-cuts")" = 3 ] || fail "existing power counter changed"
teardown

record_setup record-stale-marker
previous_boot
marker bbbbbbbb wallview-health "an older boot"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] some last line"
record
expect_reason "watchdog reset"
teardown

record_setup record-kernel-crash
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   70.0] Kernel panic - not syncing: sysrq triggered crash" "[   70.1] CPU: 1 PID: 99 Comm: sh"
record
expect_reason "kernel crash"
expect_event kernel_crash
grep -q 'sysrq triggered crash' "$ROOT/run/wallview/last-boot" || fail "panic line missing"
[ "$(cat "$ROOT/data/wallview/log/fault-restarts")" = 1 ] || fail "fault counter"
[ "$(cat "$ROOT/data/wallview/log/power-cuts")" = 0 ] || fail "power counter not created as 0"
teardown

record_setup record-crash-mid-line-ignored
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   70.0] process 'x Kernel panic - not syncing' launched" "[   70.5] reboot: Restarting system"
marker $PREV rcK shutdown
record
expect_reason "manual restart"
teardown

record_setup record-watchdog
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  900.0] wallview-alive: id=$PREV seq=4 tries=0 up=900 utc=- temp=60 mem=900" "[  901.0] something ordinary"
record
expect_reason "watchdog reset"
expect_event watchdog_reset
teardown

record_setup record-overheating-probable
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  900.0] wallview-alive: id=$PREV seq=4 tries=0 up=900 utc=- temp=104 mem=900" "[  901.0] something ordinary"
record
expect_reason "overheating"
teardown

record_setup record-hung-restart
previous_boot
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] wallview-shutdown: by=rcK reason=shutdown" "[   51.0] stopping something"
record
expect_reason "restart hung"
expect_event hung_shutdown
teardown

record_setup record-power-cut
previous_boot
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
record
expect_reason "power cut"
expect_event power_loss
[ "$(cat "$ROOT/data/wallview/log/power-cuts")" = 1 ] || fail "power counter"
[ "$(cat "$ROOT/data/wallview/log/fault-restarts")" = 0 ] || fail "fault counter not created as 0"
teardown

record_setup record-power-cut-during-restart
previous_boot
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
marker $PREV wallview-health "Wi-Fi down"
record
expect_reason "power cut during restart"
teardown

record_setup record-no-crash-records
previous_boot
record
expect_reason "unknown"
grep -q 'no crash records on this kernel' "$ROOT/run/wallview/last-boot" || fail "missing note about crash records"
teardown

record_setup record-old-reboot-line-with-health
previous_boot 1 0
health_now 1
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[ 1299.0] wallview-health: rebooting: Wi-Fi bad for 1225 s" "[ 1300.0] wallview-reboot: Wi-Fi bad for 1225 s" "[ 1301.0] reboot: Restarting system"
record
expect_reason "restart by supervisor"
teardown

record_setup record-refused-supervisor-attempt
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  600.0] wallview-health: rebooting: Wi-Fi bad" "[  900.0] wallview-alive: id=$PREV seq=4 tries=0 up=900 utc=- temp=50 mem=900" "[  901.0] something ordinary"
record
expect_reason "watchdog reset"
teardown

record_setup record-supervisor-deadman
previous_boot 1 0
health_now 1
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[ 1300.0] wallview-health: supervisor stalled for 600 s" "[ 1300.1] wallview-reboot: health supervisor stalled" "[ 1300.5] wallview-shutdown: by=rcK reason=shutdown" "[ 1302.0] reboot: Restarting system"
record
expect_reason "restart by supervisor"
grep -q 'health supervisor stalled' "$ROOT/run/wallview/last-boot" || fail "deadman reason missing: $(last_boot detail)"
teardown

record_setup record-install-reboot-not-supervisor
previous_boot 1 1
health_now 1
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  600.0] wallview-health: rebooting: Wi-Fi bad" "[ 1300.1] wallview-reboot: install-panel" "[ 1302.0] reboot: Restarting system"
record
expect_reason "manual restart"
teardown

record_setup record-supervisor-reboot-with-requester
previous_boot 1 0
health_now 1
marker $PREV wallview-health "Wi-Fi fast for 1300 s"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[ 1299.0] wallview-health: rebooting: Wi-Fi fast for 1300 s" "[ 1299.1] wallview-reboot: by=wallview-health reason=Wi-Fi fast for 1300 s" "[ 1299.2] wallview-shutdown: by=wallview-health reason=Wi-Fi fast for 1300 s" "[ 1301.0] reboot: Restarting system"
record
expect_reason "restart by supervisor"
expect_event supervisor_restart
[ "$(last_boot by)" = wallview-health ] || fail "requester '$(last_boot by)'"
grep -q 'Wi-Fi fast for 1300 s' "$ROOT/run/wallview/last-boot" || fail "supervisor reason missing: $(last_boot detail)"
teardown

record_setup record-wallview-boot-reboot-with-requester
previous_boot 1 1
health_now 1
marker $PREV wallview-boot install-panel
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[ 1300.1] wallview-reboot: by=wallview-boot reason=install-panel" "[ 1300.2] wallview-shutdown: by=wallview-boot reason=install-panel" "[ 1302.0] reboot: Restarting system"
record
expect_reason "manual restart"
[ "$(last_boot by)" = wallview-boot ] || fail "requester '$(last_boot by)'"
teardown

record_setup record-refused-attempt-then-forged-line
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  600.0] wallview-health: rebooting: Wi-Fi bad" "[  700.0] wallview-reboot: page allocation failure: order:2" "[  901.0] something ordinary"
record
expect_reason "watchdog reset"
teardown

record_setup record-forged-old-reboot-line
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  600.0] wallview-reboot: page allocation failure: order:2" "[  901.0] something ordinary"
record
expect_reason "watchdog reset"
teardown

record_setup record-foreign-crash-dump
previous_boot 1
mkdir -p "$ROOT/data/wallview/pstore/1"
cat "$ROOT/proc/sys/kernel/random/boot_id" > "$ROOT/data/wallview/pstore/1/saved-by-boot-id"
printf 'Panic#1 Part1\n<6>[    1.000000] wallview-boot: id=ffffffff slot=primary version=x\n<0>[   30.000000] Kernel panic - not syncing: VFS: Unable to mount root fs\n' | gzip > "$ROOT/data/wallview/pstore/1/dmesg-ramoops-0.gz"
console "[    1.0] wallview-boot: id=cccccccc slot=primary version=x" "[   20.0] something ordinary"
record
[ "$(events_of kernel_crash)" = 1 ] || fail "foreign crash incident missing"
[ "$(events_of watchdog_reset)" = 1 ] || fail "previous boot's incident missing"
[ "$(cat "$ROOT/data/wallview/log/fault-restarts")" = 2 ] || fail "fault counter $(cat "$ROOT/data/wallview/log/fault-restarts")"
teardown

record_setup record-unrecorded-boot
previous_boot 1
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
echo "@ boot=$PREV seq=4 tries=0 up=400 utc=- time=none ino=1 to=0 window=1 today=1 kiosk=0 day=-" > "$ROOT/data/wallview/log/messages"
tries_now 2
console "[    0.5] Booting Linux" "[    3.0] Kernel panic - not syncing: VFS: Unable to mount root"
record
expect_reason "kernel crash"
grep -q 'at least 1 boots ended before they were recorded' "$ROOT/run/wallview/last-boot" || fail "unrecorded boot not counted: $(last_boot detail)"
teardown

record_setup record-foreign-console
previous_boot 1
console "[    1.0] wallview-boot: id=cccccccc slot=primary version=x" "[   20.0] something ordinary"
record
grep -q 'at least 1 boots ended' "$ROOT/run/wallview/last-boot" || fail "foreign console not counted as unrecorded"
[ "$(last_boot prev)" = cccccccc ] || fail "previous boot id $(last_boot prev)"
teardown

record_setup record-rescue
previous_boot 1 0 old-hash
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
marker $PREV rcK shutdown
record
expect_event rescue_boot
grep -q 'after the rescue system' "$ROOT/run/wallview/last-boot" || fail "rescue not in the detail"
teardown

record_setup record-pmsg-alive
previous_boot
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   20.0] something"
echo "wallview-alive: id=$PREV seq=4 tries=0 up=3600 utc=2026-12-02T02:00:00Z temp=50 mem=900" > "$ROOT/sys/fs/pstore/pmsg-ramoops-0"
record
[ "$(last_boot alive_utc)" = 2026-12-02T02:00:00Z ] || fail "pmsg sign of life not used"
teardown

record_setup record-without-data
previous_boot
touch "$ROOT/stub/unmounted"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
record
grep -q 'history unavailable' "$ROOT/run/wallview/last-boot" || fail "missing history note"
[ "$(last_boot reason)" != "first start" ] || fail "first start without /data"
[ "$(wc -l < "$ROOT/data/wallview/log/boots")" = 1 ] || fail "boot ring written without /data"
[ ! -e "$ROOT/data/wallview/log/power-cuts" ] || fail "counter written without /data"
teardown

record_setup record-requeue
previous_boot
mkdir -p "$ROOT/data/wallview/log/incidents"
printf 'kind=network_recovery\nseverity=warning\nboot=%s\nseq=4\nup=100.00\nutc=-\ndetail=old\n' $PREV > "$ROOT/data/wallview/log/incidents/$PREV-10000-42"
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
record
[ -f "$ROOT/run/wallview/events/$PREV-10000-42" ] || fail "incident not re-queued with its id"
teardown

record_setup record-modes
umask 022
previous_boot
record
[ "$(stat -c %a "$ROOT/run/wallview/last-boot")" = 600 ] || fail "last-boot mode"
[ "$(stat -c %a "$ROOT/data/wallview/log/boots")" = 600 ] || fail "boots mode"
teardown

setup event-spool
run event network_recovery warning "network restart fixed Wi-Fi after 200 s"
file=$(ls "$ROOT"/run/wallview/events/1a2b3c4d-* 2>/dev/null | head -n 1)
[ -n "$file" ] || fail "no spool file"
grep -qx 'kind=network_recovery' "$file" || fail "kind"
grep -qx 'severity=warning' "$file" || fail "severity"
grep -qx 'detail=network restart fixed Wi-Fi after 200 s' "$file" || fail "detail"
grep -q 'wallview-event: network_recovery' "$ROOT/run/wallview/log/messages" || fail "event not logged"
run event no_such_kind warning "x"
[ "$(ls "$ROOT"/run/wallview/events | grep -vc delivered)" = 1 ] || fail "unknown kind accepted"
run event kernel_crash critical "x"
[ -e "$ROOT/run/wallview/log/flush-now" ] || fail "critical did not request a flush"
long=$(head -c 400 /dev/zero | tr '\0' 'y')
run event storage_problem warning "$(printf 'a\001b')$long"
grep -qs "^detail=ab" "$ROOT"/run/wallview/events/* || fail "control characters kept"
[ "$(grep -hs '^detail=ab' "$ROOT"/run/wallview/events/* | wc -c)" -le 248 ] || fail "detail not capped"
teardown

setup incident-copy-and-delivery
tick_at 10
run event network_recovery warning "network restart fixed Wi-Fi"
name=$(ls "$ROOT/run/wallview/events" | grep -v delivered | head -n 1)
tick_at 12
[ -f "$ROOT/data/wallview/log/incidents/$name" ] || fail "incident not copied to /data"
run event network_recovery warning "network restart fixed Wi-Fi"
second=$(ls "$ROOT/run/wallview/events" | grep -v delivered | grep -v "^$name$" | head -n 1)
tick_at 14
[ ! -e "$ROOT/data/wallview/log/incidents/$second" ] || fail "merged incident copied too"
mv "$ROOT/run/wallview/events/$name" "$ROOT/run/wallview/events/delivered/$name"
tick_at 320
[ ! -e "$ROOT/data/wallview/log/incidents/$name" ] || fail "delivered copy not removed"
[ ! -e "$ROOT/run/wallview/events/delivered/$name" ] || fail "delivered file not removed"
grep -q "id=$name" "$ROOT/data/wallview/log/delivered" || fail "history entry missing"
teardown

setup delivered-without-data
tick_at 10
mkdir -p "$ROOT/run/wallview/events/delivered"
printf 'kind=x\n' > "$ROOT/run/wallview/events/delivered/1a2b3c4d-1-1"
touch "$ROOT/stub/unmounted"
tick_at 320
[ ! -e "$ROOT/run/wallview/events/delivered/1a2b3c4d-1-1" ] || fail "delivered file kept without /data"
teardown

setup shutdown-marker
tick_at 10
run shutdown --by wallview-health "Wi-Fi down for 1200 s"
grep -q '^boot=1a2b3c4d by=wallview-health up=10 utc=2026-12-02T01:02:03Z reason=Wi-Fi down for 1200 s$' "$ROOT/data/wallview/log/shutdown" || fail "marker: $(cat "$ROOT/data/wallview/log/shutdown")"
grep -q '^<14>wallview-shutdown: by=wallview-health reason=Wi-Fi down for 1200 s$' "$ROOT/dev/kmsg" || fail "kmsg line"
: > "$ROOT/dev/kmsg"
run shutdown --by rcK shutdown
grep -q 'by=wallview-health' "$ROOT/data/wallview/log/shutdown" || fail "rcK replaced the requester"
grep -q 'wallview-shutdown' "$ROOT/dev/kmsg" && fail "rcK added a requester line after a requested restart"
teardown

setup shutdown-begin
run shutdown-begin
grep -q '^<14>wallview-shutdown: by=rcK reason=shutdown$' "$ROOT/dev/kmsg" || fail "shutdown-begin line"
: > "$ROOT/dev/kmsg"
mkdir -p "$ROOT/run/wallview/log-state"
touch "$ROOT/run/wallview/log-state/shutdown-requested"
run shutdown-begin
[ -s "$ROOT/dev/kmsg" ] && fail "shutdown-begin after a requested restart"
teardown

setup clock-step
tick_at 10
echo 1764640400 > "$ROOT/stub/epoch"
tick_at 320
grep -qx 'kind=time_step' "$ROOT"/run/wallview/events/* 2>/dev/null || fail "clock step not reported"
grep -qs 'detail=clock stepped by 90 s' "$ROOT"/run/wallview/events/* || fail "step size wrong: $(grep -hs '^detail=' "$ROOT"/run/wallview/events/*)"
teardown

setup clock-without-step
tick_at 10
echo 1764640310 > "$ROOT/stub/epoch"
tick_at 320
[ -z "$(ls "$ROOT/run/wallview/events" 2>/dev/null | grep -v delivered)" ] || fail "a steady clock reported a step"
teardown

setup incidents-trimmed-are-counted
mkdir -p "$ROOT/data/wallview/log/incidents"
n=0
while [ "$n" -lt 101 ]; do
	printf 'kind=x\nseverity=warning\n' > "$ROOT/data/wallview/log/incidents/zzzzzzzz-$(printf '%010d' "$n")-1"
	touch -d "2026-01-01 0$((n / 60)):$(printf '%02d' $((n % 60))):00" "$ROOT/data/wallview/log/incidents/zzzzzzzz-$(printf '%010d' "$n")-1"
	n=$((n + 1))
done
tick_at 10
run event network_recovery warning "one more copy"
tick_at 12
[ "$(cat "$ROOT/data/wallview/log/incidents-dropped" 2>/dev/null)" = 2 ] || fail "trimmed copies not counted: $(cat "$ROOT/data/wallview/log/incidents-dropped" 2>/dev/null)"
teardown

setup diag-raw
mkdir -p "$ROOT/data/wallview/log"
echo "boot=$PREV seq=4 reason=manual_restart" > "$ROOT/data/wallview/log/boots"
run diag --raw > "$ROOT/diag.out"
grep -q '^== boot records$' "$ROOT/diag.out" || fail "diag sections"
grep -q "boot=$PREV seq=4" "$ROOT/diag.out" || fail "diag boot records"
run diag > /dev/null 2>&1 && fail "diag ran without redaction"
teardown

record_setup record-supervisor-real-sequence
previous_boot 1 0
health_now 1
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[ 1300.0] wallview-health: rebooting: Wi-Fi bad for 1225 s" "[ 1300.1] wallview-reboot: Wi-Fi bad for 1225 s" "[ 1300.5] wallview-shutdown: by=rcK reason=shutdown" "[ 1301.0] wallview-shutdown: by=rcK reason=shutdown" "[ 1302.0] reboot: Restarting system"
record
expect_reason "restart by supervisor"
expect_event supervisor_restart
grep -q 'Wi-Fi bad for 1225 s' "$ROOT/run/wallview/last-boot" || fail "supervisor reason missing: $(last_boot detail)"
teardown

record_setup record-supervisor-by-counter-without-console
previous_boot 1 0
health_now 2
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
marker $PREV rcK shutdown
record
expect_reason "power cut during restart"
[ "$(last_boot by)" = wallview-health ] || fail "supervisor not found from its counter: $(last_boot by)"
teardown

record_setup record-kexec
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  300.0] kexec_core: Starting new kernel" "[  300.1] psci: CPU1 killed (polled 0 ms)" "[  300.1] psci: CPU2 killed (polled 0 ms)" "[  300.2] Bye!"
record
expect_reason "test kexec"
expect_no_events
teardown

record_setup record-forced
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  300.0] sysrq: Resetting"
record
expect_reason "manual restart"
teardown

record_setup record-power-off
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  300.0] reboot: Power down"
record
expect_reason "manual restart"
teardown

record_setup record-hard-lockup
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  300.0] watchdog: CPU2: Watchdog detected hard LOCKUP on cpu 3"
record
expect_reason "kernel crash"
grep -q 'hard lockup' "$ROOT/run/wallview/last-boot" || fail "hard lockup detail"
teardown

record_setup record-thermal
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[  300.0] thermal thermal_zone0: soc-thermal: critical temperature reached" "[  300.1] reboot: HARDWARE PROTECTION reboot (Temperature too high)" "[  300.2] reboot: Restarting system"
record
expect_reason "overheating"
expect_event overheating
teardown

record_setup record-thermal-forged
previous_boot
marker $PREV rcK shutdown
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   20.0] process 'sh' launched '/tmp/x reboot: HARDWARE PROTECTION reboot (' with NULL argv" "[   21.0] check Watchdog detected hard LOCKUP on cpu 1" "[   50.0] reboot: Restarting system"
record
expect_reason "manual restart"
teardown

record_setup record-update
previous_boot
marker $PREV update "installing 1.2.0"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
record
expect_reason "restart for update"
expect_no_events
teardown

record_setup record-untagged-after-rescue
previous_boot 1 0 old-hash
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
console "[    0.5] Booting Linux"
record
expect_reason "unknown"
teardown

record_setup record-marker-of-this-boot-kept
previous_boot
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
marker 1a2b3c4d wallview-health "early restart"
record
[ -e "$ROOT/data/wallview/log/shutdown" ] || fail "marker of the current boot consumed"
teardown

record_setup record-stale-console-from-ring
echo "boot=dddddddd seq=3 prev=- reason=first_start by=- ending=- tries=0 health=0 slots=$EMPTY_SLOT,$EMPTY_SLOT detail=" > "$ROOT/data/wallview/log/boots"
echo "boot=$PREV seq=4 prev=dddddddd reason=manual_restart by=rcK ending=clean tries=1 health=0 slots=$EMPTY_SLOT,$EMPTY_SLOT detail=" >> "$ROOT/data/wallview/log/boots"
mkdir -p "$ROOT/sys/module/pstore/parameters" && echo ramoops > "$ROOT/sys/module/pstore/parameters/backend"
console "[    1.0] wallview-boot: id=dddddddd slot=primary version=x" "[   50.0] reboot: Restarting system"
record
grep -q 'boots ended before' "$ROOT/run/wallview/last-boot" && fail "stale console counted as an unrecorded boot"
expect_reason "unknown"
grep -q 'power stayed on' "$ROOT/run/wallview/last-boot" || fail "stale record not explained"
teardown

record_setup record-rollout-not-history-lost
echo "@ boot=$PREV seq=1 tries=1 up=5 utc=- time=none ino=1 to=0 window=1 today=1 kiosk=0 day=-" > "$ROOT/data/wallview/log/messages"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   50.0] reboot: Restarting system"
record
expect_reason "first start"
teardown

record_setup record-crash-dump
previous_boot
mkdir -p "$ROOT/data/wallview/pstore/1"
cat "$ROOT/proc/sys/kernel/random/boot_id" > "$ROOT/data/wallview/pstore/1/saved-by-boot-id"
printf 'Panic#1 Part1\n<6>[    1.000000] wallview-boot: id=%s slot=primary version=x\n<0>[   70.000000] Kernel panic - not syncing: Oops: Fatal exception at ffff800012345678\n' "$PREV" | gzip > "$ROOT/data/wallview/pstore/1/dmesg-ramoops-0.gz"
console "[    1.0] wallview-boot: id=$PREV slot=primary version=x" "[   70.0] Kernel panic - not syncing: Oops: Fatal exception at ffff800012345678"
record
expect_reason "kernel crash"
grep -q 'ffff800012345678' "$ROOT/run/wallview/last-boot" && fail "address kept in the detail"
grep -q 'Fatal exception' "$ROOT/run/wallview/last-boot" || fail "panic line missing"
teardown

setup incident-copied-after-data-returns
touch "$ROOT/stub/unmounted"
tick_at 10
run event network_recovery warning "while /data is away"
tick_at 12
rm "$ROOT/stub/unmounted"
tick_at 80
[ -n "$(ls "$ROOT/data/wallview/log/incidents" 2>/dev/null)" ] || fail "incident never copied after /data returned"
teardown

setup incident-copied-below-two-mib
echo 1000 > "$ROOT/stub/free"
tick_at 10
run event network_recovery warning "while /data is full"
tick_at 12
[ -n "$(ls "$ROOT/data/wallview/log/incidents" 2>/dev/null)" ] || fail "incident not copied below 2 MiB"
teardown

setup requeue-skips-partial-copies
mkdir -p "$ROOT/data/wallview/log/incidents" "$ROOT/run/wallview/log-state"
echo 5 > "$ROOT/run/wallview/log-state/seq"
printf 'kind=network_recovery\nsev' > "$ROOT/data/wallview/log/incidents/aaaaaaaa-0000010000-42.tmp"
printf 'kind=network_recovery\n' > "$ROOT/data/wallview/log/incidents/.aaaaaaaa-0000010001-42"
export WALLVIEW_LOG_DATA_WAIT=0
run boot-record
[ -z "$(ls "$ROOT/run/wallview/events" 2>/dev/null | grep -v delivered)" ] || fail "partial copy re-queued"
[ ! -e "$ROOT/data/wallview/log/incidents/aaaaaaaa-0000010000-42.tmp" ] || fail "partial copy kept"
teardown

setup info-events-removed
tick_at 10
run event time_step info "test step"
tick_at 12
[ -n "$(ls "$ROOT/run/wallview/events" | grep -v delivered)" ] || fail "info event removed before the agent could read it"
tick_at 80
[ -z "$(ls "$ROOT/run/wallview/events" | grep -v delivered)" ] || fail "info event kept"
teardown

setup spool-cap-by-age
mkdir -p "$ROOT/run/wallview/events/delivered"
n=0
while [ "$n" -lt 100 ]; do
	printf 'kind=x\nseverity=warning\n' > "$ROOT/run/wallview/events/zzzzzzzz-$(printf '%010d' $((100 - n)))-1"
	touch -d "2026-01-01 0$((n / 60)):$(printf '%02d' $((n % 60))):00" "$ROOT/run/wallview/events/zzzzzzzz-$(printf '%010d' $((100 - n)))-1"
	n=$((n + 1))
done
run event network_recovery warning "one more"
[ -e "$ROOT/run/wallview/events/zzzzzzzz-0000000100-1" ] || fail "oldest by time dropped"
[ ! -e "$ROOT/run/wallview/events/zzzzzzzz-0000000090-1" ] || fail "eleventh oldest by time kept"
teardown

setup incident-copy-failure-backoff
tick_at 10
stub fsync <<EOF
#!/bin/sh
case "\$1" in
*/incidents/.*) exit 1 ;;
esac
echo "fsync \$*" >> "$ROOT/calls"
EOF
run event network_recovery warning "copy will fail"
tick_at 12
tick_at 14
tick_at 16
[ "$(grep -c '^@ boot=' "$ROOT/data/wallview/log/messages")" -le 1 ] || fail "flush every cycle while copies fail"
teardown

setup incident-job-keeps-skip-record
echo 1000 > "$ROOT/stub/free"
tick_at 10
line "user.info test: skipped line"
run event network_recovery warning "while /data is full"
tick_at 12
[ "$(state SKIPPED)" -ge 1 ] || fail "skip record erased by the incident job"
teardown

setup time-from-home-assistant
echo 1970 > "$ROOT/stub/year"
echo 1764640000 > "$ROOT/run/wallview/time-ha"
tick_at 10
line "user.info test: with time from Home Assistant"
echo 1 > "$ROOT/run/wallview/log/flush-now"
tick_at 12
expect_target ' time=ha '
teardown

setup event-kind-with-space
run event "kernel_crash overheating" critical "x"
[ -z "$(ls "$ROOT/run/wallview/events" 2>/dev/null | grep -v delivered)" ] || fail "kind with a space accepted"
teardown

setup diag-refuses-without-redaction
run diag > "$ROOT/diag.out" 2> "$ROOT/diag.err"
[ $? -ne 0 ] || fail "diag ran without redaction"
grep -q 'must not be posted' "$ROOT/diag.err" || fail "refusal does not warn about the raw report"
stub wallview-agent <<'EOF'
#!/bin/sh
cat
EOF
run diag > "$ROOT/diag.out" 2>&1 && fail "diag trusted a redaction that changes nothing"
teardown

respawn_setup() {
	setup "$1"
	mkdir -p "$ROOT/run/wallview/log-state" "$ROOT/orphan"
	sed "s|/run/|$ROOT/run/|g" "$LOG_INIT" > "$ROOT/etc/init.d/S07wallview-log"
	stub wallview-log <<EOF
#!/bin/sh
echo "wallview-log \$1" >> "$ROOT/calls"
EOF
	echo 9999997 > "$ROOT/run/wallview-log-loop.pid"
}

respawn() {
	"$TEST_SHELL" "$ROOT/etc/init.d/S07wallview-log" respawn
}

respawn_setup s07-respawn-replaces-a-dead-loop
cp "$(command -v sleep)" "$ROOT/orphan/wallview-log"
"$ROOT/orphan/wallview-log" 30 &
orphan=$!
echo "$orphan" > "$ROOT/run/wallview/log-state/daemon.pid"
respawn
sleep 0.5
if kill -0 "$orphan" 2>/dev/null; then
	fail "the daemon of the dead loop still runs"
	kill "$orphan"
fi
wait "$orphan" 2>/dev/null
loop=$(cat "$ROOT/run/wallview-log-loop.pid")
{ [ "$loop" != 9999997 ] && kill -0 "$loop" 2>/dev/null; } || fail "loop not started"
grep -q "wallview-log daemon" "$ROOT/calls" || fail "daemon not started"
grep -q "boot-record" "$ROOT/calls" && fail "respawn ran the boot record again"
respawn
[ "$(cat "$ROOT/run/wallview-log-loop.pid")" = "$loop" ] || fail "a running loop was started again"
touch "$ROOT/run/wallview/stopping"
kill "$loop" 2>/dev/null
teardown

respawn_setup s07-respawn-while-stopping
touch "$ROOT/run/wallview/stopping"
respawn
[ "$(cat "$ROOT/run/wallview-log-loop.pid")" = 9999997 ] || fail "loop started while stopping"
[ -e "$ROOT/run/wallview/stopping" ] || fail "respawn removed the stopping flag"
[ -s "$ROOT/calls" ] && fail "respawn ran something while stopping: $(cat "$ROOT/calls")"
teardown

if [ "$FAILED" -eq 0 ]; then
	echo "all log tests passed"
else
	echo "$FAILED log test failures"
	exit 1
fi
