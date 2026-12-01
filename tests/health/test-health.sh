#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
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
[ "\$1" = wallview-browser ] && [ -e "$ROOT/stub/browser" ] && { echo $BROWSER; exit 0; }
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
	if [ -n "${TEST_KEEP:-}" ]; then
		echo "kept $ROOT"
	else
		rm -rf "$ROOT"
	fi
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
expect_call "wallview-boot reboot --health 1 --reset-tries Wi-Fi ap-missing" 43600
teardown

setup "own network visible but no association is the slow class"
echo SCANNING > "$ROOT/stub/wpa_state"
printf 'aa:bb:cc:dd:ee:ff\t2412\t-50\t[ESS]\tHome\n' > "$ROOT/stub/scan"
at 400
at 2000
at 3100
expect_call "S40wallview-network reset" 3100
at 3200
settle
expect_call "wallview-boot reboot --health 1 Wi-Fi slow" 3200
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
touch "$ROOT/stub/browser"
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
touch "$ROOT/stub/browser"
mkdir -p "$ROOT/proc/$BROWSER"
echo "$BROWSER (wallview-browse) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 100 0 0" > "$ROOT/proc/$BROWSER/stat"
at 1000
at 2000
grep -q "killing" "$ROOT/run/wallview/health.log" && fail "killed a browser that never wrote a heartbeat"
teardown

setup "DRM commit timeouts: browser killed, then reboot when they continue"
wifi_ok
touch "$ROOT/stub/browser"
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

setup "wallview.health=off: no proven marker, no counter reset"
wifi_ok
echo "wallview.slot=primary wallview.health=off" > "$ROOT/proc/cmdline"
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
at 11199
expect_no_call "wallview-boot reboot" 11199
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

if [ "$FAILED" -eq 0 ]; then
	echo "all health tests passed"
else
	echo "$FAILED health test checks failed"
	exit 1
fi
