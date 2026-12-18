#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
export WALLVIEW_STORAGE_LIB=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/lib/wallview/storage
HEALTH=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/sbin/wallview-health
TEST_SHELL=${TEST_SHELL:-sh}
BROWSER=9999999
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

init_script() {
	printf '#!/bin/sh\necho "%s $1" >> "%s/calls"\n' "$1" "$ROOT" > "$ROOT/etc/init.d/$1"
	chmod +x "$ROOT/etc/init.d/$1"
}

setup() {
	CURRENT=$1
	ROOT=$(mktemp -d)
	export WALLVIEW_HEALTH_ROOT=$ROOT
	cd "$ROOT" || exit 1
	mkdir -p bin proc/sys/kernel sys/class/net/wlan0/statistics sys/class/block/misc sys/class/block/cache \
		run/wallview data/wallview etc/init.d dev tmp stub
	echo "wallview.slot=primary" > proc/cmdline
	echo "/dev/loop1 /data ext4 rw 0 0" > proc/mounts
	printf 'PARTNAME=misc\nDEVNAME=misc\n' > sys/class/block/misc/uevent
	printf 'PARTNAME=cache\nDEVNAME=cache\n' > sys/class/block/cache/uevent
	dd if=/dev/zero of=dev/misc bs=512 count=2048 2>/dev/null
	printf 'ANDROID!test-header' | dd of=dev/cache bs=1 conv=notrunc 2>/dev/null
	printf 'erofs-superblock' | dd of=dev/cache bs=1024 seek=65537 conv=notrunc 2>/dev/null
	: > dev/kmsg
	echo 0 > proc/sys/kernel/hung_task_detect_count
	echo 1000 > sys/class/net/wlan0/statistics/rx_packets
	echo "network={}" > etc/wpa_supplicant.conf
	touch run/wallview/network-started run/wallview/boot-complete
	echo /dev/loop1 > run/wallview/storage-ready
	stub fsync <<'EOF'
#!/bin/sh
[ ! -e "$WALLVIEW_HEALTH_ROOT/stub/full" ]
EOF
	: > calls
	stub ip <<EOF
#!/bin/sh
[ -e "$ROOT/stub/ip-hang" ] && sleep 60
case "\$*" in
*addr*) [ -e "$ROOT/stub/address" ] && echo "3: wlan0    inet 192.0.2.5/24 brd 192.0.2.255 scope global wlan0" ;;
*route*) [ -e "$ROOT/stub/gateway" ] && echo "default via 192.0.2.1 dev wlan0" ;;
esac
exit 0
EOF
	stub arping <<EOF
#!/bin/sh
[ -e "$ROOT/stub/arping" ]
EOF
	stub wpa_cli <<EOF
#!/bin/sh
[ -e "$ROOT/stub/wpa-dead" ] && exit 1
case "\$*" in
*status*) echo "wpa_state=\$(cat "$ROOT/stub/wpa_state" 2>/dev/null || echo COMPLETED)" ;;
*scan_results*) printf 'bssid / frequency / signal level / flags / ssid\n'; cat "$ROOT/stub/scan" 2>/dev/null ;;
*list_networks*) printf 'network id / ssid / bssid / flags\n0\tHome\tany\t[CURRENT]\n' ;;
esac
exit 0
EOF
	stub pidof <<EOF
#!/bin/sh
[ "\$1" = watchdog ] && echo "pidof \$*" >> "$ROOT/calls"
[ "\$1" = wallview-browser ] && [ -s "$ROOT/stub/browser" ] && { cat "$ROOT/stub/browser"; exit 0; }
[ "\$1" = e2fsck ] && [ -e "$ROOT/stub/e2fsck" ] && { echo 4321; exit 0; }
[ "\$1" = wallview-agent ] && [ -s "$ROOT/stub/agent" ] && { cat "$ROOT/stub/agent"; exit 0; }
exit 1
EOF
	stub dmesg <<EOF
#!/bin/sh
cat "$ROOT/stub/dmesg" 2>/dev/null
exit 0
EOF
	stub wallview-boot <<EOF
#!/bin/sh
echo "wallview-boot \$*" >> "$ROOT/calls"
exit 0
EOF
	stub wallview-state <<EOF
#!/bin/sh
echo "wallview-state \$*" >> "$ROOT/calls"
rc=\$(cat "$ROOT/stub/state-rc-\$1" 2>/dev/null || echo 0)
[ "\$rc" = 0 ] || exit "\$rc"
case "\$1" in
status) cat "$ROOT/stub/state-status" ;;
mark-good) sed 's/^slot_a_status=trial/slot_a_status=good/' "$ROOT/stub/state-status" > "$ROOT/stub/state-status.new" &&
	mv "$ROOT/stub/state-status.new" "$ROOT/stub/state-status" ;;
esac
exit 0
EOF
	echo 0x00000000 > "$ROOT/stub/os-reg7"
	stub devmem <<EOF
#!/bin/sh
echo "devmem \$*" >> "$ROOT/calls"
[ "\$1" = 0xff01021c ] || exit 1
if [ \$# -eq 3 ]; then
	[ -e "$ROOT/stub/devmem-write-fails" ] && exit 1
	printf '0x%08X\n' "\$3" > "$ROOT/stub/os-reg7"
else
	cat "$ROOT/stub/os-reg7"
fi
EOF
	init_script S07wallview-log
	init_script S40wallview-network
	init_script S60wallview-agent
	init_script S99wallview-kiosk
	PATH=$ROOT/bin:$ORIGINAL_PATH
	export PATH
}

identity() {
	{ dd if="$ROOT/dev/cache" bs=2048 count=1; dd if="$ROOT/dev/cache" bs=1024 skip=65537 count=1; } 2>/dev/null |
		sha256sum | cut -c1-16
}

misc_write() {
	printf '%s' "$2" | dd of="$ROOT/dev/misc" bs=512 seek="$1" count=1 conv=sync,notrunc 2>/dev/null
}

wifi_ok() {
	touch "$ROOT/stub/address" "$ROOT/stub/gateway" "$ROOT/stub/arping"
}

at() {
	echo "$1.00 0.00" > "$ROOT/proc/uptime"
	$TEST_SHELL "$HEALTH" tick
}

settle() {
	sleep 1
}

has_call() {
	grep -q -- "$1" "$ROOT/calls"
}

expect_call() {
	has_call "$1" || fail "expected call '$1' at $2"
}

expect_no_call() {
	has_call "$1" && fail "unexpected call '$1' at $2"
}

count_calls() {
	grep -c -- "$1" "$ROOT/calls"
}

teardown() {
	cd /
	[ -z "${GUARD_PID:-}" ] || kill "$GUARD_PID" 2>/dev/null
	GUARD_PID=
	for pid in ${FEEDER_PIDS:-}; do
		kill -9 "$pid" 2>/dev/null
		wait "$pid" 2>/dev/null
	done
	FEEDER_PIDS=
	if [ -n "${TEST_KEEP:-}" ]; then
		echo "kept $ROOT"
	else
		rm -rf "$ROOT"
	fi
}

ab_slot() {
	echo "wallview.slot=primary rauc.slot=A" > "$ROOT/proc/cmdline"
	printf 'booted=A\nrecord=valid\nmanual_good=%s\nslot_a_status=%s\nslot_b_status=good\ntries=1\n' "$2" "$1" > "$ROOT/stub/state-status"
}

fake_process() {
	mkdir -p "$ROOT/proc/$1"
	echo "$1 ($2) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 $3 0 0" > "$ROOT/proc/$1/stat"
	echo "$2" > "$ROOT/proc/$1/comm"
}

trial_ready() {
	wifi_ok
	echo 9999990 > "$ROOT/stub/agent"
	fake_process 9999990 wallview-agent 2000
	echo "$BROWSER" > "$ROOT/stub/browser"
	fake_process "$BROWSER" wallview-browse 3000
}

