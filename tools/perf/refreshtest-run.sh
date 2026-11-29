#!/bin/sh
set -u
DIR=/tmp/refreshtest
CLOCK=$1
DURATION=$2
LOG=$DIR/run-$CLOCK.log
KIOSK=/etc/init.d/S99wallview-kiosk
rm -f "$DIR/done" "$DIR/failed"
exec >>"$LOG" 2>&1
echo "=== start $(date '+%Y-%m-%dT%H:%M:%S%z') clock=$CLOCK seconds=$DURATION"

fail() {
	echo "abort: $*"
	touch "$DIR/failed" "$DIR/done"
	exit 1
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
		ls -l "$p/fd" 2>/dev/null | grep -q "/dev/dri/$1\$" && echo "$(basename "$p") $(cat "$p/comm")"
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
	wallview-browse | cog) ;;
	*) touch "$DIR/foreign" ;;
	esac
done
[ -e "$DIR/foreign" ] && { rm -f "$DIR/foreign"; fail "the display is held by something other than the WallView kiosk"; }

dmesg | wc -l > "$DIR/dmesg-lines"

LOOPS=""
for p in /proc/[0-9]*; do
	cmd=$(tr '\0' ' ' < "$p/cmdline" 2>/dev/null)
	case "$cmd" in
	*S99wallview-kiosk\ start*) LOOPS="$LOOPS $(basename "$p")" ;;
	esac
done
echo "kiosk loop pids:${LOOPS:- none}"
for pid in $LOOPS; do
	kill -TERM "$pid" 2>/dev/null
done
"$KIOSK" stop
i=0
while pidof wallview-browser cog >/dev/null && [ $i -lt 20 ]; do
	sleep 0.5
	i=$((i + 1))
done
USERS=$(card_users "$CARD")
if [ -n "$USERS" ]; then
	echo "display still held: $USERS"
	"$KIOSK" start
	fail "the display was not released"
fi
echo "kiosk stopped"

(
	sleep $((DURATION + 25))
	if [ ! -e "$DIR/done" ]; then
		echo "guard: tool still running after $((DURATION + 25)) s"
		TOOL=$(cat "$DIR/tool.pid" 2>/dev/null)
		[ -n "$TOOL" ] && kill -TERM "$TOOL" 2>/dev/null
		sleep 5
		[ -n "$TOOL" ] && kill -KILL "$TOOL" 2>/dev/null
		sleep 2
		"$KIOSK" start
		echo "guard: kiosk started"
		touch "$DIR/failed" "$DIR/done"
	fi
) </dev/null &
GUARD=$!
echo "guard pid $GUARD"

"$DIR/refreshtest" "$CLOCK" "$DURATION" &
TOOL=$!
echo "$TOOL" > "$DIR/tool.pid"
wait "$TOOL"
STATUS=$?
echo "tool exit $STATUS"
[ "$STATUS" = 0 ] || touch "$DIR/failed"

sleep 2
"$KIOSK" start
echo "kiosk started"
kill "$GUARD" 2>/dev/null

echo "new kernel messages:"
dmesg | tail -n +"$(($(cat "$DIR/dmesg-lines") + 1))"
echo "=== end $(date '+%Y-%m-%dT%H:%M:%S%z')"
touch "$DIR/done"
