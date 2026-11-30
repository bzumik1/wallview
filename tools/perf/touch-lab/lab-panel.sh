#!/bin/sh
set -u
LAB=/tmp/lab
mkdir -p "$LAB"

tee_device() {
	for name in /sys/class/input/event*/device/name; do
		[ "$(cat "$name")" = "Hynitron tee" ] || continue
		dev=${name%/device/name}
		echo "/dev/input/${dev##*/}"
		return 0
	done
	return 1
}

stop_touch() {
	[ -s "$LAB/touch.pid" ] || return 0
	pid=$(cat "$LAB/touch.pid")
	case "$(cat "/proc/$pid/comm" 2>/dev/null)" in
	wallview-touch | wt-new) kill -TERM "$pid" ;;
	esac
	rm -f "$LAB/touch.pid"
	sleep 0.5
}

start_tee() {
	tee_device > /dev/null && return 0
	/etc/init.d/S35wallview-touch stop > /dev/null 2>&1
	sleep 0.5
	"$LAB/rawtee" "$LAB/raw.bin" > "$LAB/rawtee.log" 2>&1 < /dev/null &
	echo $! > "$LAB/rawtee.pid"
	for i in 1 2 3 4 5 6 7 8 9 10; do
		tee_device > /dev/null && return 0
		sleep 0.2
	done
	echo "no tee device" >&2
	return 1
}

preset() {
	start_tee || return 1
	stop_touch
	dev=$(tee_device)
	case "$1" in
	raw) return 0 ;;
	stock) set -- /usr/bin/wallview-touch ;;
	new) set -- "$LAB/wt-new" ;;
	new-p0) set -- env WALLVIEW_TOUCH_PREDICTION_MS=0 "$LAB/wt-new" ;;
	new-p0-lat8) set -- env WALLVIEW_TOUCH_PREDICTION_MS=0 WALLVIEW_TOUCH_LATENCY_MS=8 "$LAB/wt-new" ;;
	new-p0-lat0) set -- env WALLVIEW_TOUCH_PREDICTION_MS=0 WALLVIEW_TOUCH_LATENCY_MS=0 "$LAB/wt-new" ;;
	*) echo "unknown preset $1" >&2; return 2 ;;
	esac
	"$@" "$dev" >> "$LAB/touch.log" 2>&1 < /dev/null &
	echo $! > "$LAB/touch.pid"
}

finish() {
	stop_touch
	if [ -s "$LAB/rawtee.pid" ]; then
		pid=$(cat "$LAB/rawtee.pid")
		[ "$(cat "/proc/$pid/comm" 2>/dev/null)" = rawtee ] && kill -TERM "$pid"
		rm -f "$LAB/rawtee.pid"
	fi
	sleep 0.5
	/etc/init.d/S35wallview-touch start > /dev/null 2>&1
}

case "${1:-}" in
preset) preset "$2" && echo "preset $2" ;;
mark) echo "$(cut -d' ' -f1 /proc/uptime) $2" >> "$LAB/markers" ;;
finish) finish && echo finished ;;
*) echo "usage: lab-panel.sh preset <name> | mark <text> | finish" >&2; exit 2 ;;
esac
