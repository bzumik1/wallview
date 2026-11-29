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
n=1
for v in 16 20 24 32 48; do
	wait_done
	echo "== $(date -u +%T) item $n: cfg[0x01] = $v"
	LABEL="Série 2, pokus $n/7: cfg[0x01] = $v" tools/touchfw/sweep.sh root@PANEL 0x1605 "$v" 20 || { echo "STOPPED at item $n rc $?"; exit 1; }
	n=$((n + 1))
done
wait_done
echo "PART 1 DONE $(date -u +%T)"