start_guard() {
	sh -c 'trap "echo usr1 >> \"$0\"" USR1; while :; do sleep 1; done' "$ROOT/stub/usr1" &
	GUARD_PID=$!
	fake_process "$GUARD_PID" wallview-guard 100
}

start_feeder() {
	env PATH="$ORIGINAL_PATH" sleep 60 &
	FEEDER_PID=$!
	FEEDER_PIDS="${FEEDER_PIDS:-} $FEEDER_PID"
	fake_process "$FEEDER_PID" "$1" 100
}

running() {
	kill -0 "$1" 2>/dev/null && [ "$(ps -o stat= -p "$1" | cut -c1)" != Z ]
}

alive_at() {
	echo "$1 $BROWSER" > "$ROOT/run/wallview/browser.alive"
	at "$1"
}

SUPERVISOR=9999980

chromium_ready() {
	echo /dev/mmcblk0p9 > "$ROOT/run/wallview/userdata-ready"
	echo "/dev/mmcblk0p9 /userdata ext4 rw 0 0" >> "$ROOT/proc/mounts"
	wifi_ok
	echo 9999990 > "$ROOT/stub/agent"
	fake_process 9999990 wallview-agent 2000
	echo "$SUPERVISOR" > "$ROOT/run/wallview/kiosk.pid"
	fake_process "$SUPERVISOR" wallview-kiosk 3000
	kiosk_status running dashboard 1 hardware
}

kiosk_status() {
	printf 'engine=chromium\nstate=%s\npage=%s\nloaded=%s\ncompositing=%s\ntime=%s\n' "$1" "$2" "$3" "$4" "${5:-STAMP}" > "$ROOT/stub/kiosk-status"
}

kiosk_at() {
	echo "$1 $SUPERVISOR" > "$ROOT/run/wallview/browser.alive"
	sed "s/STAMP/$1/" "$ROOT/stub/kiosk-status" > "$ROOT/run/wallview/kiosk-status"
	at "$1"
}

got_usr1() {
	waited=0
	while [ ! -s "$ROOT/stub/usr1" ] && [ "$waited" -lt 30 ]; do
		sleep 0.1
		waited=$((waited + 1))
	done
	[ -s "$ROOT/stub/usr1" ]
}

logged() {
	grep -q -- "$1" "$ROOT/run/wallview/health.log"
}

ORIGINAL_PATH=$PATH

setup "healthy Wi-Fi confirms the boot and proves the slot"
wifi_ok
at 100
at 130
expect_no_call "wallview-boot confirm" 130
at 170
expect_call "wallview-boot confirm" 170
expect_call "wallview-boot proven $(identity)" 170
at 200
at 260
[ "$(count_calls "wallview-boot confirm")" = 1 ] || fail "confirm ran more than once"
expect_no_call "S40wallview-network" 260
expect_no_call "wallview-state" 260
teardown

setup "dead radio on an unproven slot: restart, reset, reboot without counter reset"
rm -r "$ROOT/sys/class/net/wlan0"
at 400
at 579
expect_no_call "S40wallview-network restart" 579
at 580
expect_call "S40wallview-network restart" 580
at 880
expect_call "S40wallview-network reset" 880
at 1500
expect_no_call "reboot" 1500
at 1600
settle
expect_call "wallview-boot reboot --health 1 Wi-Fi fast" 1600
expect_no_call "--reset-tries" 1600
teardown

setup "missing AP on a proven slot waits 12 h, restarts only, then reboots with counter reset"
misc_write 2044 "WALLVIEW-PROVEN=$(identity)"
echo SCANNING > "$ROOT/stub/wpa_state"
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tNeighbour\n' > "$ROOT/stub/scan"
at 400
at 580
expect_call "S40wallview-network restart" 580
at 610
expect_call "wallview-boot confirm" 610
at 7600
at 40000
expect_no_call "S40wallview-network reset" 40000
expect_no_call "wallview-boot reboot" 40000
at 43600
settle
expect_no_call "wallview-boot reboot" 43600
at 43900
settle
expect_call "wallview-boot reboot --health 1 --reset-tries Wi-Fi ap-missing" 43900
teardown

setup "own network visible but no association is the slow class"
echo SCANNING > "$ROOT/stub/wpa_state"
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tHome\n' > "$ROOT/stub/scan"
at 400
at 2000
at 3100
settle
expect_call "S40wallview-network reset" 3100
expect_no_call "wallview-boot reboot" 3100
at 3200
settle
expect_no_call "wallview-boot reboot" 3200
at 3400
settle
expect_call "wallview-boot reboot --health 1 Wi-Fi slow" 3400
teardown

setup "a returning router after a long outage does not trigger a reboot"
misc_write 2044 "WALLVIEW-PROVEN=$(identity)"
echo SCANNING > "$ROOT/stub/wpa_state"
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tNeighbour\n' > "$ROOT/stub/scan"
at 400
at 7400
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tHome\n' > "$ROOT/stub/scan"
at 7800
settle
grep -q "Wi-Fi slow" "$ROOT/run/wallview/health.log" || fail "class change not seen"
expect_no_call "S40wallview-network reset" 7800
expect_no_call "wallview-boot reboot" 7800
teardown

setup "panel lock: no restarts, last resort after 2 h"
rm -r "$ROOT/sys/class/net/wlan0"
mkdir "$ROOT/tmp/wallview-panel.lock"
at 400
at 580
at 880
at 1600
expect_no_call "S40wallview-network" 1600
expect_no_call "wallview-boot reboot" 1600
at 7600
settle
expect_call "wallview-boot reboot --health 1 Wi-Fi fast for 7200 s while inhibited" 7600
teardown

setup "no Wi-Fi configuration with /data mounted: boot confirmed, no network action"
rm "$ROOT/etc/wpa_supplicant.conf"
at 100
at 170
expect_call "wallview-boot confirm" 170
at 5000
at 50000
expect_no_call "S40wallview-network" 50000
expect_no_call "wallview-boot reboot" 50000
teardown

setup "configuration unknown while /data is not mounted and S40 has not run"
rm "$ROOT/etc/wpa_supplicant.conf" "$ROOT/run/wallview/network-started"
: > "$ROOT/proc/mounts"
at 100
at 170
expect_no_call "wallview-boot confirm" 170
teardown

setup "boot stalled before the kiosk on an unproven slot: display reboot at the 900 s floor"
rm "$ROOT/etc/wpa_supplicant.conf" "$ROOT/run/wallview/boot-complete"
at 100
at 600
expect_no_call "wallview-boot reboot" 600
at 899
expect_no_call "wallview-boot reboot" 899
at 900
settle
expect_call "wallview-boot reboot --health 1 boot stalled" 900
expect_no_call "--reset-tries" 900
teardown

setup "stale heartbeat: browser killed, survives SIGKILL, kernel stuck reboot"
wifi_ok
echo "$BROWSER" > "$ROOT/stub/browser"
mkdir -p "$ROOT/proc/$BROWSER"
echo "$BROWSER (wallview-browse) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 10000 0 0" > "$ROOT/proc/$BROWSER/stat"
echo "190 $BROWSER" > "$ROOT/run/wallview/browser.alive"
at 200
grep -q "killing wallview-browser" "$ROOT/run/wallview/health.log" && fail "killed a browser with a fresh heartbeat"
at 300
grep -q "killing wallview-browser $BROWSER: heartbeat stale" "$ROOT/run/wallview/health.log" || fail "stale browser not killed"
at 340
grep -q "kernel stuck: wallview-browser $BROWSER survived SIGKILL" "$ROOT/run/wallview/health.log" || fail "survivor not detected"
at 600
expect_no_call "wallview-boot reboot" 600
at 900
settle
expect_call "wallview-boot reboot --health 1 --reset-tries kernel stuck" 900
teardown

