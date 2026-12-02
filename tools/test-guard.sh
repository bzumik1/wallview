#!/bin/bash
set -euo pipefail

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
SOURCE=$WALLVIEW/initramfs/state/wallview-state.c
DISK_SECTORS=7983104
METADATA_START=4505600
METADATA_SECTORS=32768
LAYOUT="misc 32768 8192
backup 335872 229376
cache 573440 786432
system 1359872 3145728
metadata 4505600 32768
stback 5883904 2097152"
CMD="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60"
CMDLINE_LEGACY="$CMD wallview.slot=primary"
CMDLINE_A="rauc.slot=A $CMD wallview.slot=primary"
REBOOT_STATUS=100

work=$(mktemp -d -p /var/tmp wallview-guard-test.XXXXXX)
results=$work/results
mkdir "$results"
result_file=$results/main
base=""
top=""
other=""
dm_name=""
case_pids=()
case_names=()

kill_guards() {
	local pidfile pid
	for pidfile in "$work"/guard-*/pid; do
		[ -s "$pidfile" ] || continue
		pid=$(cat "$pidfile")
		[ "$(cat "/proc/$pid/comm" 2>/dev/null)" != wallview-guard ] || sudo kill -KILL "$pid"
	done
}
cleanup() {
	set +e
	kill_guards
	for pid in "${case_pids[@]}"; do
		kill "$pid" 2>/dev/null
	done
	kill_guards
	wait 2>/dev/null
	[ -z "$other" ] || sudo losetup -d "$other"
	[ -z "$top" ] || sudo losetup -d "$top"
	if [ -n "$dm_name" ]; then
		udevadm settle -t 10 2>/dev/null
		sudo dmsetup remove --retry "$dm_name"
	fi
	[ -z "$base" ] || sudo losetup -d "$base"
	sudo rm -rf "$work"
}
trap cleanup EXIT

ok() {
	echo "ok   $1" >> "$result_file"
	[ -n "${quiet:-}" ] || echo "ok   $1"
}
not_ok() {
	{
		echo "FAIL $1"
		[ -z "${2:-}" ] || echo "     $2"
	} >> "$result_file"
	if [ -z "${quiet:-}" ]; then
		echo "FAIL $1"
		[ -z "${2:-}" ] || echo "     $2"
	fi
}
check() {
	local label=$1
	shift
	if "$@"; then ok "$label"; else not_ok "$label"; fi
}
section() {
	echo
	echo "== $1"
}
in_background() {
	local name=$1
	shift
	(
		result_file=$results/$name
		quiet=1
		"$@"
	) &
	case_pids+=($!)
	case_names+=("$name")
}
collect() {
	local pid name
	for pid in "${case_pids[@]}"; do
		wait "$pid" || true
	done
	for name in "${case_names[@]}"; do
		cat "$results/$name" 2>/dev/null || not_ok "$name produced no results"
	done
	case_pids=()
	case_names=()
}

