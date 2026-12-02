#!/bin/sh
GUARD=$1
T=$2
case "$T" in /tmp/?*) ;; *) echo "usage: $0 <guard> /tmp/<new test root>" >&2; exit 2 ;; esac
case "$T" in *..* | */) echo "test root must be a plain path under /tmp" >&2; exit 2 ;; esac
[ -f "$GUARD" ] || { echo "no guard at $GUARD" >&2; exit 2; }
[ ! -e "$T" ] || { echo "$T exists; choose a new test root" >&2; exit 2; }
[ -z "${ROOT+x}" ] || { echo "ROOT is set in this shell; unset it first" >&2; exit 2; }
export TEST_MARGIN=3 TEST_SHORT=4 TEST_END_LIMIT=20 TEST_DEADMAN_GRACE=3 TEST_DEADMAN_POLL=1 TEST_BIND_PAUSE=1 \
	TEST_WAIT_DEV=2 TEST_HOLD_POLL=1 TEST_PAD=4
OWNER="dry run"
FAILS=0
SIM=""

stamp() {
	cut -d' ' -f1 /proc/uptime
}

setup() {
	R=$T/$1
	D=$R/tmp/touchrec/run1
	mkdir -p "$R/proc/bus/input" "$R/sys/bus/i2c/drivers/Hynitron-TS" "$D" "$R/data/wallview" "$R/run/wallview" \
		"$R/usr/sbin" "$R/sbin" "$R/etc/init.d" "$R/sys/class/backlight/backlight"
	: >"$R/.cstfw-rec-test-root"
	echo 128 >"$R/sys/class/backlight/backlight/brightness"
	echo 255 >"$R/sys/class/backlight/backlight/max_brightness"
	: >"$R/sys/bus/i2c/drivers/Hynitron-TS/1-005a"
	echo 'N: Name="Hynitron cst3xx Touchscreen"' >"$R/proc/bus/input/devices"
	cat /proc/uptime >"$R/proc/uptime"
	cat >"$R/etc/init.d/S35wallview-touch" <<EOF
#!/bin/sh
echo "S35 \$*" >> "$R/calls.log"
EOF
	cat >"$R/usr/sbin/wallview-boot" <<EOF
#!/bin/sh
[ -n "\$1" ] || { echo "usage: wallview-boot linux|... reboot [--force] <reason>" >&2; exit 2; }
echo "wallview-boot \$*" >> "$R/reboot.log"
exit 0
EOF
	cat >"$R/sbin/reboot" <<EOF
#!/bin/sh
echo "reboot \$*" >> "$R/reboot.log"
EOF
	cat >"$D/cstfw-rec" <<EOF
#!/bin/sh
echo "\$(cut -d' ' -f1 /proc/uptime) start \$*" >> "$R/calls.log"
mode=\$(cat "$R/tool.mode" 2>/dev/null)
case "\$1" in
reset)
	printf 'after reset:\\nd1f4 0d 00 08 00\\nd1f8 e0 01 e0 01\\nd1fc dc 5f ca ca\\nd200 02 03 00 00\\nd204 01 4b a8 00\\nd208 01 00 00 03\\nd20c 28 8f 09 42\\n'
	;;
restore)
	[ -e "$R/sys/bus/i2c/drivers/Hynitron-TS/1-005a" ] && { echo "cstfw: driver still bound"; exit 2; }
	if [ -s "$R/hung.pid" ] && kill -0 "\$(cat "$R/hung.pid")" 2>/dev/null; then
		echo "restore while record alive" >> "$R/calls.log"
	fi
	echo "T 1 1 restore ok"
	;;
record)
	if [ "\$mode" = hang ]; then
		trap '' TERM
		echo \$\$ > "$R/hung.pid"
		while :; do sleep 1; done
	fi
	sleep 1
	echo "T 1 1 end cap 5 touch=0 shift1=0 frame4=no"
	;;