setup "browser without a heartbeat file is left alone"
wifi_ok
echo "$BROWSER" > "$ROOT/stub/browser"
mkdir -p "$ROOT/proc/$BROWSER"
echo "$BROWSER (wallview-browse) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 100 0 0" > "$ROOT/proc/$BROWSER/stat"
at 1000
at 2000
grep -q "killing" "$ROOT/run/wallview/health.log" && fail "killed a browser that never wrote a heartbeat"
teardown

setup "DRM commit timeouts: browser killed, then reboot when they continue"
wifi_ok
echo "$BROWSER" > "$ROOT/stub/browser"
mkdir -p "$ROOT/proc/$BROWSER"
echo "$BROWSER (wallview-browse) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 100 0 0" > "$ROOT/proc/$BROWSER/stat"
: > "$ROOT/stub/dmesg"
at 1000
printf 'flip_done timed out\nflip_done timed out\nflip_done timed out\nwallview-health: flip_done timed out\n' > "$ROOT/stub/dmesg"
at 1030
grep -q "killing wallview-browser $BROWSER: DRM commit timeouts" "$ROOT/run/wallview/health.log" || fail "browser not killed on DRM timeouts"
rm -r "$ROOT/proc/$BROWSER"
printf 'flip_done timed out\n%.0s' 1 2 3 4 5 6 > "$ROOT/stub/dmesg"
at 1060
settle
expect_call "wallview-boot reboot --health 1 display stuck" 1060
teardown

setup "wallview.test=1: no proven marker, no counter reset"
wifi_ok
echo "wallview.slot=primary wallview.test=1" > "$ROOT/proc/cmdline"
at 100
at 200
at 700
expect_no_call "wallview-boot confirm" 700
expect_no_call "wallview-boot proven" 700
teardown

setup "backoff on a proven slot with two earlier supervisor reboots"
misc_write 2044 "WALLVIEW-PROVEN=$(identity)"
misc_write 2045 "WALLVIEW-HEALTH=2"
rm -r "$ROOT/sys/class/net/wlan0"
at 400
at 10000
at 10599
expect_no_call "wallview-boot reboot" 10599
at 11200
settle
expect_call "wallview-boot reboot --health 3 --reset-tries" 11200
teardown

setup "reboot counter cleared after 6 h of health"
wifi_ok
misc_write 2045 "WALLVIEW-HEALTH=1"
at 100
at 21699
expect_no_call "wallview-boot health 0" 21699
at 21700
expect_call "wallview-boot health 0" 21700
teardown

setup "dead loops are started again, missing pid files are not"
wifi_ok
echo 9999998 > "$ROOT/run/wallview-kiosk-loop.pid"
at 100
expect_call "S99wallview-kiosk start" 100
expect_no_call "S60wallview-agent" 100
expect_no_call "S07wallview-log" 100
teardown

setup "a dead log loop is respawned, but not once the system is stopping"
wifi_ok
echo 9999998 > "$ROOT/run/wallview-log-loop.pid"
at 100
expect_call "S07wallview-log respawn" 100
grep -qx "<13>wallview-health: log loop gone, starting it again" "$ROOT/dev/kmsg" || fail "log loop restart not announced"
grep -v "^<13>wallview-health: " "$ROOT/dev/kmsg" && fail "kernel log lines without the notice priority"
: > "$ROOT/calls"
touch "$ROOT/run/wallview/stopping"
at 130
expect_no_call "S07wallview-log" 130
teardown

setup "a hanging probe is abandoned and recorded"
touch "$ROOT/stub/ip-hang"
at 400
grep -q "probe address abandoned" "$ROOT/run/wallview/health.log" || fail "hanging probe not abandoned"
grep -q "^address " "$ROOT/run/wallview/health/stuck" || fail "abandoned probe not recorded"
rm "$ROOT/stub/ip-hang"
at 430
grep -q "probe address finished after being abandoned" "$ROOT/run/wallview/health.log" || fail "finished probe not pruned"
teardown

setup "three stuck probe groups mean kernel stuck"
wifi_ok
mkdir -p "$ROOT/run/wallview/health"
for pgid in 9999990 9999991 9999992; do
	mkdir -p "$ROOT/proc/$pgid"
	echo "$pgid (ip) D 1 $pgid $pgid 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 100 0 0" > "$ROOT/proc/$pgid/stat"
	echo "probe$pgid $pgid" >> "$ROOT/run/wallview/health/stuck"
done
at 900
settle
expect_call "wallview-boot reboot --health 1 kernel stuck: 3 abandoned probes" 900
teardown

setup "dry run performs nothing"
rm -r "$ROOT/sys/class/net/wlan0"
for time in 400 580 880 1600; do
	echo "$time.00 0.00" > "$ROOT/proc/uptime"
	$TEST_SHELL "$HEALTH" tick --dry-run
done
settle
expect_no_call "S40wallview-network" 1600
expect_no_call "wallview-boot" 1600
grep -q "dry run: would run wallview-boot reboot --health 1" "$ROOT/run/wallview/health.log" || fail "dry run did not log the reboot"
teardown

setup "a returning router after an outage that began slow does not reset or reboot"
misc_write 2044 "WALLVIEW-PROVEN=$(identity)"
echo SCANNING > "$ROOT/stub/wpa_state"
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tHome\n' > "$ROOT/stub/scan"
at 1000
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tNeighbour\n' > "$ROOT/stub/scan"
at 1200
at 8500
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tHome\n' > "$ROOT/stub/scan"
at 8830
at 9130
settle
expect_no_call "S40wallview-network reset" 9130
expect_no_call "wallview-boot reboot" 9130
teardown

setup "a boot stall that clears before the floor does not reboot"
wifi_ok
rm "$ROOT/run/wallview/boot-complete"
at 600
touch "$ROOT/run/wallview/boot-complete"
at 700
at 930
settle
expect_no_call "wallview-boot reboot" 930
teardown

setup "failed storage is reported without a reboot"
wifi_ok
rm "$ROOT/run/wallview/storage-ready"
echo read > "$ROOT/run/wallview/storage-failed"
: > "$ROOT/proc/mounts"
at 100
at 599
logged "storage failed (read), running degraded" || fail "missing storage warning"
at 600
at 899
expect_no_call "wallview-boot reboot" 899
at 900
settle
expect_no_call "wallview-boot reboot" 900
teardown

setup "missing storage flags alone are not a reboot reason (rcK removes them at shutdown)"
wifi_ok
rm "$ROOT/run/wallview/storage-ready"
at 100
at 600
at 900
settle
expect_no_call "wallview-boot reboot" 900
expect_call "wallview-boot confirm" 900
teardown

setup "boot stall check waits while a young e2fsck runs"
wifi_ok
rm "$ROOT/run/wallview/boot-complete"
touch "$ROOT/stub/e2fsck"
mkdir -p "$ROOT/proc/4321"
echo "4321 (e2fsck) D 1 4321 4321 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 75000 0 0" > "$ROOT/proc/4321/stat"
at 600
at 900
settle
expect_no_call "wallview-boot reboot" 900
grep -q "boot stall check deferred" "$ROOT/run/wallview/health.log" || fail "deferral not logged"
rm "$ROOT/stub/e2fsck"
at 930
settle
expect_call "wallview-boot reboot --health 1 --reset-tries boot stalled" 930
teardown

setup "boot stall check does not wait for an e2fsck older than its limit"
wifi_ok
rm "$ROOT/run/wallview/boot-complete"
touch "$ROOT/stub/e2fsck"
mkdir -p "$ROOT/proc/4321"
echo "4321 (e2fsck) R 1 4321 4321 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 100 0 0" > "$ROOT/proc/4321/stat"
at 100
at 600
at 900
settle
expect_call "wallview-boot reboot --health 1 --reset-tries boot stalled" 900
grep -q "boot stall check deferred" "$ROOT/run/wallview/health.log" && fail "deferred for an old e2fsck"
teardown