for name in misc backup cache system metadata stback; do
	if grep -qsx "PARTNAME=$name" /sys/class/block/*/uevent; then
		echo "a block device with PARTNAME=$name already exists in this VM, the test needs the names to itself" >&2
		exit 1
	fi
done

section "build"
cc -O2 -s -static -Wall -Wextra -Werror -o "$work/wallview-state" "$SOURCE"
cc -O2 -static -Wall -Wextra -Werror -o "$work/wallview-state-symbols" "$SOURCE"
cc -O2 -static -Wall -Wextra -Werror -DWALLVIEW_GUARD_TEST -o "$work/wallview-state-guard-test" "$SOURCE"
ln -s wallview-state-guard-test "$work/wallview-guard"
ok "production and test builds with cc -O2 -static -Wall -Wextra -Werror"
check "the production build calls reboot(2)" grep -qw reboot <(nm "$work/wallview-state-symbols")
check "the test build has no reboot(2)" bash -c '! nm "$1" | grep -qw reboot' sh "$work/wallview-state-guard-test"
check "the production build has no guard test hooks" bash -c '! grep -q WALLVIEW_GUARD_TEST "$1"' sh "$work/wallview-state"

cat > "$work/run.py" <<'EOF'
import os
import sys
import time

boottime, cmdline, kmsg, pidfile, run, null, *command = sys.argv[1:]
if boottime != "-":
    os.unshare(os.CLONE_NEWTIME)
    seconds, nanoseconds = divmod(int(boottime) * 10**9 - time.clock_gettime_ns(time.CLOCK_BOOTTIME), 10**9)
    with open("/proc/self/timens_offsets", "w") as offsets:
        offsets.write(f"boottime {seconds} {nanoseconds}")
script = '''
mount --bind "$1" /proc/cmdline || exit 125
[ "$2" = - ] || mount --bind "$2" /dev/kmsg || exit 125
[ "$4" = - ] || mount --bind "$4" /run || exit 125
[ "$3" = - ] || echo $$ > "$3"
null=$5
shift 5
[ "$null" = - ] && exec "$@"
mount --bind "$null" /dev/null || exit 125
exec "$@" 0<&- 1>&- 2>&-
'''
os.execvp("unshare", ["unshare", "-m", "sh", "-c", script, "sh", cmdline, kmsg, pidfile, run, null] + command)
EOF
printf '%s\n' "$CMDLINE_A" > "$work/tool-cmdline"

tool() {
	sudo python3 -I "$work/run.py" 3600 "$work/tool-cmdline" - - - - "$work/wallview-state" "$@"
}
records() {
	if ! tool "$@" > "$work/tool.out" 2>&1; then
		echo "wallview-state $* failed: $(cat "$work/tool.out")" >&2
		exit 1
	fi
}
flip_byte() {
	local byte
	byte=$(sudo dd if="$1" bs=1 skip="$2" count=1 status=none | od -An -tu1 | tr -d ' ')
	printf "$(printf '\\%03o' $((byte ^ 255)))" | sudo dd of="$1" bs=1 seek="$2" conv=notrunc,fsync status=none
}

now_ns() { date +%s%N; }
between() { awk -v value="$1" -v low="$2" -v high="$3" 'BEGIN { exit !(value != "" && value >= low && value <= high) }'; }
seconds_since() { awk -v start="$(cat "$1")" -v end="$2" 'BEGIN { printf "%.1f", (end - start) / 1e9 }'; }

new_guard() {
	mkdir "$work/guard-$1" "$work/guard-$1/run"
	: > "$work/guard-$1/kmsg"
	[ "${2:-}" = no-device ] || : > "$work/guard-$1/watchdog"
}
device_of() { echo "$work/guard-$1/watchdog"; }
start_guard() {
	local name=$1 boottime=$2 cmdline=$3 device=${4:-$work/guard-$1/watchdog} null=${5:--} dir=$work/guard-$1 pid
	printf '%s\n' "$cmdline" > "$dir/cmdline"
	now_ns > "$dir/started"
	setsid sudo env WALLVIEW_GUARD_TEST_WATCHDOG="$device" WALLVIEW_GUARD_TEST_PINGS="$dir/pings" \
		python3 -I "$work/run.py" "$boottime" "$dir/cmdline" "$dir/kmsg" "$dir/pid" "$dir/run" "$null" "$work/wallview-guard" \
		< /dev/null > "$dir/output" 2>&1 &
	echo $! > "$dir/sudo"
	for _ in $(seq 1 100); do
		[ -s "$dir/pid" ] && break
		sleep 0.05
	done
	if [ ! -s "$dir/pid" ]; then
		not_ok "$name: the guard did not start" "$(cat "$dir/output")"
		return 1
	fi
	pid=$(cat "$dir/pid")
	for _ in $(seq 1 100); do
		[ "$(cat "/proc/$pid/comm" 2>/dev/null)" = sh ] || return 0
		sleep 0.02
	done
}
guard_pid() { cat "$work/guard-$1/pid"; }
running() {
	local pid state
	pid=$(guard_pid "$1")
	[ "$(cat "/proc/$pid/comm" 2>/dev/null)" = wallview-guard ] || return 1
	state=$(awk '/^State:/ { print $2 }' "/proc/$pid/status" 2>/dev/null)
	[ -n "$state" ] && [ "$state" != Z ] && [ "$state" != T ]
}
signal_guard() {
	if running "$1"; then
		sudo kill -s "$2" "$(guard_pid "$1")"
	fi
}
wait_exit() {
	local deadline=$(($(now_ns) + $2 * 1000000000))
	while running "$1"; do
		[ "$(now_ns)" -lt "$deadline" ] || return 1
		sleep 0.1
	done
	now_ns > "$work/guard-$1/ended"
}
reap() {
	status=0
	wait "$(cat "$work/guard-$1/sudo")" 2>/dev/null || status=$?
}
stop_guard() {
	signal_guard "$1" KILL || true
	reap "$1"
}
logged() { grep -qF -- "<14>wallview-guard: $2" "$work/guard-$1/kmsg"; }
wait_logged() {
	local deadline=$(($(now_ns) + $3 * 1000000000))
	until logged "$1" "$2"; do
		[ "$(now_ns)" -lt "$deadline" ] || return 1
		sleep 0.1
	done
	now_ns > "$work/guard-$1/found"
}
kmsg_of() { tr '\n' '|' < "$work/guard-$1/kmsg" | head -c 900; }
pings_of() { tr '\n' ' ' < "$work/guard-$1/pings" 2>/dev/null | head -c 900; }
keepalives() { awk '$1 == "keepalive"' "$work/guard-$1/pings" 2>/dev/null | wc -l; }
event_time() { awk -v event="$2" '$1 == event { print $NF; exit }' "$work/guard-$1/pings" 2>/dev/null; }
no_event() { ! grep -q "^$2 " "$work/guard-$1/pings" 2>/dev/null; }
last_event() { awk 'END { print $1 }' "$work/guard-$1/pings" 2>/dev/null; }
regular_pings() {
	awk '$1 == "keepalive" { if (count && ($2 - last < 4.9 || $2 - last > 5.6)) bad = 1; last = $2; count++ }
		END { exit !(count >= 2 && !bad) }' "$work/guard-$1/pings" 2>/dev/null
}
never_written() { [ ! -s "$(device_of "$1")" ]; }
mode_of() {
	local file=$work/guard-$1/run/wallview-guard.mode
	if [ -e "$file" ]; then cat "$file"; else echo none; fi
}
mode_is() { [ "$(mode_of "$1")" = "$2" ] && [ ! -e "$work/guard-$1/run/wallview-guard.mode.tmp" ]; }
expect_mode() {
	if mode_is "$1" "$2"; then ok "$3: mode file says $2"; else not_ok "$3: mode file says $2" "it says $(mode_of "$1")"; fi
}
fds_of() {
	local pid=$1 want fd
	want=$(stat -c %d:%i "$2")
	for fd in $(sudo ls "/proc/$pid/fd"); do
		[ "$(sudo stat -L -c %d:%i "/proc/$pid/fd/$fd" 2>/dev/null)" != "$want" ] || echo "$fd"
	done
}
all_above_standard() {
	[ -n "$1" ] || return 1
	for fd in $1; do
		[ "$fd" -ge 3 ] || return 1
	done
}
expect_logged() {
	if wait_logged "$1" "$3" "${4:-5}"; then ok "$2"; else not_ok "$2" "kmsg: $(kmsg_of "$1")"; fi
}
expect_reboot() {
	local name=$1 label=$2 low=$3 high=$4 time
	if wait_exit "$name" "$5"; then
		reap "$name"
		time=$(event_time "$name" reboot)
		if [ "$status" = "$REBOOT_STATUS" ] && between "$time" "$low" "$high" && [ "$(last_event "$name")" = reboot ] && regular_pings "$name"; then
			ok "$label: reboot at $time s of uptime, after the last ping"
		else
			not_ok "$label" "exit $status, pings: $(pings_of "$name") kmsg: $(kmsg_of "$name")"
		fi
	else
		not_ok "$label: no reboot" "pings: $(pings_of "$name") kmsg: $(kmsg_of "$name")"
		stop_guard "$name"
	fi
}
expect_feeding() {
	if running "$1" && no_event "$1" reboot && regular_pings "$1" && never_written "$1"; then
		ok "$2"
	else
		not_ok "$2" "pings: $(pings_of "$1") kmsg: $(kmsg_of "$1")"
	fi
}

make_disk() {
	truncate -s $((DISK_SECTORS * 512)) "$1"
	{
		echo "label: gpt"
		while read -r name start size; do
			echo "start=$start, size=$size, name=$name"
		done <<< "$2"
	} | sfdisk --quiet "$1"
}
wait_partitions() {
	for _ in $(seq 1 100); do
		if [ -b "${1}p$2" ]; then
			udevadm settle -t 10 2>/dev/null || true
			return 0
		fi
		sleep 0.1
	done
	echo "partitions of $1 did not appear" >&2
	exit 1
}
attach_top() {
	top=$(sudo losetup -f --show -P --direct-io=on "/dev/mapper/$dm_name")
	wait_partitions "$top" 6
	P_METADATA=${top}p5
}
detach_top() {
	local sysname=${top#/dev/}p5
	sudo losetup -d "$top"
	top=""
	for _ in $(seq 1 100); do
		[ -e "/sys/class/block/$sysname" ] || return 0
		sleep 0.1
	done
	echo "partitions of the detached disk did not disappear" >&2
	exit 1
}
dm_table() {
	local end=$((METADATA_START + METADATA_SECTORS))
	if [ "$1" = error ]; then
		printf '0 %s linear %s 0\n%s %s error\n%s %s linear %s %s\n' "$METADATA_START" "$base" "$METADATA_START" "$METADATA_SECTORS" \
			"$end" "$((DISK_SECTORS - end))" "$base" "$end"
	else
		printf '0 %s linear %s 0\n' "$DISK_SECTORS" "$base"
	fi
}
metadata_reads() {
	dm_table "$1" | sudo dmsetup load "$dm_name"
	sudo dmsetup resume "$dm_name"
	sudo blockdev --flushbufs "/dev/mapper/$dm_name"
}
trial_record() {
	records --admin init
	records --admin slot-set A status=trial primary
	records --admin slot-set B status=good
}

case_deadman() {
	new_guard deadman
	start_guard deadman 590 "$CMDLINE_A wallview.deadman=1" || return
	if wait_exit deadman 5; then ok "deadman: exits at once"; else not_ok "deadman: exits at once"; stop_guard deadman; return; fi
	reap deadman
	check "deadman: exit status 0 (got $status)" [ "$status" = 0 ]
	check "deadman: says why" logged deadman "wallview.deadman=1 is on the kernel command line: the watchdog is not opened"
	check "deadman: never opens the watchdog" no_event deadman open
	check "deadman: never pings" [ "$(keepalives deadman)" = 0 ]
	expect_mode deadman deadman "deadman"
}

case_missing() {
	local elapsed
	new_guard missing no-device
	start_guard missing 100 "$CMDLINE_LEGACY" || return
	if ! wait_exit missing 40; then
		not_ok "missing /dev/watchdog: the guard did not give up" "kmsg: $(kmsg_of missing)"
		stop_guard missing
		return
	fi
	reap missing
	elapsed=$(seconds_since "$work/guard-missing/started" "$(cat "$work/guard-missing/ended")")
	check "missing /dev/watchdog: retried for 30 s, then exited (${elapsed} s, exit $status)" \
		bash -c '[ "$1" = 1 ] && awk -v e="$2" "BEGIN { exit !(e >= 29.5 && e <= 34) }"' sh "$status" "$elapsed"
	check "missing /dev/watchdog: logged the wait" logged missing "waiting for /dev/watchdog: No such file or directory"
	check "missing /dev/watchdog: logged the exit" logged missing "cannot open /dev/watchdog for 30 s: No such file or directory, exiting"
	check "missing /dev/watchdog: never pinged" [ "$(keepalives missing)" = 0 ]
	expect_mode missing no-watchdog "missing /dev/watchdog"
}

case_late() {
	local opened
	new_guard late no-device
	start_guard late 100 "$CMDLINE_LEGACY" || return
	sleep 5
	check "watchdog appearing after 5 s: no mode file before it is open" mode_is late none
	: > "$(device_of late)"
	sleep 7
	expect_mode late feeder "watchdog appearing after 5 s"
	opened=$(event_time late open)
	check "watchdog appearing after 5 s: opened at $opened s of uptime" between "$opened" 105 107.5
	check "watchdog appearing after 5 s: logged" grep -qE "<14>wallview-guard: /dev/watchdog opened after [5-7] s" "$work/guard-late/kmsg"
	check "watchdog appearing after 5 s: pings from then on" [ "$(keepalives late)" -ge 2 ]
	expect_feeding late "watchdog appearing after 5 s: still feeding"
	stop_guard late
}

case_busy() {
	local elapsed
	new_guard holder
	start_guard holder 100 "$CMDLINE_LEGACY" || return
	sleep 1
	new_guard busy no-device
	start_guard busy 100 "$CMDLINE_LEGACY" "$(device_of holder)" || return
	if ! wait_exit busy 40; then
		not_ok "busy /dev/watchdog: the second guard did not give up" "kmsg: $(kmsg_of busy)"
		stop_guard busy
		stop_guard holder
		return
	fi
	reap busy
	elapsed=$(seconds_since "$work/guard-busy/started" "$(cat "$work/guard-busy/ended")")
	check "busy /dev/watchdog: a second guard retried for 30 s, then exited (${elapsed} s, exit $status)" \
		bash -c '[ "$1" = 1 ] && awk -v e="$2" "BEGIN { exit !(e >= 29.5 && e <= 34) }"' sh "$status" "$elapsed"
	check "busy /dev/watchdog: logged the wait" logged busy "waiting for /dev/watchdog: Device or resource busy"
	check "busy /dev/watchdog: logged the exit" logged busy "cannot open /dev/watchdog for 30 s: Device or resource busy, exiting"
	check "busy /dev/watchdog: the second guard never pinged" [ "$(keepalives busy)" = 0 ]
	expect_mode busy no-watchdog "busy /dev/watchdog, the second guard"
	expect_mode holder feeder "busy /dev/watchdog, the first guard"
	expect_feeding holder "busy /dev/watchdog: the first guard kept feeding"
	stop_guard holder
}

case_open_error() {
	new_guard eisdir no-device
	mkdir "$(device_of eisdir)"
	start_guard eisdir 100 "$CMDLINE_LEGACY" || return
	if wait_exit eisdir 5; then ok "other open error: exits at once"; else not_ok "other open error: exits at once"; stop_guard eisdir; return; fi
	reap eisdir
	check "other open error: exit status 1 (got $status)" [ "$status" = 1 ]
	check "other open error: logged" logged eisdir "cannot open /dev/watchdog: Is a directory, exiting"
	expect_mode eisdir no-watchdog "other open error"
}

case_legacy() {
	local pid count
	new_guard legacy
	start_guard legacy 590 "$CMDLINE_LEGACY" || return
	pid=$(guard_pid legacy)
	sleep 1
	check "start: oom_score_adj is -1000" [ "$(cat "/proc/$pid/oom_score_adj" 2>/dev/null)" = -1000 ]
	check "start: in its own session" [ "$(awk '{ print $6 }' "/proc/$pid/stat" 2>/dev/null)" = "$pid" ]
	check "start: stdio is /dev/null" bash -c 'for fd in 0 1 2; do [ "$(sudo readlink "/proc/$1/fd/$fd")" = /dev/null ] || exit 1; done' sh "$pid"
	check "start: the process is called wallview-guard" [ "$(cat "/proc/$pid/comm")" = wallview-guard ]
	check "start: memory locked ($(awk '/^VmLck:/ { print $2 }' "/proc/$pid/status") kB)" \
		bash -c '[ "$(awk "/^VmLck:/ { print \$2 }" "/proc/$1/status")" -gt 0 ]' sh "$pid"
	check "legacy (no rauc.slot=): plain feeder" logged legacy "no rauc.slot= on the kernel command line: plain feeder"
	expect_mode legacy feeder "legacy (no rauc.slot=)"
	check "feeding: logged with the timeout" logged legacy "feeding /dev/watchdog, timeout 20 s, a ping every 5 s"
	check "feeding: open, then the timeout set to 20 s, then a ping" \
		[ "$(awk 'NR <= 3 { printf "%s%s ", $1, ($1 == "settimeout" ? $2 : "") }' "$work/guard-legacy/pings")" = "open settimeout20 keepalive " ]
	sleep 5
	for signal in TERM INT HUP PIPE QUIT ALRM TSTP TTIN TTOU XCPU XFSZ VTALRM PROF WINCH URG 29 30 40 64; do
		signal_guard legacy "$signal" || not_ok "cannot send signal $signal to the guard"
	done
	sleep 9
	check "SIGTERM, SIGINT, SIGHUP, SIGPIPE, SIGQUIT, SIGALRM, the stop signals and real-time signals are ignored" running legacy
	check "pings every 5 s ($(keepalives legacy) pings in 15 s)" bash -c '[ "$1" -ge 3 ]' sh "$(keepalives legacy)"
	expect_feeding legacy "plain feeder: regular pings past 600 s of uptime, no reboot, nothing written to the device"
	count=$(keepalives legacy)
	signal_guard legacy KILL
	if wait_exit legacy 3; then ok "SIGKILL ends the guard"; else not_ok "SIGKILL ends the guard"; fi
	reap legacy
	sleep 6
	check "SIGKILL stops the pings ($count before, $(keepalives legacy) after 6 s)" [ "$(keepalives legacy)" = "$count" ]
	check "never a write to the device" never_written legacy
}

case_test_deadline() {
	new_guard test
	start_guard test 891 "$CMDLINE_A wallview.test=1" || return
	check "test mode: logged" logged test "wallview.test=1: reboot at 900 s of uptime unless SIGUSR2 arrives"
	expect_mode test test "test mode"
	expect_reboot test "test mode without SIGUSR2" 900 901.5 15
	check "test mode without SIGUSR2: logged the reason" logged test "test deadline without SIGUSR2, rebooting"
	check "test mode: nothing written to the device" never_written test
}

case_test_stay() {
	new_guard stay
	start_guard stay 891 "$CMDLINE_A wallview.test=1" || return
	sleep 2
	signal_guard stay USR2
	expect_logged stay "test mode with SIGUSR2: cancelled" "SIGUSR2: the test deadline is cancelled, plain feeder" 3
	sleep 10
	expect_feeding stay "test mode with SIGUSR2: still feeding past 900 s of uptime"
	expect_mode stay test "test mode with SIGUSR2 (written once, at the decision)"
	stop_guard stay
}

case_closed_stdio() {
	local pid
	new_guard closed
	python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$work/guard-closed/null"
	start_guard closed 590 "$CMDLINE_LEGACY" "$(device_of closed)" "$work/guard-closed/null" || return
	pid=$(guard_pid closed)
	sleep 7
	check "closed stdio, no /dev/null: logged" logged closed "feeding /dev/watchdog, timeout 20 s, a ping every 5 s"
	check "closed stdio, no /dev/null: /dev/kmsg kept above descriptor 2 ($(fds_of "$pid" "$work/guard-closed/kmsg" | tr '\n' ' '))" \
		all_above_standard "$(fds_of "$pid" "$work/guard-closed/kmsg")"
	check "closed stdio, no /dev/null: the watchdog kept above descriptor 2 ($(fds_of "$pid" "$(device_of closed)" | tr '\n' ' '))" \
		all_above_standard "$(fds_of "$pid" "$(device_of closed)")"
	expect_feeding closed "closed stdio, no /dev/null: still feeding"
	expect_mode closed feeder "closed stdio, no /dev/null"
	stop_guard closed
}

expect_plain_feeder() {
	local name=$1 label=$2 text=$3
	new_guard "$name"
	start_guard "$name" 595 "$CMDLINE_A" || return
	expect_logged "$name" "$label: $text" "$text"
	expect_mode "$name" feeder "$label"
	sleep 8
	expect_feeding "$name" "$label: pinging past 600 s of uptime, no reboot"
	stop_guard "$name"
}

section "partition table not as expected, watchdog missing, late, busy, deadman (in parallel)"
make_disk "$work/wrong.img" "${LAYOUT/misc 32768 8192/misc 32776 8184}"
other=$(sudo losetup -f --show -P "$work/wrong.img")
wait_partitions "$other" 6
in_background deadman case_deadman
in_background missing case_missing
in_background late case_late
in_background busy case_busy
in_background eisdir case_open_error
new_guard wrong
start_guard wrong 590 "$CMDLINE_A"
sleep 10
check "wrong partition table: no mode file while searching" mode_is wrong none
if wait_logged wrong "metadata not usable for 60 s (partition misc (${other#/dev/}p1) starts at sector 32776" 70; then
	ok "wrong partition table: plain feeder after 60 s ($(seconds_since "$work/guard-wrong/started" "$(cat "$work/guard-wrong/found")") s)"
else
	not_ok "wrong partition table: plain feeder after 60 s" "kmsg: $(kmsg_of wrong)"
fi
check "wrong partition table: pinged while searching ($(keepalives wrong) pings)" bash -c '[ "$1" -ge 12 ]' sh "$(keepalives wrong)"
expect_mode wrong feeder "wrong partition table, after the 60 s search"
collect
sudo losetup -d "$other"
other=""

section "test disk with a device-mapper layer for read errors; metadata appearing after the search"
make_disk "$work/disk.img" "$LAYOUT"
base=$(sudo losetup -f --show "$work/disk.img")
dm_name=wvguard-test-$$
dm_table linear | sudo dmsetup create "$dm_name"
attach_top
check "the test disk reads metadata with direct I/O" [ "$(cat "/sys/block/${top#/dev/}/loop/dio")" = 1 ]
trial_record
check "the record names A on trial" bash -c 'sudo python3 -I "$1" 3600 "$2" - - - - "$3" is-trial' sh "$work/run.py" "$work/tool-cmdline" "$work/wallview-state"
sleep 3
check "metadata with a trial record appearing after the 60 s search: no trial" bash -c '! grep -q "on trial" "$1"' sh "$work/guard-wrong/kmsg"
expect_feeding wrong "wrong partition table, then metadata after the search: pinging past 600 s of uptime, no reboot"
expect_mode wrong feeder "wrong partition table, then metadata after the search"
stop_guard wrong

section "unreadable metadata; pings, signals and test mode (in parallel)"
metadata_reads error
in_background legacy case_legacy
in_background test case_test_deadline
in_background stay case_test_stay
in_background closed case_closed_stdio
new_guard unreadable
start_guard unreadable 590 "$CMDLINE_A"
sleep 10
check "unreadable metadata: no mode file while searching" mode_is unreadable none
if wait_logged unreadable "metadata not usable for 60 s (cannot read the state record in $P_METADATA: Input/output error)" 70; then
	ok "unreadable metadata: plain feeder after 60 s ($(seconds_since "$work/guard-unreadable/started" "$(cat "$work/guard-unreadable/found")") s)"
else
	not_ok "unreadable metadata: plain feeder after 60 s" "kmsg: $(kmsg_of unreadable)"
fi
sleep 6
expect_feeding unreadable "unreadable metadata: pinging past 600 s of uptime, no reboot"
expect_mode unreadable feeder "unreadable metadata, after the 60 s search"
stop_guard unreadable
collect
metadata_reads linear

section "plain feeder by record"
records --admin clear
expect_plain_feeder norecord "no record" "no valid state record in $P_METADATA: plain feeder"
trial_record
flip_byte "$P_METADATA" 100
flip_byte "$P_METADATA" 4196
check "both record copies of the trial have a wrong CRC" bash -c 'sudo python3 -I "$1" 3600 "$2" - - - - "$3" status | grep -qx record=invalid' \
	sh "$work/run.py" "$work/tool-cmdline" "$work/wallview-state"
expect_plain_feeder invalid "invalid record naming A on trial" "no valid state record in $P_METADATA: plain feeder"
records --admin init
records --admin slot-set A status=good primary
expect_plain_feeder good "good slot" "slot A is good: plain feeder"
records --admin slot-set A status=bad
records --admin slot-set B status=good primary
expect_plain_feeder bad "bad slot" "slot A is bad: plain feeder"

section "trial"
trial_record
new_guard trial
start_guard trial 591 "$CMDLINE_A"
expect_logged trial "trial: entered on a valid record" "slot A is on trial: reboot at 600 s of uptime unless it is marked good" 3
expect_mode trial trial "trial"
signal_guard trial USR1
expect_logged trial "trial: SIGUSR1 without mark-good keeps the trial" "SIGUSR1: slot A is on trial, the trial continues" 3
expect_reboot trial "trial deadline" 600 601.5 14
check "trial deadline: re-read once more" logged trial "deadline: slot A is on trial, the trial continues"
check "trial deadline: logged the reboot" logged trial "trial deadline: slot A was not marked good, rebooting"
check "trial deadline: nothing written to the device" never_written trial

trial_record
new_guard usr1
start_guard usr1 590 "$CMDLINE_A"
expect_logged usr1 "SIGUSR1 after mark-good: trial entered" "slot A is on trial" 3
records mark-good
signal_guard usr1 USR1
expect_logged usr1 "SIGUSR1 after mark-good: plain feeder" "SIGUSR1: slot A is marked good: plain feeder" 3
sleep 11
expect_feeding usr1 "SIGUSR1 after mark-good: pinging past 600 s of uptime, no reboot"
expect_mode usr1 trial "SIGUSR1 after mark-good (written once, at the decision)"
stop_guard usr1

trial_record
new_guard lost
start_guard lost 520 "$CMDLINE_A"
expect_logged lost "lost SIGUSR1: trial entered" "slot A is on trial" 3
records mark-good
if wait_logged lost "re-read: slot A is marked good: plain feeder" 35 &&
	between "$(seconds_since "$work/guard-lost/started" "$(cat "$work/guard-lost/found")")" 29 32.5; then
	ok "lost SIGUSR1: the 30 s re-read finds mark-good ($(seconds_since "$work/guard-lost/started" "$(cat "$work/guard-lost/found")") s)"
else
	not_ok "lost SIGUSR1: the 30 s re-read finds mark-good" "kmsg: $(kmsg_of lost)"
fi
expect_feeding lost "lost SIGUSR1: still feeding"
stop_guard lost

trial_record
new_guard lastread
start_guard lastread 594 "$CMDLINE_A"
expect_logged lastread "lost SIGUSR1 in the last 30 s: trial entered" "slot A is on trial" 3
records mark-good
expect_logged lastread "lost SIGUSR1 in the last 30 s: the re-read at the deadline finds mark-good" \
	"deadline: slot A is marked good: plain feeder" 10
sleep 2
expect_feeding lastread "lost SIGUSR1 in the last 30 s: pinging past 600 s of uptime, no reboot"
stop_guard lastread

trial_record
new_guard failed
start_guard failed 587 "$CMDLINE_A"
expect_logged failed "failed re-read: trial entered" "slot A is on trial" 3
metadata_reads error
signal_guard failed USR1
expect_logged failed "failed re-read: logged, the trial continues" \
	"SIGUSR1: cannot read the state record: Input/output error, the trial continues" 3
expect_reboot failed "failed re-read keeps the trial" 600 601.5 16
check "failed re-read at the deadline: logged" logged failed "deadline: cannot read the state record: Input/output error, the trial continues"
metadata_reads linear

section "metadata appearing late"
trial_record
detach_top
new_guard appears
start_guard appears 584 "$CMDLINE_A"
sleep 4.5
check "metadata appearing after 5 s: no mode file before it is found" mode_is appears none
sleep 0.5
attach_top
if wait_logged appears "slot A is on trial: reboot at 600 s of uptime unless it is marked good" 5; then
	ok "metadata appearing after 5 s: trial entered after $(seconds_since "$work/guard-appears/started" "$(cat "$work/guard-appears/found")") s"
else
	not_ok "metadata appearing after 5 s: trial entered" "kmsg: $(kmsg_of appears)"
fi
check "metadata appearing after 5 s: pinged while searching" bash -c '[ "$1" -ge 2 ]' sh "$(keepalives appears)"
check "metadata appearing after 5 s: not a plain feeder" bash -c '! grep -q "plain feeder" "$1"' sh "$work/guard-appears/kmsg"
expect_mode appears trial "metadata appearing after 5 s"
expect_reboot appears "metadata appearing after 5 s: trial deadline" 600 601.5 16

section "summary"
passed=$(cat "$results"/* | grep -c '^ok' || true)
failed=$(cat "$results"/* | grep -c '^FAIL' || true)
echo "$passed passed, $failed failed"
if [ "$failed" -gt 0 ]; then
	grep -h '^FAIL' "$results"/*
	exit 1
fi
