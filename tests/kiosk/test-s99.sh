#!/bin/sh

if [ -z "$WALLVIEW_KIOSK_TEST_NAMESPACE" ]; then
	exec unshare -p -f --mount-proc env WALLVIEW_KIOSK_TEST_NAMESPACE=1 sh "$0" "$@"
fi

HERE=$(cd "$(dirname "$0")" && pwd)
S99=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S99wallview-kiosk
SHELL_UNDER_TEST=${TEST_SHELL:-sh}
FAILED=0
CURRENT=

fail() {
	echo "FAIL [$CURRENT] $1"
	FAILED=$((FAILED + 1))
}

setup() {
	CURRENT=$1
	WORK=$(mktemp -d)
	export WALLVIEW_KIOSK_PIDFILE=$WORK/loop.pid
	export WALLVIEW_KIOSK_RUN=$WORK/run
	export WALLVIEW_KIOSK_RESTART_TRIES=2
	sed -e 's|^\. /usr/lib/wallview/log-pipe$|:|' -e '/^case "\$1" in$/i kiosk_loop() { sleep 60; }' "$S99" > "$WORK/S99wallview-kiosk"
}

teardown() {
	pid=$(cat "$WALLVIEW_KIOSK_PIDFILE" 2>/dev/null)
	[ -z "$pid" ] || kill "$pid" 2>/dev/null
	rm -rf "$WORK"
}

kiosk() {
	"$SHELL_UNDER_TEST" "$WORK/S99wallview-kiosk" "$@"
}

loop() {
	cat "$WALLVIEW_KIOSK_PIDFILE" 2>/dev/null
}

alive() {
	[ -n "$1" ] && [ -d "/proc/$1" ] && [ "$(cut -d' ' -f3 "/proc/$1/stat" 2>/dev/null)" != Z ]
}

gone() {
	polls=0
	while alive "$1"; do
		[ "$polls" -lt 20 ] || return 1
		sleep 0.1
		polls=$((polls + 1))
	done
}

hold_lock() {
	mkdir -p "$WALLVIEW_KIOSK_RUN"
	(
		exec 9> "$WALLVIEW_KIOSK_RUN/kiosk.lock"
		flock -n 9 || exit 1
		: > "$WORK/held"
		sleep "$1"
	) &
	HOLDER=$!
	polls=0
	while [ ! -e "$WORK/held" ] && [ "$polls" -lt 50 ]; do
		sleep 0.1
		polls=$((polls + 1))
	done
	[ -e "$WORK/held" ] || fail "the test could not take the lock"
}

