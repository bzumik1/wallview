#!/bin/sh
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
GUARD=${GUARD:-$REPO/tools/touchfw/cstfw-rec.sh}
GSH=${GUARD_SHELL:-sh}
WORKDIR=${OUT:-$REPO/out/touchfw-guard-test}
OWNER="t3-mac · touch raw recording #67 · test"
export TEST_MARGIN=3 TEST_SHORT=4 TEST_END_LIMIT=20 TEST_DEADMAN_GRACE=3 TEST_DEADMAN_POLL=1 TEST_BIND_PAUSE=1 \
	TEST_WAIT_DEV=2 TEST_HOLD_POLL=1 TEST_PAD=4 TEST_POLL=0.2

now() {
	perl -MTime::HiRes -e 'printf "%.3f\n", Time::HiRes::time()'
}

setup() {
	CASE=$1
	ROOT=$WORKDIR/$CASE
	rm -rf "$ROOT"
	case "$ROOT" in "$WORKDIR"/?*) ;; *) echo "refusing a test root outside $WORKDIR: $ROOT" >&2; exit 1 ;; esac
	mkdir -p "$ROOT/proc/bus/input" "$ROOT/sys/bus/i2c/drivers/Hynitron-TS" "$ROOT/tmp/touchrec/run1" "$ROOT/data/wallview" \
		"$ROOT/run/wallview" "$ROOT/usr/sbin" "$ROOT/sbin" "$ROOT/etc/init.d" "$ROOT/bin" "$ROOT/sys/class/backlight/backlight"
: >"$ROOT/.cstfw-rec-test-root"
	echo 128 >"$ROOT/sys/class/backlight/backlight/brightness"
	echo 255 >"$ROOT/sys/class/backlight/backlight/max_brightness"
	: >"$ROOT/sys/bus/i2c/drivers/Hynitron-TS/1-005a"
	echo "N: Name=\"Hynitron cst3xx Touchscreen\"" >"$ROOT/proc/bus/input/devices"
	cat >"$ROOT/etc/init.d/S35wallview-touch" <<EOF
#!/bin/sh
if sh -c 'kill -TERM \$\$; exit 0' 2>/dev/null; then t=ignored; else t=default; fi
echo "S35 \$* TERM \$t" >> "$ROOT/calls.log"
EOF
	chmod +x "$ROOT/etc/init.d/S35wallview-touch"
	: >"$ROOT/wt.running"
	cat >"$ROOT/bin/setsid" <<EOF
#!/bin/sh
[ -e "$ROOT/setsid.fail" ] && exit 1
exec "\$@"
EOF
	cat >"$ROOT/bin/sha256sum" <<'EOF'
#!/bin/sh
shasum -a 256 "$@"
EOF
	cat >"$ROOT/bin/pidof" <<EOF
#!/bin/sh
[ "\$1" = wallview-touch ] && [ -e "$ROOT/wt.running" ] && { echo 4242; exit 0; }
exit 1
EOF
	cat >"$ROOT/bin/df" <<EOF
#!/bin/sh
[ -e "$ROOT/inject.marker" ] && echo injected > "$ROOT/data/wallview/cstfw-failed"
printf 'Filesystem 1K-blocks Used Available Use%% Mounted\\ntmpfs 1000000 0 900000 0%% /tmp\\n'
EOF
	cat >"$ROOT/usr/sbin/wallview-boot" <<EOF
#!/bin/sh
[ -n "\$1" ] || { echo "usage: wallview-boot linux|... reboot [--force] [--reset-tries] [--health <count>] <reason>" >&2; exit 2; }
echo "wallview-boot \$*" >> "$ROOT/reboot.log"
case "\$2" in --force) exit 0 ;; esac
exit \$(cat "$ROOT/wallview-boot.rc" 2>/dev/null || echo 0)
EOF
	cat >"$ROOT/sbin/reboot" <<EOF
#!/bin/sh
echo "reboot \$*" >> "$ROOT/reboot.log"
EOF
	cat >"$ROOT/bin/date" <<EOF
#!/bin/sh
if [ "\$1" = +%s ] && [ -e "$ROOT/clock.stepped" ]; then
	echo \$((\$(/bin/date +%s) + 3600))
	exit 0