setup "three stale kills within 30 min: the deferred display reboot is kept"
wifi_ok
misc_write 2045 "WALLVIEW-HEALTH=1"
echo "100 1" > "$ROOT/run/wallview/browser.alive"
time=1000
for pid in 9999981 9999982 9999983; do
	mkdir -p "$ROOT/proc/$pid"
	echo "$pid (wallview-browse) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 100 0 0" > "$ROOT/proc/$pid/stat"
	echo "$pid" > "$ROOT/stub/browser"
	at "$time"
	rm -r "$ROOT/proc/$pid"
	time=$((time + 100))
done
: > "$ROOT/stub/browser"
grep -q "display reboot deferred until uptime 2700 s" "$ROOT/run/wallview/health.log" || fail "kill limit not deferred"
at 1300
at 2699
expect_no_call "wallview-boot reboot" 2699
at 2700
settle
expect_call "wallview-boot reboot --health 2 --reset-tries wallview-browser killed 3 times" 2700
teardown

setup "hung task together with failed Wi-Fi reboots at the display floor"
echo SCANNING > "$ROOT/stub/wpa_state"
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tHome\n' > "$ROOT/stub/scan"
at 400
echo 1 > "$ROOT/proc/sys/kernel/hung_task_detect_count"
at 430
expect_no_call "wallview-boot reboot" 430
at 900
settle
expect_call "wallview-boot reboot --health 1 hung task" 900
teardown

setup "health-off deadline pauses network actions until it expires"
rm -r "$ROOT/sys/class/net/wlan0"
echo 1000 > "$ROOT/run/wallview/health-off"
at 400
at 580
at 880
expect_no_call "S40wallview-network" 880
at 1000
expect_call "S40wallview-network reset" 1000
teardown

setup "persistent off switch: log only"
rm -r "$ROOT/sys/class/net/wlan0"
touch "$ROOT/data/wallview/health-off"
at 400
at 580
at 8000
settle
expect_no_call "S40wallview-network" 8000
expect_no_call "wallview-boot reboot" 8000
[ -e "$ROOT/run/wallview/health-off-persistent" ] || fail "persistent switch not mirrored to /run"
teardown

setup "no network action within 5 min of a configuration change"
rm -r "$ROOT/sys/class/net/wlan0"
at 400
echo "network={ssid=1}" > "$ROOT/etc/wpa_supplicant.conf"
at 580
expect_no_call "S40wallview-network" 580
at 879
expect_no_call "S40wallview-network" 879
at 880
expect_call "S40wallview-network reset" 880
teardown

setup "associated without received packets for 5 min is the fast class"
touch "$ROOT/stub/address" "$ROOT/stub/gateway"
at 400
grep -q "Wi-Fi slow (gateway does not answer ARP, associated)" "$ROOT/run/wallview/health.log" || fail "silent gateway not slow"
at 700
grep -q "Wi-Fi fast (associated, nothing received for 300 s)" "$ROOT/run/wallview/health.log" || fail "rx stall not fast"
teardown

setup "A/B good slot: userspace-up once userspace is up, never wallview-boot confirm"
ab_slot good 0
echo 0x57565402 > "$ROOT/stub/os-reg7"
at 30
expect_no_call "wallview-state userspace-up" 30
at 70
expect_call "wallview-state userspace-up" 70
at 100
wifi_ok
at 200
at 300
[ "$(count_calls "wallview-state userspace-up")" = 1 ] || fail "userspace-up ran more than once"
expect_no_call "wallview-boot confirm" 300
expect_no_call "mark-good" 300
logged "boot counter reset" || fail "userspace-up not logged"
expect_call "devmem 0xff01021c 32 0" 300
logged "boot chain confirmed: OS_REG7 was 0x57565402, now 0" || fail "confirmation not logged"
teardown

setup "A/B good slot without the kiosk: no userspace-up"
ab_slot good 0
rm "$ROOT/run/wallview/boot-complete"
at 100
at 300
expect_no_call "userspace-up" 300
teardown

setup "A/B userspace-up refused: nothing to do, not retried"
ab_slot bad 0
echo 1 > "$ROOT/stub/state-rc-userspace-up"
at 70
at 100
[ "$(count_calls "wallview-state userspace-up")" = 1 ] || fail "refused userspace-up was retried"
logged "userspace-up refused, nothing to do" || fail "refusal not logged"
expect_no_call "wallview-boot confirm" 100
teardown

setup "A/B userspace-up I/O error: retried on the next tick"
ab_slot good 0
echo 3 > "$ROOT/stub/state-rc-userspace-up"
at 70
at 100
[ "$(count_calls "wallview-state userspace-up")" = 2 ] || fail "failed userspace-up not retried"
rm "$ROOT/stub/state-rc-userspace-up"
at 130
at 160
[ "$(count_calls "wallview-state userspace-up")" = 3 ] || fail "userspace-up not done once after the error"
teardown

setup "A/B unreadable status: neither userspace-up nor mark-good"
ab_slot trial 0
echo 1 > "$ROOT/stub/state-rc-status"
trial_ready
start_guard
alive_at 100
alive_at 200
alive_at 300
expect_no_call "userspace-up" 300
expect_no_call "mark-good" 300
expect_no_call "wallview-boot confirm" 300
teardown

setup "A/B trial with a storage failure cannot mark good"
ab_slot trial 0
trial_ready
start_guard
alive_at 90
echo fsck > "$ROOT/run/wallview/storage-failed"
alive_at 150
alive_at 240
expect_no_call "wallview-state mark-good" 240
logged "storage failed (fsck)" || fail "trial ignored storage failure"
teardown

setup "A/B trial: mark-good after 60 s of health, then SIGUSR1 to the guard"
ab_slot trial 0
echo 0x57564701 > "$ROOT/stub/os-reg7"
trial_ready
start_guard
alive_at 60
logged "trial: waiting for agent up for less than 60 s" || fail "young agent not reported"
alive_at 90
alive_at 120
expect_no_call "wallview-state mark-good" 120
alive_at 150
expect_call "wallview-state mark-good" 150
got_usr1 || fail "wallview-guard got no SIGUSR1"
alive_at 180
alive_at 210
[ "$(count_calls "wallview-state mark-good")" = 1 ] || fail "mark-good ran more than once"
expect_no_call "devmem 0xff01021c 32 0" 210
logged "OS_REG7 is 0x57564701, left as it is" || fail "guard evidence not logged"
expect_no_call "userspace-up" 210
expect_no_call "wallview-boot confirm" 210
teardown

setup "A/B trial: mark-good clears the boot chain try counter in OS_REG7"
ab_slot trial 0
echo 0x57565403 > "$ROOT/stub/os-reg7"
trial_ready
start_guard
alive_at 60
alive_at 90
alive_at 120
expect_no_call "devmem 0xff01021c 32 0" 120
alive_at 150
expect_call "wallview-state mark-good" 150
expect_call "devmem 0xff01021c 32 0" 150
logged "boot chain confirmed: OS_REG7 was 0x57565403, now 0" || fail "confirmation not logged"
[ "$(cat "$ROOT/stub/os-reg7")" = 0x00000000 ] || fail "OS_REG7 not cleared"
teardown

setup "A/B trial: a failed mark-good leaves the boot chain try counter"
ab_slot trial 0
echo 0x57565403 > "$ROOT/stub/os-reg7"
echo 1 > "$ROOT/stub/state-rc-mark-good"
trial_ready
start_guard
alive_at 60
alive_at 90
alive_at 120
alive_at 150
alive_at 180
expect_call "wallview-state mark-good" 180
expect_no_call "devmem 0xff01021c 32 0" 180
[ "$(cat "$ROOT/stub/os-reg7")" = 0x57565403 ] || fail "OS_REG7 changed without mark-good"
teardown

setup "A/B trial: mark-good with OS_REG7 at 0 writes nothing"
ab_slot trial 0
trial_ready
start_guard
alive_at 60
alive_at 90
alive_at 120
alive_at 150
alive_at 180
expect_call "wallview-state mark-good" 180
expect_call "devmem 0xff01021c 32$" 180
expect_no_call "devmem 0xff01021c 32 0" 180
logged "OS_REG7" && fail "OS_REG7 at 0 logged"
[ "$(cat "$ROOT/stub/os-reg7")" = 0x00000000 ] || fail "OS_REG7 changed"
teardown