esac
echo "\$(cut -d' ' -f1 /proc/uptime) end \$1" >> "$R/calls.log"
exit 0
EOF
	chmod +x "$R/etc/init.d/S35wallview-touch" "$R/usr/sbin/wallview-boot" "$R/sbin/reboot" "$D/cstfw-rec"
	cp "$GUARD" "$D/cstfw-rec.sh"
	SHA=$(sha256sum "$D/cstfw-rec" | cut -c1-64)
	(
		while [ -d "$R" ] && [ ! -e "$R/stop.sim" ]; do
			cat /proc/uptime >"$R/proc/uptime.new"
			mv "$R/proc/uptime.new" "$R/proc/uptime"
			d=$R/sys/bus/i2c/drivers/Hynitron-TS
			if [ -s "$d/unbind" ]; then
				rm -f "$d/1-005a"
				: >"$R/proc/bus/input/devices"
				: >"$d/unbind"
			fi
			if [ -s "$d/bind" ]; then
				: >"$d/1-005a"
				echo 'N: Name="Hynitron cst3xx Touchscreen"' >"$R/proc/bus/input/devices"
				echo "bind" >>"$R/calls.log"
				: >"$d/bind"
			fi
			sleep 1
		done
	) &
	SIM=$!
}

start_guard() {
	[ -e "$R/.cstfw-rec-test-root" ] || { echo "no marked test root, guard not started" >&2; exit 1; }
	(ROOT=$R exec setsid sh "$D/cstfw-rec.sh" run run1 "$OWNER" "$SHA" notouch >"$R/guard.out" 2>&1) &
	GPID=$!
}

wait_done() {
	i=0
	while [ ! -e "$D/done" ] && [ "$i" -lt "$1" ]; do
		sleep 1
		i=$((i + 1))
	done
	sleep 2
}

teardown() {
	: >"$R/stop.sim"
	kill "$SIM" 2>/dev/null
	wait "$SIM" 2>/dev/null
}

check() {
	if eval "$2"; then
		echo "ok   $CASE: $1"
	else
		echo "FAIL $CASE: $1"
		FAILS=$((FAILS + 1))
	fi
}

res() {
	cat "$D/guard.result" 2>/dev/null
}

calls() {
	grep -c " start $1" "$R/calls.log" 2>/dev/null
}

CASE=normal
setup normal
printf '%s\n' "reset" "record 1 2 10 late" "reset" >"$D/batch"
start_guard
wait_done 90
check "result ok" 'res | grep -q "^ok; driver bound, input device yes"'
check "guard ran in the test root" 'grep -q "root $R\$" "$D/guard.log"'
check "lock in the test root released" '[ ! -d "$R/tmp/wallview-panel.lock" ]'
check "tool calls" '[ "$(calls reset)" = 2 ] && [ "$(calls record)" = 1 ] && [ "$(calls restore)" = 2 ]'
check "1 s between tool runs" 'awk '\''$1 !~ /^[0-9]/ { next } $2 == "end" { e = $1 } $2 == "start" && e { if ($1 - e < 0.9) bad = 1 } END { exit bad }'\'' "$R/calls.log"'
check "no reboot" '[ ! -e "$R/reboot.log" ]'
teardown

CASE=hung
setup hung
echo hang >"$R/tool.mode"
printf '%s\n' "record 1 1 10 late" >"$D/batch"
start_guard
wait_done 90
check "tool killed at its limit" 'grep -q "tool killed" "$D/guard.log"'
check "no restore while the tool was alive" '[ "$(calls restore)" -ge 1 ] && ! grep -q "restore while record alive" "$R/calls.log"'
check "driver bound at the end" 'res | grep -q "driver bound"'
teardown

CASE=deadman
setup deadman
echo hang >"$R/tool.mode"
printf '%s\n' "record 1 2 10 late" >"$D/batch"
start_guard
i=0
while [ ! -s "$R/hung.pid" ] && [ "$i" -lt 30 ]; do
	sleep 1
	i=$((i + 1))
done
GP=$(cat "$D/guard.pid" 2>/dev/null)
if [ -n "$GP" ] && tr '\000' ' ' <"/proc/$GP/cmdline" 2>/dev/null | grep -q "$D/cstfw-rec.sh run"; then
	kill -KILL "$GP"
fi
wait_done 120
check "guard was killed" '[ -n "$GP" ] && ! kill -0 "$GP" 2>/dev/null'
check "dead-man acted" 'grep -q "dead-man acting" "$D/guard.log"'
check "dead-man killed the live tool" 'grep -q "killed tool.pid" "$D/guard.log"'
check "no restore while the tool was alive" '[ "$(calls restore)" -ge 1 ] && ! grep -q "restore while record alive" "$R/calls.log"'
check "recovered" 'res | grep -q "^recovered; driver bound"'
check "lock in the test root released" '[ ! -d "$R/tmp/wallview-panel.lock" ]'
teardown

echo "dry run: $FAILS failures (test root $T, left in place for inspection)"
[ "$FAILS" = 0 ]
