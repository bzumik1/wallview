#!/bin/sh
set -u

usage() {
	echo "usage: $0 root@PANEL 'LOCK OWNER TEXT' [watchdog|soft-first|reboot]" >&2
	exit 2
}

[ $# -eq 2 ] || [ $# -eq 3 ] || usage

panel=$1
owner=$2
mode=${3:-watchdog}
case "$mode" in
watchdog | soft-first | reboot) ;;
*) usage ;;
esac
repo=$(cd "$(dirname "$0")/../.." && pwd)
reg=0xff01021c
marker=0x5756A5C3

fail() {
	echo "STOP: $*" >&2
	exit 1
}

on_panel() {
	ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
		-o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o IPQoS=none "$panel" "$1"
}

regs() {
	on_panel "for a in 0xff010200 0xff01021c 0xff010220 0xff010224 0xff010228 0xff01022c 0xff2b00c0 0xff2b00b4; do printf '%s=%s ' \$a \$(devmem \$a 32); done; echo"
}

status=$("$repo/tools/panel-lock.sh" "$panel" status) || fail "cannot read the panel lock"
case "$status" in
*"held by: $owner since"*) ;;
*) fail "panel lock is not held by \"$owner\": $status" ;;
esac

state=$(on_panel 'wallview-state status 2>/dev/null')
printf '%s\n' "$state" | grep -qx 'tries=0' || fail "tries is not 0"
[ "$(on_panel "devmem $reg 32")" = 0x00000000 ] || fail "$reg is not 0 before the test"
[ "$(on_panel 'pidof wallview-guard | wc -w')" = 1 ] || fail "not exactly one wallview-guard"

boot_id=$(on_panel 'cat /proc/sys/kernel/random/boot_id') || fail "cannot read boot_id"
echo "before: $(regs)"
on_panel "devmem $reg 32 $marker"
[ "$(on_panel "devmem $reg 32")" = "$marker" ] || { on_panel "devmem $reg 32 0"; fail "marker did not read back; cleared"; }
echo "marker set: $(regs)"
if [ "$mode" = soft-first ]; then
	echo "CRU first global soft reset at $(date -u +%H:%M:%S) UTC"
	on_panel 'sync; devmem 0xff2b00b8 32 0xfdb9'
elif [ "$mode" = reboot ]; then
	echo "reboot at $(date -u +%H:%M:%S) UTC"
	on_panel 'sync; reboot'
else
	echo "killing the watchdog feeder at $(date -u +%H:%M:%S) UTC"
	on_panel 'sync; kill -9 $(pidof wallview-guard)'
fi

deadline=$(($(date +%s) + 360))
sleep 45
until on_panel true 2>/dev/null; do
	[ "$(date +%s)" -lt "$deadline" ] || fail "Linux not back on SSH within 6 minutes; power-cycle switch.zasuvka, then the manual checks of M3 (result inconclusive)"
	sleep 5
done
echo "Linux back at $(date -u +%H:%M:%S) UTC"
if [ "$(on_panel 'cat /proc/sys/kernel/random/boot_id')" = "$boot_id" ]; then
	on_panel "devmem $reg 32 0"
	[ "$(on_panel "devmem $reg 32")" = 0x00000000 ] || fail "same boot_id: no reset happened; $reg NOT cleared, clear it by hand"
	fail "same boot_id: no reset happened; $reg cleared"
fi
"$repo/tools/panel-lock.sh" "$panel" acquire "$owner" >/dev/null || fail "could not retake the lock; $reg left as it is"
after=$(regs)
echo "after: $after"
case "$after" in
*"0xff01021c=$marker "*) echo "RESULT: the marker survived the $mode reset (kept)" ;;
*"0xff01021c=0x00000000 "*) echo "RESULT: the register was cleared (cleared)" ;;
*) echo "RESULT: the register holds another value (inconclusive)" ;;
esac
on_panel "devmem $reg 32 0"
[ "$(on_panel "devmem $reg 32")" = 0x00000000 ] || fail "$reg not cleared; clear it by hand"
echo "cleared: $reg is 0"

state=$(on_panel 'wallview-state status 2>/dev/null')
booted=$(printf '%s\n' "$state" | sed -n 's/^booted=//p' | tr AB ab)
primary=$(printf '%s\n' "$state" | sed -n 's/^primary=//p' | tr AB ab)
[ -n "$booted" ] && [ "$booted" = "$primary" ] || fail "booted slot '$booted' is not the primary slot '$primary'; lock kept"
printf '%s\n' "$state" | grep -qx "slot_${booted}_status=good" || fail "slot $booted is not good; lock kept"
echo "slot $booted booted, primary and good"
"$repo/tools/panel-lock.sh" "$panel" release "$owner" >/dev/null || fail "could not release the lock"
echo "lock released; waiting for tries=0"
deadline=$(($(date +%s) + 600))
until on_panel 'wallview-state status 2>/dev/null' 2>/dev/null | grep -qx 'tries=0'; do
	[ "$(date +%s)" -lt "$deadline" ] || fail "tries not back to 0 within 10 minutes after the lock release"
	sleep 20
done
echo "tries=0: post Done"