setup "A/B trial: a failed OS_REG7 clear is logged and mark-good is not retried"
ab_slot trial 0
echo 0x57565403 > "$ROOT/stub/os-reg7"
touch "$ROOT/stub/devmem-write-fails"
trial_ready
start_guard
alive_at 60
alive_at 90
alive_at 120
alive_at 150
expect_call "wallview-state mark-good" 150
expect_call "devmem 0xff01021c 32 0" 150
logged "boot chain confirmation failed: OS_REG7 is 0x57565403" || fail "failed clear not logged"
[ -f "$ROOT/run/wallview/health/validated" ] || fail "not validated after a failed clear"
alive_at 180
alive_at 210
[ "$(count_calls "wallview-state mark-good")" = 1 ] || fail "mark-good ran more than once"
[ "$(count_calls "devmem 0xff01021c 32 0")" = 1 ] || fail "OS_REG7 clear retried"
[ "$(cat "$ROOT/stub/os-reg7")" = 0x57565403 ] || fail "OS_REG7 changed"
teardown

setup "A/B trial with the manual mark-good flag: only reported"
ab_slot trial 1
echo 0x57565401 > "$ROOT/stub/os-reg7"
trial_ready
start_guard
alive_at 100
alive_at 160
alive_at 220
alive_at 280
expect_no_call "mark-good" 280
expect_no_call "userspace-up" 280
logged "trial: health passed, waiting for manual mark-good" || fail "manual wait not reported"
[ "$(grep -c "waiting for manual mark-good" "$ROOT/run/wallview/health.log")" = 1 ] || fail "manual wait reported more than once"
[ -s "$ROOT/stub/usr1" ] && fail "guard signalled without mark-good"
expect_no_call "devmem 0xff01021c 32 0" 280
sed 's/^slot_a_status=trial/slot_a_status=good/' "$ROOT/stub/state-status" > "$ROOT/stub/state-status.new"
mv "$ROOT/stub/state-status.new" "$ROOT/stub/state-status"
alive_at 310
expect_call "wallview-state userspace-up" 310
expect_call "devmem 0xff01021c 32 0" 310
expect_no_call "wallview-state mark-good" 310
teardown

setup "A/B trial without wallview-guard: not marked good"
ab_slot trial 0
trial_ready
alive_at 100
alive_at 160
alive_at 220
expect_no_call "mark-good" 220
logged "no wallview-guard runs, not marking good" || fail "missing guard not reported"
teardown

setup "A/B trial with Wi-Fi configured but down: not marked good"
ab_slot trial 0
trial_ready
rm "$ROOT/stub/address"
start_guard
alive_at 100
alive_at 200
alive_at 300
alive_at 400
expect_no_call "mark-good" 400
logged "trial: waiting for Wi-Fi slow" || fail "Wi-Fi wait not reported"
teardown

setup "A/B trial with a stale browser heartbeat: not marked good"
ab_slot trial 0
trial_ready
start_guard
echo "50 $BROWSER" > "$ROOT/run/wallview/browser.alive"
at 100
at 160
at 220
expect_no_call "mark-good" 220
logged "browser not up" || fail "stale browser not reported"
teardown

setup "A/B trial without Wi-Fi configuration: marked good"
ab_slot trial 0
trial_ready
rm "$ROOT/etc/wpa_supplicant.conf"
start_guard
alive_at 100
alive_at 160
expect_call "wallview-state mark-good" 160
got_usr1 || fail "wallview-guard got no SIGUSR1"
teardown

setup "A/B trial without Wi-Fi configuration because the settings storage failed: not marked good"
ab_slot trial 0
trial_ready
rm "$ROOT/etc/wpa_supplicant.conf"
rm "$ROOT/run/wallview/storage-ready"
echo read > "$ROOT/run/wallview/storage-failed"
: > "$ROOT/proc/mounts"
start_guard
alive_at 100
alive_at 160
alive_at 220
alive_at 400
expect_no_call "mark-good" 400
expect_no_call "userspace-up" 400
logged "trial: waiting for storage failed (read)" || fail "storage failure not reported"
teardown

setup "A/B trial without Wi-Fi configuration and without storage-ready: not marked good"
ab_slot trial 0
trial_ready
rm "$ROOT/etc/wpa_supplicant.conf"
rm "$ROOT/run/wallview/storage-ready"
start_guard
alive_at 100
alive_at 160
alive_at 220
expect_no_call "mark-good" 220
logged "trial: waiting for storage not ready" || fail "missing storage-ready not reported"
teardown

setup "A/B trial with /data mounted read only: not marked good"
ab_slot trial 0
trial_ready
echo "/dev/loop1 /data ext4 ro 0 0" > "$ROOT/proc/mounts"
start_guard
alive_at 100
alive_at 160
alive_at 220
expect_no_call "mark-good" 220
logged "trial: waiting for /data not mounted read-write" || fail "read-only /data not reported"
teardown

setup "A/B trial that cannot write to /data: not marked good"
ab_slot trial 0
trial_ready
touch "$ROOT/stub/full"
start_guard
alive_at 100
alive_at 160
alive_at 220
expect_no_call "mark-good" 220
logged "trial: waiting for /data not readable and writable" || fail "unwritable /data not reported"
teardown

setup "A/B trial whose Wi-Fi configuration cannot be read: not marked good"
ab_slot trial 0
trial_ready
rm "$ROOT/etc/wpa_supplicant.conf"
mkdir "$ROOT/data/wallview/wpa_supplicant.conf"
start_guard
alive_at 100
alive_at 160
alive_at 220
expect_no_call "mark-good" 220
logged "trial: waiting for /data not readable and writable" || fail "unreadable configuration not reported"
teardown

setup "A/B trial: /data going read only during the interval restarts it"
ab_slot trial 0
trial_ready
rm "$ROOT/etc/wpa_supplicant.conf"
start_guard
alive_at 100
echo "/dev/loop1 /data ext4 ro 0 0" > "$ROOT/proc/mounts"
alive_at 130
alive_at 160
echo "/dev/loop1 /data ext4 rw 0 0" > "$ROOT/proc/mounts"
alive_at 190
alive_at 220
expect_no_call "mark-good" 220
alive_at 250
expect_call "wallview-state mark-good" 250
teardown

setup "A/B trial: storage failing during the interval restarts it"
ab_slot trial 0
trial_ready
rm "$ROOT/etc/wpa_supplicant.conf"
start_guard
alive_at 100
echo read > "$ROOT/run/wallview/storage-failed"
alive_at 130
alive_at 160
expect_no_call "mark-good" 160
rm "$ROOT/run/wallview/storage-failed"
alive_at 190
alive_at 220
expect_no_call "mark-good" 220
alive_at 250
expect_call "wallview-state mark-good" 250
teardown

for fault in missing replaced full; do
	setup "A/B trial resets the healthy interval after stale readiness ($fault)"
	ab_slot trial 0
	trial_ready
	start_guard
	alive_at 100
	case $fault in
	missing) : > "$ROOT/proc/mounts" ;;
	replaced) echo "/dev/loop2 /data ext4 rw 0 0" > "$ROOT/proc/mounts" ;;
	full) touch "$ROOT/stub/full" ;;
	esac
	alive_at 130
	alive_at 160
	expect_no_call "mark-good" 160
	echo "/dev/loop1 /data ext4 rw 0 0" > "$ROOT/proc/mounts"
	rm -f "$ROOT/stub/full"
	alive_at 190
	alive_at 220
	expect_no_call "mark-good" 220
	alive_at 250
	expect_call "wallview-state mark-good" 250
	teardown
done