fi
exec /bin/date "\$@"
EOF
	cat >"$ROOT/tmp/touchrec/run1/cstfw-rec" <<EOF
#!/bin/sh
echo "\$(perl -MTime::HiRes -e 'printf "%.3f", Time::HiRes::time()') start \$*" >> "$ROOT/calls.log"
mode=\$(cat "$ROOT/tool.mode" 2>/dev/null)
case "\$1" in
reset)
	if [ "\$mode" = badrows ]; then echo "d20c 41 0e 63 99"; else
	printf 'after reset:\\nd1f4 0d 00 08 00\\nd1f8 e0 01 e0 01\\nd1fc dc 5f ca ca\\nd200 02 03 00 00\\nd204 01 4b a8 00\\nd208 01 00 00 03\\nd20c 28 8f 09 42\\n'; fi
	;;
restore)
	[ -e "$ROOT/sys/bus/i2c/drivers/Hynitron-TS/1-005a" ] && { echo "cstfw: driver still bound"; exit 2; }
	if [ -s "$ROOT/hung.pid" ] && kill -0 "\$(cat "$ROOT/hung.pid")" 2>/dev/null; then
		echo "restore while record alive" >> "$ROOT/calls.log"
	fi
	[ "\$mode" = restorefail ] && { echo "T 1 1 restore FAIL"; exit 4; }
	echo "T 1 1 restore ok"
	;;
record)
	case "\$mode" in
	hang) trap '' TERM; echo \$\$ > "$ROOT/hung.pid"; while :; do sleep 1; done ;;
	crash) kill -SEGV \$\$ ;;
	rc1 | rc3 | rc4) echo "T 1 1 end cap 0 touch=0 shift1=0 frame4=no"; exit \${mode#rc} ;;
	flash) echo "attempt 1" ;;
	touchonce) if [ -e "$ROOT/touched" ]; then t=0; else t=2; : > "$ROOT/touched"; fi; echo "T 1 1 end cap 5 touch=\$t shift1=0 frame4=no" ;;
	frame4) echo "T 1 1 end cap 5 touch=0 shift1=0 frame4=yes" ;;
	rc6) echo "T 1 1 end stuck 0 touch=0 shift1=0 frame4=no"; sleep 1; exit 6 ;;
	rc5) echo "T 1 1 end framing 0 touch=0 shift1=0 frame4=no"; exit 5 ;;
	rc8) echo "T 1 1 end chipreset 0 touch=0 shift1=0 frame4=no"; exit 8 ;;
	*) sleep 1; echo "T 1 1 end cap 5 touch=0 shift1=0 frame4=no" ;;
	esac
	;;
