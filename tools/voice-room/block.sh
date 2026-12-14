#!/bin/bash
set -u

usage() {
	cat >&2 <<USAGE
usage: WALLVIEW_PANEL=root@PANEL $0 [--rec DIR] [--signals DIR] [--loop FILE] [--loop-lead SECONDS] [--pro] NAME SECONDS DELAY FILE...
Records the panel's microphones (and with --pro the codec loopback) for SECONDS while this Mac plays the
signals in DIR/FILE one after the other, starting DELAY seconds after the recording starts.
  --loop FILE         plays FILE over and over from the start until the last FILE has finished
  --loop-lead SECONDS waits this long after starting the loop before the first FILE
USAGE
	exit 2
}

rec_dir=rec
signals_dir=signals
loop=""
loop_lead=0
pro=""
while [ $# -gt 0 ]; do
	case "$1" in
	--rec) [ $# -ge 2 ] || usage; rec_dir=$2; shift 2 ;;
	--signals) [ $# -ge 2 ] || usage; signals_dir=$2; shift 2 ;;
	--loop) [ $# -ge 2 ] || usage; loop=$2; shift 2 ;;
	--loop-lead) [ $# -ge 2 ] || usage; loop_lead=$2; shift 2 ;;
	--pro) pro=1; shift ;;
	--) shift; break ;;
	-*) usage ;;
	*) break ;;
	esac
done
[ $# -ge 4 ] || usage
[ -n "${WALLVIEW_PANEL:-}" ] || { echo "WALLVIEW_PANEL is not set" >&2; exit 2; }
name=$1
seconds=$2
delay=$3
shift 3

for file in ${loop:+"$loop"} "$@"; do
	[ -f "$signals_dir/$file" ] || { echo "no such signal: $signals_dir/$file" >&2; exit 2; }
done

panel() {
	exec ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o IPQoS=none "$WALLVIEW_PANEL" "$@"
}

now() {
	python3 -c 'import time; print(time.time())'
}

rec=""
rec_pro=""
play_pid=""
loop_pid=""
sleep_pid=""

pause() {
	sleep "$1" &
	sleep_pid=$!
	wait "$sleep_pid"
	sleep_pid=""
}

cleanup() {
	trap - INT TERM EXIT
	for pid in "$play_pid" "$loop_pid" "$sleep_pid" "$rec" "$rec_pro"; do
		[ -n "$pid" ] && kill "$pid" 2>/dev/null
	done
	wait 2>/dev/null
}
trap 'exit 130' INT
trap 'exit 143' TERM
trap cleanup EXIT

mkdir -p "$rec_dir"
now > "$rec_dir/$name.t0"
: > "$rec_dir/$name.play"

panel "arecord -q -D hw:CARD=PDM,DEV=0 -t raw -f S32_LE -r 16000 -c 4 -F 32000 -B 256000 -d $seconds" > "$rec_dir/$name.pdm.raw" 2> "$rec_dir/$name.pdm.err" &
rec=$!
echo "$rec" > "$rec_dir/$name.rec.pid"
if [ -n "$pro" ]; then
	panel "arecord -q -D hw:CARD=Pro,DEV=0 -t raw -f S16_LE -r 48000 -c 2 -d $seconds" > "$rec_dir/$name.pro.raw" 2> "$rec_dir/$name.pro.err" &
	rec_pro=$!
	echo "$rec_pro" > "$rec_dir/$name.rec-pro.pid"
fi

pause "$delay"

if [ -n "$loop" ]; then
	(
		trap 'kill $! 2>/dev/null; exit' TERM
		while :; do
			afplay "$signals_dir/$loop" &
			wait $!
		done
	) &
	loop_pid=$!
	echo "$loop_pid" > "$rec_dir/$name.loop.pid"
	pause "$loop_lead"
fi

for file in "$@"; do
	now >> "$rec_dir/$name.play"
	echo "$file" >> "$rec_dir/$name.play"
	afplay "$signals_dir/$file" &
	play_pid=$!
	echo "$play_pid" > "$rec_dir/$name.afplay.pid"
	wait "$play_pid"
	play_pid=""
done

if [ -n "$loop_pid" ]; then
	kill "$loop_pid" 2>/dev/null
	wait "$loop_pid" 2>/dev/null
	loop_pid=""
fi

wait "$rec"
rec=""
if [ -n "$rec_pro" ]; then
	wait "$rec_pro"
	rec_pro=""
fi
ls -l "$rec_dir/$name".*.raw | awk '{print $5, $9}'
cat "$rec_dir/$name".*.err 2>/dev/null | head -3