holds_lock() {
	for fd in /proc/"$1"/fd/*; do
		[ "$(readlink "$fd")" = "$WALLVIEW_KIOSK_RUN/kiosk.lock" ] && return 0
	done
	return 1
}

lock_free() {
	flock -n "$WALLVIEW_KIOSK_RUN/kiosk.lock" true
}

seconds() {
	cut -d. -f1 /proc/uptime
}

setup "start runs the loop without the lock descriptor"
kiosk start || fail "start failed"
first=$(loop)
alive "$first" || fail "no loop after start"
holds_lock "$first" && fail "the loop holds the lock file open"
lock_free || fail "the lock is still taken after start"
[ -e "$WALLVIEW_KIOSK_RUN/boot-complete" ] || fail "boot-complete not written"
kiosk start || fail "a second start failed"
[ "$(loop)" = "$first" ] || fail "a second start replaced the loop"
teardown

setup "restart replaces the loop, and stop ends a loop that restart started"
kiosk start
first=$(loop)
kiosk restart || fail "restart failed"
second=$(loop)
alive "$first" && fail "restart did not wait for the old loop to end"
alive "$second" || fail "no loop after restart"
[ "$second" != "$first" ] || fail "restart kept the loop"
holds_lock "$second" && fail "the restarted loop holds the lock file open"
lock_free || fail "the lock is still taken after restart"
kiosk restart || fail "a restart of a restarted loop failed"
third=$(loop)
gone "$second" || fail "restart did not end a loop that restart started"
kiosk stop
gone "$third" || fail "stop did not end a loop that restart started"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "pidfile left after stop"
[ -e "$WALLVIEW_KIOSK_RUN/kiosk-stopped" ] || fail "stop left no flag"
teardown

setup "restart after stop starts nothing until start"
kiosk start
kiosk stop
kiosk restart 2> "$WORK/err" && fail "restart after stop succeeded"
grep -q "was stopped" "$WORK/err" || fail "restart did not say why: $(cat "$WORK/err")"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "restart after stop started a loop"
kiosk start || fail "start failed"
[ -e "$WALLVIEW_KIOSK_RUN/kiosk-stopped" ] && fail "start left the stop flag"
alive "$(loop)" || fail "start after stop started no loop"
kiosk restart || fail "restart after start failed"
teardown

setup "start exits 0 at once while the lock is busy"
hold_lock 10
began=$(seconds)
kiosk start || fail "start failed while the lock was busy"
[ $(($(seconds) - began)) -le 2 ] || fail "start waited for the lock"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "start ran while the lock was busy"
[ -e "$WALLVIEW_KIOSK_RUN/boot-complete" ] || fail "boot-complete not written while the lock was busy"
kill "$HOLDER"
teardown

setup "restart fails when the lock stays busy"
kiosk start
first=$(loop)
hold_lock 10
kiosk restart 2> "$WORK/err" && fail "restart succeeded with the lock busy"
grep -q "still running" "$WORK/err" || fail "restart did not say why: $(cat "$WORK/err")"
[ "$(loop)" = "$first" ] && alive "$first" || fail "restart touched the loop without the lock"
kill "$HOLDER"
teardown

setup "stop waits at most 2 s for the lock, then stops"
kiosk start
first=$(loop)
hold_lock 30
began=$(seconds)
kiosk stop
took=$(($(seconds) - began))
gone "$first" || fail "stop without the lock left the loop"
[ "$took" -le 4 ] || fail "stop took $took s"
kill "$HOLDER"
teardown

setup "a stop during a waiting restart wins"
kiosk start
first=$(loop)
hold_lock 2
export WALLVIEW_KIOSK_RESTART_TRIES=10
kiosk restart 2> "$WORK/err" &
restart=$!
sleep 0.5
kiosk stop
wait "$restart" && fail "the restart started the kiosk after stop"
gone "$first" || fail "the loop still runs"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && alive "$(loop)" && fail "a loop runs after stop"
teardown

setup "stop waits for the loop it killed"
sed -i 's/^kiosk_loop() { sleep 60; }$/kiosk_loop() { trap "sleep 0.5; exit 0" TERM; sleep 60 \& wait; }/' "$WORK/S99wallview-kiosk"
grep -q 'trap "sleep 0.5' "$WORK/S99wallview-kiosk" || fail "the test could not slow down the loop"
kiosk start
first=$(loop)
sleep 0.2
kiosk stop
alive "$first" && fail "stop returned before the loop it killed ended"
teardown

setup "a start while stop holds the lock leaves the stop flag"
sed -i '/^stop_kiosk() {$/a\	[ -z "$TEST_STOP_SLEEP" ] || sleep "$TEST_STOP_SLEEP"' "$WORK/S99wallview-kiosk"
grep -q 'TEST_STOP_SLEEP' "$WORK/S99wallview-kiosk" || fail "the test could not slow down the stop"
kiosk start
first=$(loop)
TEST_STOP_SLEEP=2 kiosk stop &
stopper=$!
polls=0
while lock_free && [ "$polls" -lt 50 ]; do
	sleep 0.1
	polls=$((polls + 1))
done
lock_free && fail "stop did not take the lock"
kiosk start || fail "start failed while stop held the lock"
[ -e "$WALLVIEW_KIOSK_RUN/kiosk-stopped" ] || fail "start removed the stop flag while stop held the lock"
wait "$stopper"
gone "$first" || fail "stop left the loop"
kiosk restart 2> "$WORK/err" && fail "a restart after that stop started the kiosk"
grep -q "was stopped" "$WORK/err" || fail "restart did not say why: $(cat "$WORK/err")"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "a loop was started after stop"
teardown

setup "a start that wins the lock just before stop takes it does not clear the stop flag"
sed -i 's#^\ttake_lock "\$STOP_LOCK_TRIES"$#\t[ -z "$TEST_START_BEFORE_LOCK" ] || TEST_START_BEFORE_LOCK= sh "$0" start\n&#' "$WORK/S99wallview-kiosk"
[ "$(grep -c 'TEST_START_BEFORE_LOCK' "$WORK/S99wallview-kiosk")" -eq 1 ] || fail "the test could not inject the start"
kiosk start
first=$(loop)
TEST_START_BEFORE_LOCK=1 kiosk stop
[ -e "$WALLVIEW_KIOSK_RUN/kiosk-stopped" ] || fail "a start between the flag and the lock left stop without the flag"
gone "$first" || fail "stop left the loop"
kiosk restart 2> "$WORK/err" && fail "a restart after that stop started the kiosk"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "a loop was started after stop"
teardown

setup "a stop just before restart forks the loop keeps the kiosk stopped"
sed -i '/^start_kiosk() {$/,/^}$/s#^\tstop_supervisor$#&; [ -z "$TEST_STOP_BEFORE_FORK" ] || touch "$STOPPED"#' "$WORK/S99wallview-kiosk"
grep -q 'TEST_STOP_BEFORE_FORK' "$WORK/S99wallview-kiosk" || fail "the test could not inject the stop"
kiosk start
first=$(loop)
TEST_STOP_BEFORE_FORK=1 kiosk restart 2> "$WORK/err" && fail "restart succeeded although stop came before the fork"
grep -q "kiosk start: the kiosk was stopped" "$WORK/err" || fail "restart did not say why: $(cat "$WORK/err")"
gone "$first" || fail "the old loop still runs"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "restart started a loop after the stop"
teardown

setup "a stop that removed the new pidfile while restart started the loop still ends the new loop"
sed -i 's#^\techo "\$LOOP" > "\$PIDFILE"$#&; [ -z "$TEST_DROP_PIDFILE" ] || { rm -f "$PIDFILE"; touch "$STOPPED"; }#' "$WORK/S99wallview-kiosk"
grep -q 'TEST_DROP_PIDFILE' "$WORK/S99wallview-kiosk" || fail "the test could not inject the stop"
kiosk start
first=$(loop)
TEST_DROP_PIDFILE=1 kiosk restart 2> "$WORK/err" && fail "restart succeeded although stop ran while it started"
grep -q "stopped while it started" "$WORK/err" || fail "restart did not say why: $(cat "$WORK/err")"
gone "$first" || fail "the old loop still runs"
for cmdline in /proc/[0-9]*/cmdline; do
	case $(tr '\0' ' ' < "$cmdline" 2>/dev/null) in
	*"$WORK/S99wallview-kiosk"*) fail "a kiosk script still runs: ${cmdline%/cmdline}" ;;
	esac
done
teardown

if [ "$FAILED" -eq 0 ]; then
	echo "all kiosk service tests passed"
else
	echo "$FAILED kiosk service test checks failed"
	exit 1
fi
