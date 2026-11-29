#!/bin/sh
cd $HOME/WallView/out/wt-captures || exit 1
N=local/touchfw-sweep/next.json
wait_done() {
	i=0
	while ! grep -q '"done": true' "$N"; do
		i=$((i + 1))
		[ $i -gt 720 ] && { echo "timeout waiting for the finger capture"; back_to_f; exit 3; }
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
back_to_f() {
	echo "== $(date -u +%T) back to F"
	echo '{"name": "", "done": true}' > "$N"
	LABEL="Série 7: zpět na F" tools/touchfw/sweep.sh root@PANEL 0x16b6 65496:u16 20 || echo "RETURN TO F FAILED rc $?: run panel-cstfw.sh state"
}
run() {
	wait_done
	quiet
	echo "== $(date -u +%T) $1"
	MODE=extended FINGER_SECONDS=90 LABEL="$1" EXTRA="$4" tools/touchfw/sweep.sh root@PANEL "$2" "$3" 20 || { rc=$?; echo "STOPPED at $1 rc $rc"; [ $rc = 4 ] && back_to_f; exit 1; }
}
run "Série 7, 1/7: F" 0x16b6 65496:u16 ""
run "Série 7, 2/7: H" 0x16b6 65496:u16 "0x1605=32"
run "Série 7, 3/7: F" 0x16b6 65496:u16 ""
run "Série 7, 4/7: H" 0x16b6 65496:u16 "0x1605=32"
run "Série 7, 5/7: F" 0x16b6 65496:u16 ""
run "Série 7, 6/7: H" 0x16b6 65496:u16 "0x1605=32"
run "Série 7, 7/7: F" 0x16b6 65496:u16 ""
wait_done
echo "SERIES 7 DONE $(date -u +%T)"
