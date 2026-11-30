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
quiet() {
	for t in 1 2 3 4 5 6; do
		n=$(ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR root@PANEL 'n() { grep "Hynitron Touch Int" /proc/interrupts | awk "{ s = 0; for (i = 2; i <= 5; i++) s += \$i; print s }"; }; a=$(n); sleep 3; b=$(n); echo $((b - a))')
		[ "$n" = 0 ] && return 0
		echo "touch still active ($n interrupts in 3 s), waiting"
		sleep 5
	done
	echo "touch did not go quiet: stop"; exit 2
}
run() {
	wait_done
	quiet
	echo "== $(date -u +%T) $1"
	LABEL="$1" EXTRA="$4" tools/touchfw/sweep.sh root@PANEL "$2" "$3" 20 || { echo "STOPPED at $1 rc $?"; exit 1; }
}
run "Série 6, 5/8: F" 0x16b6 65496:u16 ""
run "Série 6, 6/8: A" 0x16b2 0:u16 ""
run "Série 6, 7/8: F" 0x16b6 65496:u16 ""
run "Série 6, 8/8: A" 0x16b2 0:u16 ""
wait_done
echo "SERIES 6 DONE $(date -u +%T)"
