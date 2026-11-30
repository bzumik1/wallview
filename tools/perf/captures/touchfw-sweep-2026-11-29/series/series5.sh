#!/bin/sh
cd $HOME/WallView/out/wt-captures || exit 1
P=root@PANEL
back() {
	echo "== $(date -u +%T) back to A after: $1"
	LABEL="Série 5: zpět na A" tools/touchfw/sweep.sh $P 0x16b2 0:u16 20 || { echo "RETURN TO A FAILED rc $?"; exit 1; }
}
run() {
	echo "== $(date -u +%T) $1"
	LABEL="$1" tools/touchfw/sweep.sh $P "$2" "$3" 20 || { rc=$?; echo "STOPPED at $1 rc $rc"; [ $rc = 4 ] && back "$1"; exit 1; }
}
run "Série 5: cfg[0x64] = 3" 0x1668 3
run "Série 5: cfg[0x64] = 12" 0x1668 12
run "Série 5: cfg[0x65] = 2" 0x1669 2
run "Série 5: cfg[0x65] = 8" 0x1669 8
run "Série 5: cfg[0x67] = 5" 0x166b 5
run "Série 5: cfg[0x67] = 15" 0x166b 15
run "Série 5: cfg[0x68] = 6" 0x166c 6
run "Série 5: cfg[0x68] = 18" 0x166c 18
run "Série 5: cfg[0x9c] = 1" 0x16a0 1
run "Série 5: cfg[0x9c] = 4" 0x16a0 4
back "end of series"
echo "SERIES 5 DONE $(date -u +%T)"
