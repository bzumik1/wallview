#!/bin/sh
set -u
DIR=/tmp/refreshtest
CLOCK=$1
DURATION=$2
shift 2
TIMING="$*"
LOG=$DIR/run.log
KIOSK=/etc/init.d/S99wallview-kiosk
GUARD_SECONDS=$((DURATION + 45))
rm -rf "$DIR/done" "$DIR/failed" "$DIR/kiosk-started" "$DIR/foreign" "$DIR/tool.pid"
echo $$ > "$DIR/run.pid"
exec >"$LOG" 2>&1
echo "=== start $(date '+%Y-%m-%dT%H:%M:%S%z') clock=$CLOCK seconds=$DURATION timing=${TIMING:-panel}"
RUN=$$
MARK="refreshtest $CLOCK $$ $(date +%s)"

finish() {
	touch "$DIR/done"
	rm -f "$DIR/run.pid"
}

fail() {
	echo "abort: $*"
	touch "$DIR/failed"
	finish
	exit 1
}

start_kiosk() {
	if mkdir "$DIR/kiosk-started" 2>/dev/null; then
		"$KIOSK" start
		echo "kiosk started"
	fi
}

kms_card() {
	for c in /sys/class/drm/card*-*; do
		[ -e "$c" ] || continue
		basename "$c" | sed 's/-.*//'
		return
	done
}

card_users() {
	for p in /proc/[0-9]*; do
		ls -l "$p/fd" 2>/dev/null | grep -q "/dev/dri/$1\$" && echo "$(basename "$p") $(cat "$p/comm" 2>/dev/null)"
	done
}

[ -r /sys/kernel/debug/clk/dclk_vopb/clk_rate ] || fail "debugfs clocks not readable"
[ "$(cat /proc/sys/kernel/sysrq)" != 0 ] || fail "sysrq disabled"
[ "$(cat /proc/sys/kernel/panic_on_oops)" = 1 ] || fail "panic_on_oops is not 1"
[ "$(cat /proc/sys/kernel/panic)" -gt 0 ] || fail "kernel.panic does not reboot"
pidof watchdog >/dev/null || fail "watchdog daemon not running"
CARD=$(kms_card)
[ -n "$CARD" ] || fail "no KMS card"
echo "kms card $CARD"
[ "$(cat /sys/kernel/debug/clk/pll_cpll/clk_rate)" = 96000000 ] || fail "CPLL is not 96 MHz: $(cat /sys/kernel/debug/clk/pll_cpll/clk_rate)"

USERS=$(card_users "$CARD")
echo "display users before: ${USERS:-none}"
echo "$USERS" | while read -r pid comm; do
	[ -z "$pid" ] && continue
	case "$comm" in
	wallview-browse | WPEWebProcess | cog) ;;
	*) touch "$DIR/foreign" ;;
	esac
done
[ -e "$DIR/foreign" ] && fail "the display is held by something other than the WallView kiosk"

LOOPS=""
for p in /proc/[0-9]*; do
	cmd=$(cat "$p/cmdline" 2>/dev/null | tr '\0' ' ')
	case "$cmd" in
	*S99wallview-kiosk\ start* | *S99wallview-kiosk\ restart*) LOOPS="$LOOPS $(basename "$p")" ;;
	esac
done
echo "kiosk loop pids:${LOOPS:- none}"
[ -z "$LOOPS" ] && [ -n "$USERS" ] && fail "a browser holds the display but no kiosk loop was found"

echo "$MARK" > /dev/kmsg

(
	sleep "$GUARD_SECONDS"
	if [ ! -e "$DIR/done" ] && [ "$(cat "$DIR/run.pid" 2>/dev/null)" = "$RUN" ]; then
		echo "guard: run not finished after $GUARD_SECONDS s"
		TOOL=$(cat "$DIR/tool.pid" 2>/dev/null)
		[ -n "$TOOL" ] && kill -TERM "$TOOL" 2>/dev/null
		sleep 5
		[ -n "$TOOL" ] && kill -KILL "$TOOL" 2>/dev/null
		sleep 2
		start_kiosk
		touch "$DIR/failed"
		finish
	fi
) </dev/null &
GUARD=$!
echo "guard pid $GUARD, fires after $GUARD_SECONDS s"

for pid in $LOOPS; do
	kill -TERM "$pid" 2>/dev/null
done
"$KIOSK" stop
i=0
while pidof wallview-browser cog >/dev/null && [ $i -lt 20 ]; do
	sleep 0.5
	i=$((i + 1))
done
sleep 3
USERS=$(card_users "$CARD")
if [ -n "$USERS" ]; then
	echo "display still held: $USERS"
	start_kiosk
	kill "$GUARD" 2>/dev/null
	fail "the display was not released"
fi
echo "kiosk stopped"

"$DIR/refreshtest" "$CLOCK" "$DURATION" $TIMING &
TOOL=$!
echo "$TOOL" > "$DIR/tool.pid"
wait "$TOOL"
STATUS=$?
echo "tool exit $STATUS"
[ "$STATUS" = 0 ] || touch "$DIR/failed"

sleep 2
start_kiosk
kill "$GUARD" 2>/dev/null

echo "new kernel messages:"
NEW=$(dmesg | sed -n "/$MARK/,\$p")
[ -n "$NEW" ] && echo "$NEW" || echo "warning: start marker not found in dmesg (ring buffer overrun?)"
sleep 5
echo "display users after: $(card_users "$CARD" | tr '\n' ' ')"
echo "=== end $(date '+%Y-%m-%dT%H:%M:%S%z')"
finish
