#!/bin/sh
set -e

INITTAB=$1
LINE='::shutdown:/usr/sbin/wallview-boot arm'

[ -f "$INITTAB" ] || { echo "inittab-arm: $INITTAB not found" >&2; exit 1; }
grep -vE '^::shutdown:/usr/sbin/wallview-boot arm( |$)' "$INITTAB" > "$INITTAB.new" || true
if ! awk -v line="$LINE" '!done && /^::shutdown:/ { print line; done = 1 } { print } END { if (!done) exit 1 }' \
	"$INITTAB.new" > "$INITTAB.arm"; then
	rm -f "$INITTAB.new" "$INITTAB.arm"
	echo "inittab-arm: no ::shutdown: line in $INITTAB" >&2
	exit 1
fi
rm -f "$INITTAB.new"
first=$(grep -m 1 '^::shutdown:' "$INITTAB.arm" || true)
count=$(grep -cxF "$LINE" "$INITTAB.arm" || true)
if [ "$first" != "$LINE" ] || [ "$count" != 1 ]; then
	rm -f "$INITTAB.arm"
	echo "inittab-arm: the arm line is not the first and only one" >&2
	exit 1
fi
mv "$INITTAB.arm" "$INITTAB"
