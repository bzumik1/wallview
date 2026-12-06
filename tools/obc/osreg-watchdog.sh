#!/bin/sh
set -u

usage() {
	echo "usage: $0 root@PANEL 'LOCK OWNER TEXT' [watchdog|watchdog-first|reboot]" >&2
	exit 2
}

[ $# -eq 2 ] || [ $# -eq 3 ] || usage

panel=$1
owner=$2
mode=${3:-watchdog}
case "$mode" in
watchdog | watchdog-first | reboot) ;;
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
if [ "$mode" = watchdog-first ]; then
	con=$(on_panel 'devmem 0xff2b00c0 32') || { on_panel "devmem $reg 32 0"; fail "cannot read CRU_GLB_RST_CON; marker cleared"; }
	[ $((con & 3)) = 1 ] || { on_panel "devmem $reg 32 0"; fail "CRU_GLB_RST_CON is $con, expected bits 1:0 = 1; marker cleared"; }
	on_panel "devmem 0xff2b00c0 32 $((con | 2))"
	[ $(($(on_panel 'devmem 0xff2b00c0 32') & 3)) = 3 ] || { on_panel "devmem 0xff2b00c0 32 $con; devmem $reg 32 0"; fail "CRU_GLB_RST_CON bit 1 did not set; restored, marker cleared"; }
	echo "watchdog set to a first global reset: $(regs)"
fi
if [ "$mode" = reboot ]; then
	echo "reboot at $(date -u +%H:%M:%S) UTC"
	on_panel 'sync; reboot'
else
	echo "killing the watchdog feeder at $(date -u +%H:%M:%S) UTC"
	on_panel 'sync; kill -9 $(pidof wallview-guard)'
fi

sleep 45
seconds=300
until on_panel true 2>/dev/null; do
	seconds=$((seconds - 5))
	[ "$seconds" -gt 0 ] || fail "Linux not back on SSH within 6 minutes; power-cycle switch.zasuvka"
	sleep 5
done
echo "Linux back at $(date -u +%H:%M:%S) UTC"
[ "$(on_panel 'cat /proc/sys/kernel/random/boot_id')" != "$boot_id" ] || fail "same boot_id: no reset happened"
"$repo/tools/panel-lock.sh" "$panel" acquire "$owner" >/dev/null || fail "could not retake the lock; $reg left as it is"
after=$(regs)
echo "after: $after"
case "$after" in
*"0xff01021c=$marker "*) echo "RESULT: the marker survived the $mode reset" ;;
*"0xff01021c=0x00000000 "*) echo "RESULT: the register was cleared" ;;
*) echo "RESULT: the register holds another value" ;;
esac
on_panel "devmem $reg 32 0"
echo "cleared: $(on_panel "devmem $reg 32")"
