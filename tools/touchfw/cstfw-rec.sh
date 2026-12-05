#!/bin/sh
R=${ROOT:-}
if [ -n "$R" ]; then
	case "$R" in /*) ;; *) echo "ROOT must be an absolute path" >&2; exit 2 ;; esac
	[ -e "$R/.cstfw-rec-test-root" ] || { echo "ROOT is not a marked test root" >&2; exit 2; }
fi
MODE=${1:-}
ID=${2:-}
case "$ID" in '' | *[!A-Za-z0-9._-]*) echo "usage: $0 run <id> <owner> <sha256> <notouch|touch> | deadman <id> <token> | recover <id>" >&2; exit 2 ;; esac
D=$R/tmp/touchrec/$ID
BIN=$D/cstfw-rec
LOG=$D/guard.log
LOCK=$R/tmp/wallview-panel.lock
DRV=$R/sys/bus/i2c/drivers/Hynitron-TS
MARK=$R/data/wallview/cstfw-failed
RUNDIR=$R/tmp/cstfw.run
ALLOW='^(at [0-9]+ |ifnot-frame4 )?(reset|restore|record (0|0t) [1-9][0-9]* 0 none|record 4 [1-9][0-9]* 1 (early|late)|record (1|5|15|415) [1-9][0-9]* [1-9][0-9]* (early|late))$'
ROWS='d1f4 0d 00 08 00|d1f8 e0 01 e0 01|d1fc dc 5f ca ca|d200 02 03 00 00|d204 01 4b a8 00|d208 01 00 00 03|d20c 28 8f 09 42'
FLASHMSG='attempt |page .* written|programmed and verified|chip before:|recover:|^image .*: version'
MARGIN=40
SHORT=15
SETTLE=1
POLL=1
END_LIMIT=90
DEADMAN_GRACE=120
DEADMAN_POLL=5
BIND_PAUSE=5
WAIT_DEV=10
HOLD_POLL=10
CAP=1800
PAD=120
REBOOT_FLOOR=900
if [ -n "$R" ]; then
	MARGIN=${TEST_MARGIN:-$MARGIN}
	SHORT=${TEST_SHORT:-$SHORT}
	END_LIMIT=${TEST_END_LIMIT:-$END_LIMIT}
	DEADMAN_GRACE=${TEST_DEADMAN_GRACE:-$DEADMAN_GRACE}
	DEADMAN_POLL=${TEST_DEADMAN_POLL:-$DEADMAN_POLL}
	BIND_PAUSE=${TEST_BIND_PAUSE:-$BIND_PAUSE}
	WAIT_DEV=${TEST_WAIT_DEV:-$WAIT_DEV}
	HOLD_POLL=${TEST_HOLD_POLL:-$HOLD_POLL}
	PAD=${TEST_PAD:-$PAD}
	POLL=${TEST_POLL:-$POLL}
fi

trap '' HUP INT TERM PIPE

up() {
	read -r u _ <"$R/proc/uptime"
	echo "${u%%.*}"
}

log() {
	echo "$(up) $*" >>"$LOG"
}

status() {
	echo "$(up) $*" >"$D/status"
}

result() {
	echo "$*" >"$D/guard.result"
	log "result: $*"
}

ours() {
	kill -0 "$1" 2>/dev/null || return 1
	if [ -r "/proc/$1/cmdline" ]; then
		tr '\000' ' ' <"/proc/$1/cmdline" | grep -q "$D/"
		return
	fi
	ps -o command= -p "$1" 2>/dev/null | grep -q "$D/"
}

release_lock() {
	if [ "$(cat "$LOCK/owner" 2>/dev/null)" = "$(cat "$D/owner" 2>/dev/null)" ] ||
		{ [ ! -e "$D/owner" ] && [ -n "${TOKEN:-}" ] && [ "$(cat "$LOCK/run" 2>/dev/null)" = "$TOKEN" ]; }; then
		rm -rf "$LOCK"
		log "lock released"
	fi
}

finish() {
	result "$1"
	echo "$ID" >"$D/done"
	release_lock
}

bound() {
	[ -e "$DRV/1-005a" ]
}

untrapped() {
	(
		trap - HUP INT TERM PIPE
		exec "$@"
	)
}

limited() {
	lm_limit=$1
	shift
	"$@" &
	lm_pid=$!
	lm_t0=$(up)
	while kill -0 "$lm_pid" 2>/dev/null; do
		if [ $(($(up) - lm_t0)) -ge "$lm_limit" ]; then
			kill -KILL "$lm_pid" 2>/dev/null
			log "killed after $lm_limit s: $*"
		fi
		sleep "$POLL"
	done
	wait "$lm_pid"
}

hold_until() {
	h=$(cat "$R/run/wallview/no-reboot" 2>/dev/null)
	case "$h" in '' | *[!0-9]*) echo 0 ;; *) echo "$h" ;; esac
}

reboot_rung() {
	hard=$1
	if [ -e "$R/data/wallview/health-off" ] || [ -e "$R/run/wallview/health-off-persistent" ]; then
		finish "fail driver not bound, no reboot: health-off is set"
		return
	fi
	while [ "$(up)" -lt "$(hold_until)" ]; do
		if [ "$(up)" -ge "$hard" ]; then
			finish "fail driver not bound, no reboot: slot-write hold outlasts the guard"
			return
		fi
		log "slot-write hold until uptime $(hold_until), waiting"
		sleep "$HOLD_POLL"
	done
	mkdir -p "$R/data/wallview"
	cp "$LOG" "$R/data/wallview/touchrec-last.log" 2>/dev/null
	echo "$ID" >"$D/done"
	result "reboot: driver not bound"
	if grep -q 'reboot \[--force\]' "$R/usr/sbin/wallview-boot" 2>/dev/null; then
		"$R/usr/sbin/wallview-boot" reboot "touch recording guard: driver not bound"
		rc=$?
		if [ "$rc" = 75 ] && [ "$(up)" -lt "$REBOOT_FLOOR" ] && [ "$(up)" -ge "$(hold_until)" ] &&
			[ ! -e "$R/data/wallview/health-off" ] && [ ! -e "$R/run/wallview/health-off-persistent" ]; then
			log "uptime floor is the only refusal, forcing"
			"$R/usr/sbin/wallview-boot" reboot --force "touch recording guard: driver not bound"
			rc=$?
		fi
		[ "$rc" = 0 ] || finish "fail driver not bound, no reboot: wallview-boot returned $rc"
	else
		log "wallview-boot has no reboot subcommand"
		"$R/sbin/reboot" -f
	fi
}

restore_tool() {
	[ -x "$BIN" ] || return 1
	bound && return 0
	limited "$SHORT" "$BIN" restore >>"$D/out/end-restore.txt" 2>&1
	er_rc=$?
	sleep "$SETTLE"
	return "$er_rc"
}

end_sequence() {
	hard=$1
	t_end=$(($(up) + END_LIMIT))
	status "end sequence"
	log "end sequence"
	if [ -s "$D/tool.pid" ] && ours "$(cat "$D/tool.pid")"; then
		kill -KILL "$(cat "$D/tool.pid")" 2>/dev/null
		sleep "$SETTLE"
	fi
	rm -f "$D/tool.pid"
	mkdir -p "$D/out"
	if ! bound; then
		i=0
		while [ "$i" -lt 3 ] && [ "$(up)" -lt "$t_end" ]; do
			restore_tool && break
			i=$((i + 1))
		done
		for try in 1 2; do
			bound && break
			[ "$(up)" -lt "$t_end" ] || break
			[ "$try" = 2 ] && sleep "$BIND_PAUSE"
			limited "$SHORT" sh -c "echo 1-005a > '$DRV/bind'" 2>>"$LOG"
			sleep "$SETTLE"
		done
	fi
	if ! bound; then
		log "driver not bound after two binds"
		reboot_rung "$hard"
		return
	fi
	n=0
	while ! grep -q Hynitron "$R/proc/bus/input/devices" 2>/dev/null && [ "$n" -lt "$WAIT_DEV" ]; do
		sleep 1
		n=$((n + 1))
	done
	dev=yes
	grep -q Hynitron "$R/proc/bus/input/devices" 2>/dev/null || dev=no
	n=0
	while ! pidof wallview-touch >/dev/null 2>&1 && [ "$n" -lt "$WAIT_DEV" ]; do
		sleep 1
		n=$((n + 1))
	done
	wt=yes
	if ! pidof wallview-touch >/dev/null 2>&1; then
		wt=no
		if [ "$(cat "$R/data/wallview/touch-resampling" 2>/dev/null)" != off ] &&
			! { [ -s "$R/run/wallview-touch-loop.pid" ] && kill -0 "$(cat "$R/run/wallview-touch-loop.pid")" 2>/dev/null; }; then
			untrapped "$R/etc/init.d/S35wallview-touch" start >>"$LOG" 2>&1
			wt=started
		fi
	fi
	if [ "$dev" = yes ]; then
		finish "${ENDNOTE:-ok}; driver bound, input device yes, wallview-touch $wt"
	else
		finish "fail driver bound but no input device; wallview-touch $wt"
	fi
}

flashmsg() {
	grep -Eq "$FLASHMSG" "$1"
}

rows_ok() {
	[ "$(grep -Ec "^($ROWS)$" "$1")" = 7 ] && ! grep -q ' ERR' "$1"
}

run_tool() {
	rt_limit=$1
	rt_out=$D/out/$2
	shift 2
	"$BIN" "$@" >"$rt_out" 2>&1 &
	rt_pid=$!
	echo "$rt_pid" >"$D/tool.pid"
	rt_t0=$(up)
	while kill -0 "$rt_pid" 2>/dev/null; do
		if [ $(($(up) - rt_t0)) -ge "$rt_limit" ] || [ "$(up)" -ge "$DEADLINE" ]; then
			kill -KILL "$rt_pid" 2>/dev/null
			log "tool killed: $*"
		fi
		sleep "$POLL"
	done
	wait "$rt_pid"
	rt_rc=$?
	rm -f "$D/tool.pid"
	sleep "$SETTLE"
	return "$rt_rc"
}

item_limit() {
	case "$1" in
	record) echo $(($2 + MARGIN)) ;;
	*) echo "$SHORT" ;;
	esac
}

run_batch() {
	n=0
	frame4=0
	odd=0
	stop=""
	total=$(grep -c . "$D/batch")
	while read -r line; do
		[ -n "$line" ] || continue
		n=$((n + 1))
		[ -e "$D/abort" ] && { stop="abort requested"; break; }
		[ "$(up)" -lt "$DEADLINE" ] || { stop="deadline"; break; }
		set -- $line
		if [ "$1" = at ]; then
			target=$(sed -n "${n}p" "$D/at.targets")
			while [ "$(up)" -lt "$target" ] && [ "$(up)" -lt "$DEADLINE" ]; do
				sleep "$POLL"
			done
			shift 2
		fi
		if [ "$1" = ifnot-frame4 ]; then
			shift
			if [ "$frame4" = 1 ]; then
				log "item $n skipped (frame 4 seen)"
				continue
			fi
		fi
		tries=1
		[ "$KIND" = notouch ] && [ "$1" = record ] && tries=2
		t=1
		while [ "$t" -le "$tries" ]; do
			out=$D/out/$n-$t.txt
			status "item $n/$total try $t: $*"
			run_tool "$(item_limit "$1" "${3:-0}")" "$n-$t.txt" "$@"
			rc=$?
			log "item $n try $t rc $rc: $*"
			if flashmsg "$out"; then
				stop="flash-path message in $out"
				break 2
			fi
			if [ "$1" = reset ] && ! rows_ok "$out"; then
				run_tool "$SHORT" "$n-reread.txt" reset
				rows_ok "$D/out/$n-reread.txt" || { stop="info rows differ from image S"; break 2; }
			fi
			[ "$1" = restore ] && [ "$rc" != 0 ] && { stop="restore failed"; break 2; }
			if [ "$1" = record ]; then
				grep -q 'frame4=yes' "$out" && frame4=1
				good=1
				r=0
				while [ "$r" -lt 3 ]; do
					run_tool "$SHORT" "$n-$t-restore$r.txt" restore && break
					r=$((r + 1))
				done
				[ "$r" -lt 3 ] || { stop="restore failed three times"; break 2; }
				case "$rc" in
				0) ;;
				5) stop="framing (rc 5)"; break 2 ;;
				8) stop="unexpected chip reset (rc 8)"; break 2 ;;
				*)
					odd=$((odd + 1))
					[ "$odd" -lt 2 ] || { stop="second run with rc $rc"; break 2; }
					good=0
					;;
				esac
				if [ "$KIND" = notouch ] && [ "$good" = 1 ] && grep -q 'touch=[1-9]' "$out"; then
					log "item $n try $t invalid: touch detected"
					remaining=$((DEADLINE - $(up)))
					if [ "$t" -lt "$tries" ] && [ "$remaining" -gt "$(item_limit record "$3")" ]; then
						t=$((t + 1))
						continue
					fi
				fi
			fi
			break
		done
	done <"$D/batch"
	[ -n "$stop" ] && ENDNOTE="stopped: $stop" && log "batch stopped: $stop"
}

prepare() {
	now_up=$(up)
	now_epoch=$(date +%s)
	sum=0
	longest=0
	last_at=0
	n=0
	: >"$D/at.targets.tmp"
	while read -r line; do
		[ -n "$line" ] || continue
		n=$((n + 1))
		echo "$line" | grep -Eqx "$ALLOW" || { echo "line $n not allowed: $line"; return 1; }
		set -- $line
		target=0
		if [ "$1" = at ]; then
			target=$((now_up + $2 - now_epoch))
			[ "$target" -ge "$now_up" ] || { echo "line $n: at time lies in the past"; return 1; }
			[ "$target" -ge "$last_at" ] || { echo "line $n: at times not increasing"; return 1; }
			last_at=$target
			shift 2
		fi
		[ "$1" = ifnot-frame4 ] && shift
		lim=$(item_limit "$1" "${3:-0}")
		sum=$((sum + lim))
		[ "$1" = record ] && [ "$lim" -gt "$longest" ] && longest=$lim
		[ "$target" -gt 0 ] && [ $((target + lim - now_up)) -gt "$sum" ] && sum=$((target + lim - now_up))
		echo "$target" >>"$D/at.targets.tmp"
	done <"$D/batch"
	[ "$n" -gt 0 ] || { echo "empty batch"; return 1; }
	DEADLINE=$((now_up + sum + longest + PAD))
	[ "$DEADLINE" -le $((now_up + CAP)) ] || { echo "batch needs more than $CAP s"; return 1; }
	return 0
}

guard_run() {
	OWNER="$3 · $ID"
	SHA=$4
	KIND=$5
	case "$KIND" in notouch | touch) ;; *) echo "kind must be notouch or touch" >&2; exit 2 ;; esac
	[ -d "$D" ] || { echo "no run directory $D" >&2; exit 2; }
	files=$(ls -A "$D" | sort | tr '\n' ' ')
	if [ "$files" != "batch cstfw-rec cstfw-rec.sh " ]; then
		echo "refused: run directory not fresh ($files)" | tee "$D.refused" >&2
		exit 2
	fi
	mkdir -p "$D/out"
	printf '%s\n' "$OWNER" >"$D/owner"
	log "guard $$ start, owner $OWNER, kind $KIND, root ${R:-/}"
	why=""
	[ "$(sha256sum "$BIN" | cut -c1-64)" = "$SHA" ] || why="cstfw-rec sha256 differs"
	[ -z "$why" ] && [ -e "$MARK" ] && why="failed-flash marker present"
	[ -z "$why" ] && [ -e "$RUNDIR" ] && why="flash run directory present"
	[ -z "$why" ] && ! bound && why="driver not bound"
	if [ -z "$why" ]; then
		free=$(df -k "$R/tmp" | awk 'NR == 2 { print $4 }')
		[ "${free:-0}" -ge 51200 ] || why="less than 50 MB free in /tmp"
	fi
	if [ -z "$why" ] && ! prepare >"$D/prepare.txt"; then
		why="batch: $(cat "$D/prepare.txt")"
	fi
	if [ -n "$why" ]; then
		result "refused $why"
		echo "$ID" >"$D/done"
		exit 2
	fi
	mv "$D/at.targets.tmp" "$D/at.targets"
	if ! mkdir "$LOCK" 2>/dev/null; then
		result "refused lock held by $(cat "$LOCK/owner" 2>/dev/null)"
		echo "$ID" >"$D/done"
		exit 75
	fi
	printf '%s\n' "$OWNER" >"$LOCK/owner"
	date '+%Y-%m-%dT%H:%M:%S%z' >"$LOCK/since"
	TOKEN="$$.$(up).$(date +%s)"
	printf '%s\n' "$TOKEN" >"$LOCK/run"
	log "lock taken, run token $TOKEN"
	why=""
	[ -e "$MARK" ] && why="failed-flash marker appeared"
	[ -z "$why" ] && [ -e "$RUNDIR" ] && why="flash run directory appeared"
	[ -z "$why" ] && ! bound && why="driver no longer bound"
	if [ -n "$why" ]; then
		finish "refused after lock: $why"
		exit 2
	fi
	echo "$DEADLINE" >"$D/deadline"
	echo "$$" >"$D/guard.pid"
	log "deadline uptime $DEADLINE"
	(
		trap - HUP INT TERM PIPE
		exec setsid sh "$D/cstfw-rec.sh" deadman "$ID" "$TOKEN"
	) </dev/null >/dev/null 2>&1 &
	echo "$!" >"$D/deadman.pid"
	sleep "$SETTLE"
	if ! ours "$(cat "$D/deadman.pid")"; then
		log "dead-man not running"
		finish "refused: dead-man did not start"
		exit 2
	fi
	log "backlight $(cat "$R/sys/class/backlight/backlight/brightness" 2>/dev/null)/$(cat "$R/sys/class/backlight/backlight/max_brightness" 2>/dev/null), panel UTC $(date -u '+%Y-%m-%dT%H:%M:%SZ')"
	echo 1-005a >"$DRV/unbind" 2>>"$LOG"
	log "driver unbound"
	run_batch
	end_sequence $((DEADLINE + END_LIMIT))
}

run_open() {
	[ "$(cat "$D/done" 2>/dev/null)" != "$ID" ] && [ "$(cat "$LOCK/run" 2>/dev/null)" = "$TOKEN" ]
}

deadman() {
	TOKEN=$1
	case "$TOKEN" in '' | *[!0-9.]*) exit 2 ;; esac
	DEADLINE=$(cat "$D/deadline" 2>/dev/null)
	case "$DEADLINE" in '' | *[!0-9]*) exit 2 ;; esac
	while [ "$(up)" -lt $((DEADLINE + DEADMAN_GRACE)) ]; do
		run_open || exit 0
		sleep "$DEADMAN_POLL"
	done
	run_open || exit 0
	log "dead-man acting"
	recover_now $((DEADLINE + DEADMAN_GRACE + END_LIMIT))
}

recover_now() {
	for f in guard.pid tool.pid; do
		if [ -s "$D/$f" ] && ours "$(cat "$D/$f")"; then
			kill -KILL "$(cat "$D/$f")" 2>/dev/null
			log "killed $f $(cat "$D/$f")"
		fi
	done
	sleep "$SETTLE"
	ENDNOTE="recovered"
	end_sequence "$1"
}

case "$MODE" in
run)
	[ $# -eq 5 ] || { echo "usage: $0 run <id> <owner> <sha256> <notouch|touch>" >&2; exit 2; }
	guard_run "$@"
	;;
deadman)
	deadman "${3:-}"
	;;
recover)
	[ -s "$D/owner" ] || { echo "no run directory with an owner: $D" >&2; exit 2; }
	if mkdir "$LOCK" 2>/dev/null; then
		cat "$D/owner" >"$LOCK/owner"
		date '+%Y-%m-%dT%H:%M:%S%z' >"$LOCK/since"
	elif [ "$(cat "$LOCK/owner" 2>/dev/null)" != "$(cat "$D/owner")" ]; then
		echo "refused: lock held by $(cat "$LOCK/owner" 2>/dev/null)" >&2
		log "recover refused: lock held by another owner"
		exit 75
	fi
	rm -f "$LOCK/run"
	log "recover by hand"
	recover_now $(($(up) + END_LIMIT))
	;;
*)
	echo "usage: $0 run <id> <owner> <sha256> <notouch|touch> | deadman <id> <token> | recover <id>" >&2
	exit 2
	;;
esac