setup "a late read-only Chromium profile blocks promotion"
ab_slot trial 0
chromium_ready
start_guard
kiosk_at 90
sed -i 's|/userdata ext4 rw|/userdata ext4 ro|' "$ROOT/proc/mounts"
kiosk_at 120
kiosk_at 150
expect_no_call "mark-good" 150
logged "Chromium profile unavailable" || fail "stale userdata-ready accepted"
teardown

setup "Chromium A/B trial: mark-good after 60 s with a running, loaded, GPU-composited kiosk"
ab_slot trial 0
chromium_ready
start_guard
kiosk_at 60
kiosk_at 90
kiosk_at 120
expect_no_call "wallview-state mark-good" 120
kiosk_at 150
expect_call "wallview-state mark-good" 150
got_usr1 || fail "wallview-guard got no SIGUSR1"
logged "killing" && fail "killed a healthy Chromium kiosk"
teardown

setup "Chromium A/B trial: a running wallview-browser and its heartbeat do not count"
ab_slot trial 0
chromium_ready
start_guard
echo "$BROWSER" > "$ROOT/stub/browser"
fake_process "$BROWSER" wallview-browse 3000
echo "60 $BROWSER" > "$ROOT/run/wallview/browser.alive"
at 60
at 90
at 120
at 150
at 180
expect_no_call "wallview-state mark-good" 180
logged "trial: waiting for browser not up" || fail "a heartbeat from another pid passed for Chromium"
teardown

