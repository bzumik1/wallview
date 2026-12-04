#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
ARM=$HERE/../../buildroot/board/wallview/inittab-arm.sh
LINE='::shutdown:/usr/sbin/wallview-boot arm'
FAILED=0
WORK=$(mktemp -d)

fail() {
	echo "FAIL $1"
	FAILED=$((FAILED + 1))
}

buildroot_inittab() {
	cat > "$WORK/inittab" <<'INITTAB'
::sysinit:/bin/mount -t proc proc /proc
::sysinit:/bin/mount -o remount,rw /
::sysinit:/etc/init.d/rcS
console::respawn:/sbin/getty -L  console 0 vt100 # GENERIC_SERIAL
::shutdown:/etc/init.d/rcK
::shutdown:/sbin/swapoff -a
::shutdown:/bin/umount -a -r
INITTAB
}

check() {
	[ "$(grep -m 1 '^::shutdown:' "$WORK/inittab")" = "$LINE" ] || fail "$1: arm line is not the first shutdown action"
	[ "$(grep -cxF "$LINE" "$WORK/inittab")" = 1 ] || fail "$1: arm line not exactly once"
	[ "$(grep -c '^::shutdown:/etc/init.d/rcK$' "$WORK/inittab")" = 1 ] || fail "$1: rcK line lost"
	[ "$(grep -c GENERIC_SERIAL "$WORK/inittab")" = 1 ] || fail "$1: getty line lost"
	[ "$(wc -l < "$WORK/inittab" | tr -d " ")" = 8 ] || fail "$1: unexpected line count"
}

buildroot_inittab
sh "$ARM" "$WORK/inittab" || fail "first run failed"
check "first run"
sh "$ARM" "$WORK/inittab" || fail "second run failed"
check "second run"

buildroot_inittab
printf '%s\n' '::shutdown:/usr/sbin/wallview-boot arm' >> "$WORK/inittab"
printf '%s\n' '::shutdown:/usr/sbin/wallview-boot arm old' >> "$WORK/inittab"
sh "$ARM" "$WORK/inittab" || fail "stale lines run failed"
check "stale lines"

printf '%s\n' '::sysinit:/etc/init.d/rcS' > "$WORK/inittab"
sh "$ARM" "$WORK/inittab" 2>/dev/null && fail "accepted an inittab without shutdown actions"
[ "$(cat "$WORK/inittab")" = "::sysinit:/etc/init.d/rcS" ] || fail "changed an inittab it rejected"

sh "$ARM" "$WORK/missing" 2>/dev/null && fail "accepted a missing inittab"

rm -rf "$WORK"
if [ "$FAILED" -eq 0 ]; then
	echo "all inittab tests passed"
else
	echo "$FAILED inittab test checks failed"
	exit 1
fi