esac
echo "\$(perl -MTime::HiRes -e 'printf "%.3f", Time::HiRes::time()') end \$1" >> "$ROOT/calls.log"
exit 0
EOF
	chmod +x "$ROOT"/bin/* "$ROOT/usr/sbin/wallview-boot" "$ROOT/sbin/reboot" "$ROOT/tmp/touchrec/run1/cstfw-rec"
	cp "$GUARD" "$ROOT/tmp/touchrec/run1/cstfw-rec.sh"
	SHA=$(shasum -a 256 "$ROOT/tmp/touchrec/run1/cstfw-rec" | cut -c1-64)
	T0=$(/bin/date +%s)
	echo "0.00 0.00" >"$ROOT/proc/uptime"
	(
		while [ -d "$ROOT" ] && [ ! -e "$ROOT/stop.sim" ]; do
			echo "$(($(/bin/date +%s) - T0)).00 0.00" >"$ROOT/proc/uptime.new"
			mv "$ROOT/proc/uptime.new" "$ROOT/proc/uptime"
			d=$ROOT/sys/bus/i2c/drivers/Hynitron-TS
			if [ -s "$d/unbind" ]; then
				rm -f "$d/1-005a" "$ROOT/wt.running"
				echo "" >"$ROOT/proc/bus/input/devices"
				: >"$d/unbind"
			fi
			if [ -s "$d/bind" ]; then
				if [ ! -e "$ROOT/bind.fail" ]; then
					: >"$d/1-005a"
					[ -e "$ROOT/nodev" ] || echo "N: Name=\"Hynitron cst3xx Touchscreen\"" >"$ROOT/proc/bus/input/devices"
					[ -e "$ROOT/nowt" ] || : >"$ROOT/wt.running"
				fi
				echo "bind" >>"$ROOT/calls.log"
				: >"$d/bind"
			fi
			sleep 0.1
		done
	) &
	SIM=$!
	PATH=$ROOT/bin:$PATH
	export PATH
}

batch() {
	printf '%s\n' "$@" >"$ROOT/tmp/touchrec/run1/batch"
}

check_root() {
	[ -n "$ROOT" ] && [ -e "$ROOT/.cstfw-rec-test-root" ] || { echo "no marked test root, guard not started" >&2; exit 1; }
}

run_guard() {
	check_root
	ROOT=$ROOT $GSH "$ROOT/tmp/touchrec/run1/cstfw-rec.sh" "$@"
}

start_guard() {
	check_root
	(ROOT=$ROOT exec $GSH "$ROOT/tmp/touchrec/run1/cstfw-rec.sh" run run1 "$OWNER" "${1:-$SHA}" "${2:-notouch}" >"$ROOT/guard.out" 2>&1) &
	GPID=$!
}

wait_done() {
	i=0
	while [ ! -e "$ROOT/tmp/touchrec/run1/done" ] && [ "$i" -lt "${1:-60}" ]; do
		sleep 1
		i=$((i + 1))
	done
	sleep 1
}

teardown() {
	: >"$ROOT/stop.sim"
	kill "$SIM" 2>/dev/null
	wait "$SIM" 2>/dev/null
}

FAILS=0
check() {
	if eval "$2"; then
		:
	else
		echo "FAIL $CASE: $1"
		FAILS=$((FAILS + 1))
	fi
}

res() {
	cat "$ROOT/tmp/touchrec/run1/guard.result" 2>/dev/null
}

calls() {
	grep -c " start $1" "$ROOT/calls.log" 2>/dev/null
}

t_normal() {
	setup normal
	batch "reset" "record 1 2 10 late" "reset"
	start_guard
	wait_done
	check "result ok" 'res | grep -q "^ok; driver bound, input device yes"'
	check "lock released" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	check "driver bound" '[ -e "$ROOT/sys/bus/i2c/drivers/Hynitron-TS/1-005a" ]'
	check "tool calls" '[ "$(calls reset)" = 2 ] && [ "$(calls record)" = 1 ] && [ "$(calls restore)" = 2 ]'
	check "1 s between tool runs" 'awk '\''$1 !~ /^[0-9]/ { next } $2 == "end" { e = $1 } $2 == "start" && e { if ($1 - e < 0.9) bad = 1 } END { exit bad }'\'' "$ROOT/calls.log"'
	check "no reboot" '[ ! -e "$ROOT/reboot.log" ]'
	teardown
}

t_hung() {
	setup hung
	echo hang >"$ROOT/tool.mode"
	batch "record 1 1 10 late"
	start_guard
	wait_done 40
	check "tool killed" 'grep -q "tool killed" "$ROOT/tmp/touchrec/run1/guard.log"'
	check "restore after kill" '[ "$(calls restore)" -ge 1 ]'
	check "ended ok" 'res | grep -q "driver bound"'
	teardown
}

t_deadman() {
	setup deadman
	echo hang >"$ROOT/tool.mode"
	batch "record 1 2 10 late"
	start_guard
	sleep 4
	kill -KILL "$GPID" 2>/dev/null
	tp=$(cat "$ROOT/tmp/touchrec/run1/tool.pid" 2>/dev/null)
	[ -n "$tp" ] && kill -KILL "$tp" 2>/dev/null
	wait_done 60
	check "dead-man acted" 'grep -q "dead-man acting" "$ROOT/tmp/touchrec/run1/guard.log"'
	check "recovered" 'res | grep -q "^recovered; driver bound"'
	check "lock released" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	teardown
}

t_stale() {
	setup stale
	batch "reset"
	echo run1 >"$ROOT/tmp/touchrec/run1/done"
	start_guard
	wait "$GPID"
	check "refused" '[ -e "$ROOT/tmp/touchrec/run1.refused" ]'
	check "no lock" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	check "no tool call" '[ ! -e "$ROOT/calls.log" ]'
	teardown
}

t_lockheld() {
	setup lockheld
	batch "reset"
	mkdir "$ROOT/tmp/wallview-panel.lock"
	echo other >"$ROOT/tmp/wallview-panel.lock/owner"
	start_guard
	wait "$GPID"
	check "refused" 'res | grep -q "refused lock held by other"'
	check "lock kept" '[ "$(cat "$ROOT/tmp/wallview-panel.lock/owner")" = other ]'
	check "driver untouched" '[ -e "$ROOT/sys/bus/i2c/drivers/Hynitron-TS/1-005a" ] && [ ! -e "$ROOT/calls.log" ]'
	teardown
}

t_changed() {
	setup changed
	batch "reset"
	: >"$ROOT/inject.marker"
	start_guard
	wait "$GPID"
	check "refused after lock" 'res | grep -q "refused after lock: failed-flash marker appeared"'
	check "lock released" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	check "no tool call" '[ ! -e "$ROOT/calls.log" ] || ! grep -q start "$ROOT/calls.log"'
	teardown
}

t_bindfail() {
	setup bindfail
	: >"$ROOT/bind.fail"
	batch "reset"
	start_guard
	wait_done 40
	check "reboot without --force" 'grep -q "^wallview-boot reboot touch recording guard" "$ROOT/reboot.log" && ! grep -q -- "--force" "$ROOT/reboot.log"'
	check "two binds" '[ "$(grep -c "^bind" "$ROOT/calls.log")" = 2 ]'
	check "log kept" '[ -s "$ROOT/data/wallview/touchrec-last.log" ]'
	teardown
}

t_healthoff() {
	setup healthoff
	: >"$ROOT/bind.fail"
	: >"$ROOT/data/wallview/health-off"
	batch "reset"
	start_guard
	wait_done 40
	check "no reboot" '[ ! -e "$ROOT/reboot.log" ]'
	check "result names health-off" 'res | grep -q "no reboot: health-off"'
	check "lock released" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	teardown
}

t_holdends() {
	setup holdends
	: >"$ROOT/bind.fail"
	echo 12 >"$ROOT/run/wallview/no-reboot"
	batch "reset"
	start_guard
	wait_done 60
	check "waited for the hold" 'grep -q "slot-write hold" "$ROOT/tmp/touchrec/run1/guard.log"'
	check "rebooted after the hold" 'grep -q "^wallview-boot reboot touch" "$ROOT/reboot.log"'
	teardown
}

t_holdstays() {
	setup holdstays
	: >"$ROOT/bind.fail"
	echo 99999 >"$ROOT/run/wallview/no-reboot"
	batch "reset"
	start_guard
	wait_done 90
	check "no reboot" '[ ! -e "$ROOT/reboot.log" ]'
	check "result names the hold" 'res | grep -q "slot-write hold outlasts"'
	teardown
}

t_floor() {
	setup floor
	: >"$ROOT/bind.fail"
	echo 75 >"$ROOT/wallview-boot.rc"
	batch "reset"
	start_guard
	wait_done 40
	check "plain first, then --force" '[ "$(sed -n 1p "$ROOT/reboot.log")" = "wallview-boot reboot touch recording guard: driver not bound" ] && sed -n 2p "$ROOT/reboot.log" | grep -q -- "--force"'
	teardown
}

t_noreboot_sub() {
	setup nosub
	: >"$ROOT/bind.fail"
	printf '#!/bin/sh\necho "wallview-boot $*" >> "%s/reboot.log"\necho "usage: wallview-boot linux|android" >&2\nexit 2\n' "$ROOT" >"$ROOT/usr/sbin/wallview-boot"
	batch "reset"
	start_guard
	wait_done 40
	check "reboot -f" 'grep -q "^reboot -f" "$ROOT/reboot.log" && ! grep -q wallview-boot "$ROOT/reboot.log"'
	teardown
}

t_refused_lines() {
	for l in "flash x --recover --erase-and-program" "watch 20 3 0xd10e" "peek 0xd1f0 4" "boot-check" "info" "record 1 2 0 late" \
		"record 0 2 0 early" "reset; reboot"; do
		setup refused
		batch "reset" "$l"
		start_guard
		wait "$GPID"
		check "line refused: $l" 'res | grep -q "^refused batch: line 2 not allowed"'
		check "no lock: $l" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ] && [ ! -e "$ROOT/calls.log" ]'
		teardown
	done
}

t_idempotent() {
	setup idempotent
	batch "record 1 1 10 late"
	start_guard
	wait_done
	before=$(calls restore)
	binds=$(grep -c "^bind" "$ROOT/calls.log")
	run_guard recover run1 >/dev/null 2>&1
	check "recover after a good end: no restore, no bind, no reboot" '[ "$(calls restore)" = "$before" ] && [ "$(grep -c "^bind" "$ROOT/calls.log")" = "$binds" ] && [ ! -e "$ROOT/reboot.log" ]'
	check "recover result" 'res | grep -q "^recovered; driver bound"'
	teardown
}

t_at_clockstep() {
	setup clockstep
	at=$(($(/bin/date +%s) + 4))
	batch "at $at record 1 1 10 late"
	start_guard
	sleep 1
	: >"$ROOT/clock.stepped"
	wait_done 40
	t_rec=$(awk '/start record/ { print int($1); exit }' "$ROOT/calls.log")
	check "record ran at its uptime target despite the clock step" '[ -n "$t_rec" ] && [ $((t_rec - at)) -ge -1 ] && [ $((t_rec - at)) -le 2 ]'
	teardown
}

t_touch_repeat() {
	setup touchrepeat
	echo touchonce >"$ROOT/tool.mode"
	batch "record 1 1 10 late"
	start_guard
	wait_done 40
	check "repeated once" '[ "$(calls record)" = 2 ] && grep -q "invalid: touch detected" "$ROOT/tmp/touchrec/run1/guard.log"'
	teardown
	setup touchkind
	echo touchonce >"$ROOT/tool.mode"
	batch "record 1 1 10 late"
	start_guard "" touch
	wait_done 40
	check "no repeat in a touch batch" '[ "$(calls record)" = 1 ]'
	teardown
}

t_frame4() {
	setup frame4
	echo frame4 >"$ROOT/tool.mode"
	batch "record 1 1 300 early" "ifnot-frame4 record 1 1 300 early" "ifnot-frame4 record 1 1 300 early"
	start_guard
	wait_done 40
	check "skipped after frame 4" '[ "$(calls record)" = 1 ]'
	teardown
}

t_stops() {
	for m in rc5 rc8; do
		setup "stop$m"
		echo "$m" >"$ROOT/tool.mode"
		batch "record 1 1 10 late" "reset"
		start_guard
		wait_done 40
		check "stopped on $m" 'res | grep -q "stopped: "'
		check "reset after $m not run" '[ "$(calls reset)" = 0 ]'
		teardown
	done
	setup stoprc6
	echo rc6 >"$ROOT/tool.mode"
	batch "record 1 1 10 late" "record 1 1 10 late" "reset"
	start_guard
	wait_done 60
	check "stopped on the second rc 6" 'res | grep -q "stopped: second run with rc 6"'
	teardown
}

t_flashmsg() {
	setup flashmsg
	echo flash >"$ROOT/tool.mode"
	batch "record 1 1 10 late" "reset"
	start_guard
	wait_done 40
	check "stopped" 'res | grep -q "stopped: flash-path message"'
	check "second item not run" '[ "$(calls reset)" = 0 ]'
	teardown
}

t_rows() {
	setup rows
	echo badrows >"$ROOT/tool.mode"
	batch "reset" "record 1 1 10 late"
	start_guard
	wait_done 40
	check "stopped on rows" 'res | grep -q "stopped: info rows differ"'
	check "record not run" '[ "$(calls record)" = 0 ]'
	teardown
}

t_nodeadman() {
	setup nodeadman
	: >"$ROOT/setsid.fail"
	batch "reset"
	start_guard
	wait "$GPID"
	check "refused without dead-man" 'res | grep -q "dead-man did not start"'
	check "driver never unbound" '[ -e "$ROOT/sys/bus/i2c/drivers/Hynitron-TS/1-005a" ] && [ ! -e "$ROOT/calls.log" ]'
	check "lock released" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	teardown
}

wait_for() {
	i=0
	while ! eval "$1" && [ "$i" -lt 80 ]; do
		sleep 0.5
		i=$((i + 1))
	done
}

t_restorefail() {
	TEST_DEADMAN_GRACE=60
	setup restorefail
	echo restorefail >"$ROOT/tool.mode"
	batch "record 1 1 10 late" "reset"
	start_guard
	wait_done 60
	check "stopped after three failed restores" 'res | grep -q "^stopped: restore failed three times; driver bound"'
	check "next item not run" '[ "$(calls reset)" = 0 ]'
	check "end sequence tried three more restores" '[ "$(calls restore)" = 6 ]'
	check "no reboot" '[ ! -e "$ROOT/reboot.log" ]'
	teardown
	setup restoreladder
	echo restorefail >"$ROOT/tool.mode"
	: >"$ROOT/bind.fail"
	batch "record 1 1 10 late"
	start_guard
	wait_done 60
	check "ladder: six restores, two binds, reboot without --force" '[ "$(calls restore)" = 6 ] && [ "$(grep -c "^bind" "$ROOT/calls.log")" = 2 ] && grep -q "^wallview-boot reboot touch" "$ROOT/reboot.log" && ! grep -q -- --force "$ROOT/reboot.log"'
	teardown
	TEST_DEADMAN_GRACE=3
}

t_badrc() {
	for m in crash rc1 rc3 rc4; do
		setup "bad$m"
		echo "$m" >"$ROOT/tool.mode"
		batch "record 1 1 10 late" "record 1 1 10 late" "reset"
		start_guard
		wait_done 60
		check "stopped on the second $m" 'res | grep -q "^stopped: second run with rc "'
		check "reset after $m not run" '[ "$(calls reset)" = 0 ]'
		teardown
	done
}

t_livetool() {
	setup livetool
	echo hang >"$ROOT/tool.mode"
	: >"$ROOT/nowt"
	batch "record 1 2 10 late"
	start_guard
	wait_for '[ -s "$ROOT/hung.pid" ]'
	kill -KILL "$GPID" 2>/dev/null
	wait_done 60
	check "dead-man acted" 'grep -q "dead-man acting" "$ROOT/tmp/touchrec/run1/guard.log"'
	check "dead-man killed the live tool" 'grep -q "killed tool.pid" "$ROOT/tmp/touchrec/run1/guard.log"'
	check "no restore while the tool was alive" '[ "$(calls restore)" -ge 1 ] && ! grep -q "restore while record alive" "$ROOT/calls.log"'
	check "dead-man started S35 with TERM at its default" 'grep -q "^S35 start TERM default" "$ROOT/calls.log"'
	check "recovered" 'res | grep -q "^recovered; driver bound"'
	teardown
}

t_abort() {
	setup abort
	batch "record 1 1 10 late" "record 1 1 10 late" "reset"
	start_guard
	wait_for 'grep -q "start record" "$ROOT/calls.log" 2>/dev/null'
	: >"$ROOT/tmp/touchrec/run1/abort"
	wait_done 60
	check "stopped on abort" 'res | grep -q "^stopped: abort requested; driver bound"'
	check "later items not run" '[ "$(calls record)" = 1 ] && [ "$(calls reset)" = 0 ]'
	teardown
}

t_lockowner() {
	setup lockowner
	batch "record 1 2 10 late"
	start_guard
	wait_for 'grep -q "start record" "$ROOT/calls.log" 2>/dev/null'
	echo "someone else" >"$ROOT/tmp/wallview-panel.lock/owner"
	wait_done 60
	check "lock of another owner kept" '[ "$(cat "$ROOT/tmp/wallview-panel.lock/owner" 2>/dev/null)" = "someone else" ]'
	check "driver bound" 'res | grep -q "driver bound"'
	teardown
}

t_nodev() {
	setup nodev
	: >"$ROOT/nodev"
	batch "reset"
	start_guard
	wait_done 60
	check "no ok without the input device" 'res | grep -q "^fail driver bound but no input device"'
	check "lock released" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	teardown
}

t_s35() {
	setup s35
	: >"$ROOT/nowt"
	batch "reset"
	start_guard
	wait_done 60
	check "S35 started with TERM at its default" 'grep -q "^S35 start TERM default" "$ROOT/calls.log"'
	check "result names the start" 'res | grep -q "wallview-touch started"'
	teardown
}

t_recover_later() {
	setup recoverlater
	batch "reset"
	start_guard
	wait_done 60
	echo hang >"$ROOT/tool.mode"
	d2=$ROOT/tmp/touchrec/run2
	mkdir -p "$d2"
	cp "$ROOT/tmp/touchrec/run1/cstfw-rec" "$ROOT/tmp/touchrec/run1/cstfw-rec.sh" "$d2/"
	printf '%s\n' "record 1 3 10 late" >"$d2/batch"
	check_root
	(ROOT=$ROOT exec $GSH "$d2/cstfw-rec.sh" run run2 "$OWNER" "$SHA" notouch >"$ROOT/guard2.out" 2>&1) &
	wait_for '[ -s "$ROOT/hung.pid" ]'
	run_guard recover run1 >"$ROOT/recover.out" 2>&1
	rrc=$?
	check "recover of a finished run refused while a later run holds the lock" '[ "$rrc" = 75 ]'
	check "no restore while the later run records" '! grep -q "restore while record alive" "$ROOT/calls.log"'
	check "lock still held by the later run" 'grep -q "run2" "$ROOT/tmp/wallview-panel.lock/owner"'
	wait_for '[ -e "$d2/done" ]'
	check "later run ended" '[ -e "$d2/done" ] && [ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	teardown
}

t_removed_run() {
	setup removedrun
	batch "reset"
	start_guard
	wait_for '[ -s "$ROOT/tmp/touchrec/run1/deadman.pid" ]'
	dm=$(cat "$ROOT/tmp/touchrec/run1/deadman.pid")
	wait_for 'ps -o command= -p "$dm" | grep -q "cstfw-rec.sh deadman" && ! ps -o command= -p "$dm" | grep -q bin/setsid && pgrep -P "$dm" sleep >/dev/null'
	kill -STOP "$dm"
	check "dead-man stopped while its run is open" '[ ! -e "$ROOT/tmp/touchrec/run1/done" ]'
	wait_done 60
	d1=$(cat "$ROOT/tmp/touchrec/run1/deadline")
	d2=$ROOT/tmp/touchrec/run2
	mkdir -p "$d2"
	cp "$ROOT/tmp/touchrec/run1/cstfw-rec" "$ROOT/tmp/touchrec/run1/cstfw-rec.sh" "$d2/"
	rm -rf "$ROOT/tmp/touchrec/run1"
	echo hang >"$ROOT/tool.mode"
	printf '%s\n' "record 1 20 10 late" >"$d2/batch"
	check_root
	(ROOT=$ROOT exec $GSH "$d2/cstfw-rec.sh" run run2 "$OWNER" "$SHA" notouch >"$ROOT/guard2.out" 2>&1) &
	wait_for '[ -s "$ROOT/hung.pid" ]'
	wait_for '[ "$(cut -d. -f1 "$ROOT/proc/uptime")" -gt $((d1 + TEST_DEADMAN_GRACE + 1)) ]'
	check "later run still recording when the old dead-man wakes" '[ ! -e "$d2/done" ] && kill -0 "$(cat "$ROOT/hung.pid")" 2>/dev/null'
	kill -CONT "$dm"
	wait_for '! kill -0 "$dm" 2>/dev/null'
	check "old dead-man exited" '! kill -0 "$dm" 2>/dev/null'
	check "old run directory not recreated" '[ ! -e "$ROOT/tmp/touchrec/run1" ]'
	check "no restore while the later run records" '! grep -q "restore while record alive" "$ROOT/calls.log"'
	wait_for '[ -e "$d2/done" ]'
	check "later run ended ok" 'grep -q "^ok; driver bound" "$d2/guard.result" && [ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	check "no dead-man acted" '! grep -q "dead-man acting" "$d2/guard.log"'
	kill -KILL "$dm" 2>/dev/null
	teardown
}

t_removed_open() {
	setup removedopen
	echo hang >"$ROOT/tool.mode"
	batch "record 1 2 10 late"
	start_guard
	wait_for '[ -s "$ROOT/hung.pid" ]'
	kill -KILL "$GPID" 2>/dev/null
	d=$ROOT/tmp/touchrec/run1
	cp "$d/owner" "$ROOT/owner.saved"
	rm -rf "$d"
	wait_for '[ -e "$d/done" ]'
	check "dead-man acted for its own open run" 'grep -q "^recovered; driver bound" "$d/guard.result"'
	check "lock released by the run token" '[ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	kill -KILL "$(cat "$ROOT/hung.pid")" 2>/dev/null
	setup removedopen2
	echo hang >"$ROOT/tool.mode"
	batch "record 1 30 10 late"
	start_guard
	wait_for '[ -s "$ROOT/hung.pid" ]'
	kill -KILL "$GPID" 2>/dev/null
	check_root
	ROOT=$ROOT $GSH "$ROOT/tmp/touchrec/run1/cstfw-rec.sh" recover run1 >"$ROOT/recover.out" 2>&1
	check "recover by hand ended ok" 'grep -q "^recovered; driver bound" "$ROOT/tmp/touchrec/run1/guard.result" && [ ! -d "$ROOT/tmp/wallview-panel.lock" ]'
	dm=$(cat "$ROOT/tmp/touchrec/run1/deadman.pid")
	wait_for '! kill -0 "$dm" 2>/dev/null'
	check "dead-man left after recover by hand" '! kill -0 "$dm" 2>/dev/null && ! grep -q "dead-man acting" "$ROOT/tmp/touchrec/run1/guard.log"'
	kill -KILL "$dm" "$(cat "$ROOT/hung.pid")" 2>/dev/null
	teardown
}

t_badsha() {
	setup badsha
	batch "reset"
	start_guard 0000000000000000000000000000000000000000000000000000000000000000
	wait "$GPID"
	check "refused on sha256" 'res | grep -q "sha256 differs"'
	teardown
}

python3 -I -B "$HERE/check_guard_commands.py" "$GUARD" || { echo "guard command check failed: no guard is run"; exit 1; }
python3 -I -B "$HERE/mutants.py" checker-selftest "$REPO/tools/touchfw/cstfw-rec.sh" || { echo "checker self-test failed: no guard is run"; exit 1; }
mkdir -p "$WORKDIR"
TESTS=${TESTS:-"t_normal t_hung t_deadman t_stale t_lockheld t_changed t_bindfail t_healthoff t_holdends t_holdstays t_floor t_noreboot_sub t_refused_lines t_idempotent t_at_clockstep t_touch_repeat t_frame4 t_stops t_flashmsg t_rows t_nodeadman t_badsha t_restorefail t_badrc t_livetool t_abort t_lockowner t_nodev t_s35 t_recover_later t_removed_run t_removed_open"}
for t in $TESTS; do
	$t
done
echo "guard tests (cases run one after another): $FAILS failures"
[ "$FAILS" = 0 ] || exit 1
[ "${MUTANTS:-1}" = 1 ] || exit 0
killed=0
nmut=0
python3 -I -B "$HERE/mutants.py" list-guard >"$WORKDIR/guard-mutants.txt"
while read -r name tests; do
	nmut=$((nmut + 1))
	mkdir -p "$WORKDIR/mutants"
	python3 -I -B "$HERE/mutants.py" "$name" "$GUARD" "$WORKDIR/mutants/$name.sh" || { echo "mutant $name: not applied"; continue; }
	GUARD="$WORKDIR/mutants/$name.sh" OUT="$WORKDIR/mutants/$name.d" MUTANTS=0 TESTS="$tests" "$GSH" "$0" >"$WORKDIR/mutants/$name.txt" 2>&1
	if grep -q "^FAIL " "$WORKDIR/mutants/$name.txt"; then
		killed=$((killed + 1))
		echo "mutant $name: killed by $tests ($(grep -m1 '^FAIL' "$WORKDIR/mutants/$name.txt"))"
	else
		echo "mutant $name: SURVIVED ($tests; $(tail -1 "$WORKDIR/mutants/$name.txt"))"
	fi
done <"$WORKDIR/guard-mutants.txt"
echo "guard mutants: $killed/$nmut killed"
[ "$nmut" -gt 0 ] && [ "$killed" = "$nmut" ]