for case in "software compositing:running dashboard 1 software:compositing software" \
	"unknown compositing:running dashboard 1 unknown:compositing unknown" \
	"held:held starting 0 unknown:state held" \
	"frozen:frozen dashboard 1 hardware:state frozen" \
	"page not loaded:running dashboard 0 hardware:page not loaded" \
	"error page:running error 1 hardware:page error" \
	"starting page:running starting 1 hardware:page starting" \
	"foreign or non-http page:running other 1 hardware:page other" \
	"stopped browser:stopped starting 0 unknown:state stopped"; do
	name=${case%%:*}
	rest=${case#*:}
	fields=${rest%%:*}
	why=${rest#*:}
	setup "Chromium A/B trial with $name: not marked good, kiosk left alone"
	ab_slot trial 0
	chromium_ready
	kiosk_status $fields
	start_guard
	kiosk_at 60
	kiosk_at 120
	kiosk_at 180
	kiosk_at 240
	expect_no_call "wallview-state mark-good" 240
	logged "trial: waiting for Chromium not ready: $why" || fail "reason '$why' not reported"
	logged "killing" && fail "killed a Chromium kiosk with a fresh heartbeat"
	teardown
done

ha_probe() {
	printf 'time %s\nresult %s\n' "$1" "$2" > "$ROOT/run/wallview/ha-probe"
}

for result in unreachable certificate; do
	setup "Chromium A/B trial on an error page while the agent's probe says $result: marked good"
	ab_slot trial 0
	chromium_ready
	kiosk_status running error 1 hardware
	start_guard
	for t in 60 90 120; do
		ha_probe $((t - 34)) "$result"
		kiosk_at "$t"
	done
	expect_no_call "wallview-state mark-good" 120
	ha_probe 150 "$result"
	kiosk_at 150
	expect_call "wallview-state mark-good" 150
	logged "trial: health passed (error page, Home Assistant probe: $result), marking slot A good" || fail "probe result not named"
	teardown
done

for case in "stale probe:-35:unreachable" "probe from the future:31:unreachable" "unknown result:0:answered" "no result:0:"; do
	name=${case%%:*}
	rest=${case#*:}
	offset=${rest%%:*}
	result=${rest#*:}
	setup "Chromium A/B trial on an error page with a $name: not marked good"
	ab_slot trial 0
	chromium_ready
	kiosk_status running error 1 hardware
	start_guard
	for t in 60 90 120 150 180; do
		ha_probe $((t + offset)) "$result"
		kiosk_at "$t"
	done
	expect_no_call "wallview-state mark-good" 180
	logged "trial: waiting for Chromium not ready: page error" || fail "error page passed with a $name"
	teardown
done

setup "Chromium A/B trial on an error page with a malformed probe time: not marked good"
ab_slot trial 0
chromium_ready
kiosk_status running error 1 hardware
start_guard
for t in 60 90 120 150 180; do
	ha_probe "1e3" unreachable
	kiosk_at "$t"
done
expect_no_call "wallview-state mark-good" 180
teardown

setup "Chromium A/B trial: a fresh probe does not excuse a page that is not an error"
ab_slot trial 0
chromium_ready
kiosk_status running other 1 hardware
start_guard
for t in 60 90 120 150 180; do
	ha_probe "$t" unreachable
	kiosk_at "$t"
done
expect_no_call "wallview-state mark-good" 180
logged "trial: waiting for Chromium not ready: page other" || fail "probe excused a foreign page"
teardown

setup "Chromium A/B trial with an old kiosk status: not marked good"
ab_slot trial 0
chromium_ready
kiosk_status running dashboard 1 hardware 10
start_guard
kiosk_at 100
kiosk_at 160
kiosk_at 220
expect_no_call "wallview-state mark-good" 220
logged "Chromium not ready: no fresh kiosk status" || fail "old status not reported"
teardown

setup "Chromium A/B trial: a software fallback resets the 60 s"
ab_slot trial 0
chromium_ready
start_guard
kiosk_at 60
kiosk_at 90
kiosk_status running dashboard 1 software
kiosk_at 120
kiosk_status running dashboard 1 hardware
kiosk_at 150
kiosk_at 180
expect_no_call "wallview-state mark-good" 180
kiosk_at 210
expect_call "wallview-state mark-good" 210
teardown

setup "Chromium: stale heartbeat kills wallview-kiosk after 180 s"
wifi_ok
echo "$SUPERVISOR" > "$ROOT/run/wallview/kiosk.pid"
fake_process "$SUPERVISOR" wallview-kiosk 10000
echo "100 $SUPERVISOR" > "$ROOT/run/wallview/browser.alive"
at 200
at 280
logged "killing" && fail "killed Chromium within its 180 s"
at 290
logged "killing wallview-kiosk $SUPERVISOR: heartbeat stale" || fail "stale Chromium kiosk not killed"
at 330
logged "kernel stuck: wallview-kiosk $SUPERVISOR survived SIGKILL" || fail "survivor not detected"
teardown

setup "Chromium A/B trial without a kiosk status: not marked good"
ab_slot trial 0
chromium_ready
start_guard
echo "100 $SUPERVISOR" > "$ROOT/run/wallview/browser.alive"
at 100
echo "160 $SUPERVISOR" > "$ROOT/run/wallview/browser.alive"
at 160
echo "220 $SUPERVISOR" > "$ROOT/run/wallview/browser.alive"
at 220
expect_no_call "wallview-state mark-good" 220
logged "Chromium not ready: no fresh kiosk status" || fail "missing status not reported"
teardown

setup "Chromium: a kiosk without a heartbeat file is left alone"
wifi_ok
echo "$SUPERVISOR" > "$ROOT/run/wallview/kiosk.pid"
fake_process "$SUPERVISOR" wallview-kiosk 100
at 1000
at 2000
logged "killing" && fail "killed a kiosk that never wrote a heartbeat"
teardown

setup "Chromium: three silent supervisors reach the kill limit"
wifi_ok
for pid in 9999981 9999982 9999983; do
	echo "$pid" > "$ROOT/run/wallview/kiosk.pid"
	fake_process "$pid" wallview-kiosk 100
done
t=1000
for pid in 9999981 9999982 9999983; do
	echo "$pid" > "$ROOT/run/wallview/kiosk.pid"
	echo "$t $pid" > "$ROOT/run/wallview/browser.alive"
	t=$((t + 200))
	at "$t"
	logged "killing wallview-kiosk $pid: heartbeat stale" || fail "silent supervisor $pid not killed"
	rm -r "$ROOT/proc/$pid"
done
logged "wallview-kiosk killed 3 times within 1800 s" || fail "kill limit not reached"
teardown

setup "Chromium: a kiosk.pid without a process falls back to pidof"
wifi_ok
echo "$SUPERVISOR" > "$ROOT/run/wallview/kiosk.pid"
echo "$BROWSER" > "$ROOT/stub/browser"
fake_process "$BROWSER" wallview-browse 10000
echo "190 $BROWSER" > "$ROOT/run/wallview/browser.alive"
at 300
logged "killing wallview-browser $BROWSER: heartbeat stale" || fail "WebKit not judged when kiosk.pid is dead"
teardown

setup "Chromium: DRM commit timeouts kill wallview-kiosk"
wifi_ok
echo "$SUPERVISOR" > "$ROOT/run/wallview/kiosk.pid"
fake_process "$SUPERVISOR" wallview-kiosk 100
: > "$ROOT/stub/dmesg"
at 1000
printf 'flip_done timed out\nflip_done timed out\nflip_done timed out\n' > "$ROOT/stub/dmesg"
at 1030
logged "killing wallview-kiosk $SUPERVISOR: DRM commit timeouts" || fail "kiosk not killed on DRM timeouts"
teardown

setup "A/B trial on WebKit while a dev image is configured for Chromium: not marked good"
ab_slot trial 0
trial_ready
echo chromium > "$ROOT/data/wallview/browser"
echo WALLVIEW_VARIANT=dev > "$ROOT/etc/os-release"
start_guard
alive_at 60
alive_at 90
alive_at 120
alive_at 150
alive_at 180
expect_no_call "wallview-state mark-good" 180
logged "trial: waiting for Chromium configured, but WebKit runs" || fail "WebKit fallback on a Chromium trial not reported"
teardown

setup "A/B trial on WebKit in a release image with a leftover chromium setting: marked good"
ab_slot trial 0
trial_ready
echo chromium > "$ROOT/data/wallview/browser"
echo WALLVIEW_VARIANT=release > "$ROOT/etc/os-release"
start_guard
alive_at 60
alive_at 90
alive_at 120
alive_at 150
expect_call "wallview-state mark-good" 150
teardown

webkit_fallback() {
	ab_slot trial 0
	trial_ready
	echo chromium > "$ROOT/data/wallview/browser"
	echo WALLVIEW_VARIANT=dev > "$ROOT/etc/os-release"
	printf '%s' "$1" > "$ROOT/run/wallview/kiosk-webkit"
	start_guard
}

webkit_trial() {
	alive_at 60
	alive_at 90
	alive_at 120
	alive_at 150
}

setup "A/B trial on WebKit for this boot because userdata was not ready, S08 still checking: marked good"
webkit_fallback "userdata
"
echo 4400 > "$ROOT/run/wallview/userdata.pid"
fake_process 4400 sh 1000
webkit_trial
expect_call "wallview-state mark-good" 150
logged "trial: health passed (WebKit for this boot: userdata), marking slot A good" || fail "accepted reason not named"
teardown

setup "A/B trial on WebKit because of userdata, userdata-failed: marked good"
webkit_fallback "userdata
"
touch -t 202601010005.00 "$ROOT/run/wallview/kiosk-webkit"
touch -t 202601010000.00 "$ROOT/run/wallview/userdata-ready"
echo format > "$ROOT/run/wallview/userdata-failed"
webkit_trial
expect_call "wallview-state mark-good" 150
teardown

for reason in mountpoint partition mount foreign restart unknown; do
	setup "A/B trial on WebKit because of userdata, userdata-failed for $reason: not marked good"
	webkit_fallback "userdata
"
	echo "$reason" > "$ROOT/run/wallview/userdata-failed"
	webkit_trial
	alive_at 180
	expect_no_call "wallview-state mark-good" 180
	logged "trial: waiting for Chromium configured, but WebKit runs for this boot: userdata" || fail "userdata-failed $reason accepted"
	teardown
done

setup "A/B trial on WebKit because of userdata, no marker and no S08 check: not marked good"
webkit_fallback "userdata
"
webkit_trial
alive_at 180
expect_no_call "wallview-state mark-good" 180
teardown

setup "A/B trial on WebKit because of userdata, no marker and a stale S08 pidfile: not marked good"
webkit_fallback "userdata
"
echo 4400 > "$ROOT/run/wallview/userdata.pid"
webkit_trial
alive_at 180
expect_no_call "wallview-state mark-good" 180
teardown

setup "A/B trial on WebKit because of userdata, no marker and the pidfile names another process: not marked good"
webkit_fallback "userdata
"
echo 4400 > "$ROOT/run/wallview/userdata.pid"
fake_process 4400 wallview-agent 1000
webkit_trial
alive_at 180
expect_no_call "wallview-state mark-good" 180
teardown

setup "A/B trial on WebKit because of userdata, userdata ready after the fallback: marked good"
webkit_fallback "userdata
"
touch -t 202601010000.00 "$ROOT/run/wallview/kiosk-webkit"
touch -t 202601010005.00 "$ROOT/run/wallview/userdata-ready"
webkit_trial
expect_call "wallview-state mark-good" 150
teardown

setup "A/B trial on WebKit because of userdata, userdata ready in the fallback's second: marked good"
webkit_fallback "userdata
"
touch -t 202601010000.00 "$ROOT/run/wallview/kiosk-webkit" "$ROOT/run/wallview/userdata-ready"
webkit_trial
expect_call "wallview-state mark-good" 150
teardown

setup "A/B trial on WebKit because of userdata, userdata ready before the fallback: not marked good"
webkit_fallback "userdata
"
touch -t 202601010000.00 "$ROOT/run/wallview/userdata-ready"
touch -t 202601010000.01 "$ROOT/run/wallview/kiosk-webkit"
webkit_trial
alive_at 180
expect_no_call "wallview-state mark-good" 180
logged "trial: waiting for Chromium configured, but WebKit runs for this boot: userdata" || fail "refused userdata reason not reported"
teardown

setup "A/B trial on WebKit for this boot because of a broken development override: marked good"
webkit_fallback "override
"
webkit_trial
expect_call "wallview-state mark-good" 150
logged "trial: health passed (WebKit for this boot: override), marking slot A good" || fail "accepted reason not named"
teardown

for reason in tree profile display failing other; do
	setup "A/B trial on WebKit for this boot because of $reason: not marked good"
	webkit_fallback "$reason
"
	webkit_trial
	alive_at 180
	expect_no_call "wallview-state mark-good" 180
	logged "trial: waiting for Chromium configured, but WebKit runs for this boot: $reason" || fail "reason $reason not reported"
	teardown
done

setup "A/B trial on WebKit with an empty kiosk-webkit: not marked good"
webkit_fallback ""
webkit_trial
alive_at 180
expect_no_call "wallview-state mark-good" 180
logged "trial: waiting for Chromium configured, but WebKit runs$" || fail "empty reason not reported"
teardown

setup "a stale kiosk.pid of another process falls back to wallview-browser"
ab_slot trial 0
trial_ready
echo "$SUPERVISOR" > "$ROOT/run/wallview/kiosk.pid"
fake_process "$SUPERVISOR" sh 3000
start_guard
alive_at 60
alive_at 90
alive_at 120
alive_at 150
expect_call "wallview-state mark-good" 150
teardown

setup "A/B trial: failed mark-good is retried, the guard is signalled only after success"
ab_slot trial 0
trial_ready
start_guard
echo 1 > "$ROOT/stub/state-rc-mark-good"
alive_at 100
alive_at 160
expect_call "wallview-state mark-good" 160
sleep 1
[ -s "$ROOT/stub/usr1" ] && fail "guard signalled after a failed mark-good"
rm "$ROOT/stub/state-rc-mark-good"
alive_at 190
[ "$(count_calls "wallview-state mark-good")" = 2 ] || fail "failed mark-good not retried"
got_usr1 || fail "wallview-guard got no SIGUSR1"
teardown

setup "A/B trial with a pending display reboot: not marked good"
ab_slot trial 0
trial_ready
start_guard
mkdir -p "$ROOT/run/wallview/health"
echo "wallview-browser killed 3 times" > "$ROOT/run/wallview/health/display_pending"
echo 90 > "$ROOT/run/wallview/health/display_seen"
alive_at 100
alive_at 160
alive_at 220
expect_no_call "mark-good" 220
logged "trial: waiting for display: wallview-browser killed 3 times" || fail "pending display reboot not reported"
teardown

setup "A/B userspace-up refused on a good slot: retried"
ab_slot good 0
echo 1 > "$ROOT/stub/state-rc-userspace-up"
at 70
at 100
[ "$(count_calls "wallview-state userspace-up")" = 2 ] || fail "userspace-up refused on a good slot not retried"
teardown

setup "A/B slot B: the booted slot's status is used"
ab_slot trial 0
echo "wallview.slot=primary rauc.slot=B" > "$ROOT/proc/cmdline"
printf 'booted=B\nrecord=valid\nmanual_good=0\nslot_a_status=trial\nslot_b_status=good\ntries=1\n' > "$ROOT/stub/state-status"
trial_ready
start_guard
alive_at 70
alive_at 100
alive_at 160
alive_at 220
expect_call "wallview-state userspace-up" 70
expect_no_call "mark-good" 220
teardown

setup "A/B proven slot: supervisor reboot without --reset-tries"
ab_slot good 0
misc_write 2044 "WALLVIEW-PROVEN=$(identity)"
rm -r "$ROOT/sys/class/net/wlan0"
at 400
at 580
at 880
at 1500
at 1600
settle
expect_call "wallview-boot reboot --health 1 Wi-Fi fast" 1600
expect_no_call "--reset-tries" 1600
expect_no_call "wallview-boot confirm" 1600
teardown

setup "A/B wallview.test=1: no state tool calls"
ab_slot trial 0
echo "wallview.slot=primary rauc.slot=A wallview.test=1" > "$ROOT/proc/cmdline"
trial_ready
start_guard
alive_at 100
alive_at 200
alive_at 300
expect_no_call "wallview-state" 300
teardown

deadman_setup() {
	stub sleep <<EOF
#!/bin/sh
case "\$1" in 60 | 120) ;; *) exit 0 ;; esac
[ "\$1" = 120 ] && [ -s "$ROOT/stub/late-feeder" ] && echo wallview-guard > "$ROOT/proc/\$(cat "$ROOT/stub/late-feeder")/comm"
count=\$(cat "$ROOT/stub/sleeps" 2>/dev/null || echo 0)
count=\$((count + 1))
echo "\$count" > "$ROOT/stub/sleeps"
read -r up rest < "$ROOT/proc/uptime"
echo "\$((\${up%%.*} + \$1)).00 0.00" > "$ROOT/proc/uptime"
[ "\$count" -ge 5 ] && kill \$PPID
exit 0
EOF
	mkdir -p "$ROOT/run/wallview/health" "$ROOT/proc/9999970"
	echo "9999970 (wallview-healt) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5000 0 0" > "$ROOT/proc/9999970/stat"
	echo 0 > "$ROOT/run/wallview/health/n"
	echo 100 > "$ROOT/run/wallview/health/tick"
	: > "$ROOT/proc/sysrq-trigger"
	echo "1000.00 0.00" > "$ROOT/proc/uptime"
}

setup "deadman reboots a stalled supervisor on the second pass, then forces it"
deadman_setup
echo "9999970 50" > "$ROOT/run/wallview/health/run"
$TEST_SHELL "$HEALTH" deadman 2>/dev/null
settle
expect_call "wallview-boot reboot --health 1 health supervisor stalled" deadman
grep -q "^b" "$ROOT/proc/sysrq-trigger" || fail "fallback sysrq not triggered"
grep -q "supervisor stalled, tick is 960 s old" "$ROOT/run/wallview/health.log" || fail "first pass did not only log"
teardown

setup "deadman kills every watchdog feeder before forcing the reboot"
deadman_setup
echo "9999970 50" > "$ROOT/run/wallview/health/run"
start_feeder watchdog
daemon=$FEEDER_PID
start_feeder wallview-guard
guard=$FEEDER_PID
start_feeder wallview-guard
leader=$FEEDER_PID
sed -i "s/ S / Z /" "$ROOT/proc/$leader/stat"
mkdir -p "$ROOT/proc/$leader/task/1" "$ROOT/proc/$leader/task/2"
start_feeder watchdog
zombie=$FEEDER_PID
sed -i "s/ S / Z /" "$ROOT/proc/$zombie/stat"
start_feeder watchdogd
other=$FEEDER_PID
start_feeder wallview-guard
late=$FEEDER_PID
rm "$ROOT/proc/$late/comm"
echo "$late" > "$ROOT/stub/late-feeder"
$TEST_SHELL "$HEALTH" deadman 2>/dev/null
settle
grep -q "deadman started (watchdog feeders: .*watchdog $daemon" "$ROOT/run/wallview/health.log" || fail "start line does not name the daemon"
grep -q "deadman started (watchdog feeders: .*wallview-guard $guard" "$ROOT/run/wallview/health.log" || fail "start line does not name the guard"
grep -q "killing watchdog feeders (.*wallview-guard $guard" "$ROOT/run/wallview/health.log" || fail "fallback does not name the guard"
running "$daemon" && fail "the watchdog daemon is still running"
running "$guard" && fail "the guard is still running"
running "$leader" && fail "a zombie leader with live threads is still running"
running "$zombie" || fail "a zombie feeder was killed"
running "$other" || fail "a process named watchdogd was killed"
running "$late" && fail "a guard that started after the deadman is still running"
grep "deadman started" "$ROOT/run/wallview/health.log" | grep -q "wallview-guard $late" && fail "the start line names a guard that was not there yet"
grep -q "^b" "$ROOT/proc/sysrq-trigger" || fail "fallback sysrq not triggered"
expect_no_call "pidof watchdog" deadman
teardown

setup "deadman without a feeder still forces the reboot"
deadman_setup
echo "9999970 50" > "$ROOT/run/wallview/health/run"
$TEST_SHELL "$HEALTH" deadman 2>/dev/null
settle
grep -q "deadman started (watchdog feeders: none found)" "$ROOT/run/wallview/health.log" || fail "start line without feeders"
grep -q "killing watchdog feeders (none found) and forcing it" "$ROOT/run/wallview/health.log" || fail "fallback line without feeders"
grep -q "^b" "$ROOT/proc/sysrq-trigger" || fail "fallback sysrq not triggered"
teardown

setup "deadman on an A/B proven slot: no --reset-tries"
deadman_setup
echo "wallview.slot=primary rauc.slot=A" > "$ROOT/proc/cmdline"
echo 1 > "$ROOT/run/wallview/health/proven"
echo "9999970 50" > "$ROOT/run/wallview/health/run"
$TEST_SHELL "$HEALTH" deadman 2>/dev/null
settle
expect_call "wallview-boot reboot --health 1 health supervisor stalled" deadman
expect_no_call "--reset-tries" deadman
teardown

setup "deadman on a legacy proven slot keeps --reset-tries"
deadman_setup
echo 1 > "$ROOT/run/wallview/health/proven"
echo "9999970 50" > "$ROOT/run/wallview/health/run"
$TEST_SHELL "$HEALTH" deadman 2>/dev/null
settle
expect_call "wallview-boot reboot --health 1 --reset-tries health supervisor stalled" deadman
teardown

setup "deadman leaves a restarted supervisor alone"
deadman_setup
echo "9999970 900" > "$ROOT/run/wallview/health/run"
$TEST_SHELL "$HEALTH" deadman 2>/dev/null
settle
expect_no_call "wallview-boot reboot" deadman
teardown

if [ "$FAILED" -eq 0 ]; then
	echo "all health tests passed"
else
	echo "$FAILED health test checks failed"
	exit 1
fi
