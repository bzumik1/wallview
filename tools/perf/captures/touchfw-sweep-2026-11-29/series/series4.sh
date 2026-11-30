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
run() {
	wait_done
	echo "== $(date -u +%T) $1"
	LABEL="$1" EXTRA="$4" tools/touchfw/sweep.sh root@PANEL "$2" "$3" 20 || { echo "STOPPED at $1 rc $?"; exit 1; }
}
run "Série 4, 1/7: C" 0x1605 40 "0x169c=1"
run "Série 4, 2/7: A" 0x16b2 0:u16 ""
run "Série 4, 3/7: D" 0x1605 32 "0x169c=1"
run "Série 4, 4/7: C" 0x1605 40 "0x169c=1"
run "Série 4, 5/7: D" 0x1605 32 "0x169c=1"
run "Série 4, 6/7: C" 0x1605 40 "0x169c=1"
run "Série 4, 7/7: D" 0x1605 32 "0x169c=1"
run "Série 4, konec: A" 0x16b2 0:u16 ""
wait_done
echo "SERIES 4 DONE $(date -u +%T)"
