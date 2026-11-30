#!/bin/sh
cd $HOME/WallView/out/wt-captures || exit 1
N=local/touchfw-sweep/next.json
wait_done() {
	i=0
	while ! grep -q '"done": true' "$N"; do
		i=$((i + 1))
		[ $i -gt 720 ] && { echo "timeout waiting for the finger capture"; exit 3; }
		sleep 5
	done
}
n=2
for item in "0x166a 10 cfg[0x66] = 10" "0x166a 30 cfg[0x66] = 30" "0x169c 0 cfg[0x98] = 0" "0x169c 1 cfg[0x98] = 1" "0x1605 127 cfg[0x01] = 127" "0x16b8 320:u16 cfg[0xb4] = 320" "0x16b8 360:u16 cfg[0xb4] = 360"; do
	wait_done
	set -- $item
	off=$1; val=$2; shift 2
	echo "== $(date -u +%T) item $n: $off $val"
	LABEL="Pokus $n/8: $*" tools/touchfw/sweep.sh root@PANEL "$off" "$val" 20 || { echo "STOPPED at item $n rc $?"; exit 1; }
	n=$((n + 1))
done
wait_done
echo "== $(date -u +%T) back to the dead-band-0 image"
LABEL="Konec série (zpět na nastavení 0)" tools/touchfw/sweep.sh root@PANEL 0x16b2 0:u16 20 || { echo "STOPPED at the return rc $?"; exit 1; }
echo "SERIES DONE $(date -u +%T)"
