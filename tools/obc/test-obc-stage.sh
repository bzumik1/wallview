#!/bin/sh
set -eu

usage() {
	echo "usage: sudo $0 IDBLOADER ITB   (Linux host with losetup, sgdisk, busybox)" >&2
	exit 2
}

[ $# -eq 2 ] || usage
[ "$(id -u)" -eq 0 ] || usage
idb=$(readlink -f "$1")
itb=$(readlink -f "$2")
stage=$(readlink -f "$(dirname "$0")/obc-stage.sh")
work=$(mktemp -d)
loop=

cleanup() {
	[ -z "$loop" ] || losetup -d "$loop"
	rm -rf "$work"
}
trap cleanup EXIT

mkdir "$work/bin" "$work/lock"
for applet in sh dd od awk tr cut wc cmp sha256sum mktemp basename grep sed cat rm sync printf; do
	ln -s "$(command -v busybox)" "$work/bin/$applet"
done
echo "test owner" > "$work/lock/owner"

pass=0
fail() {
	echo "FAIL: $*" >&2
	exit 1
}
ok() {
	pass=$((pass + 1))
	echo "ok $pass $*"
}

run() {
	env -i PATH="$work/bin" OBC_DISK="$loop" OBC_LOCK_DIR="$work/lock" OBC_REGS=no "$work/bin/sh" "$stage" "$@"
}
run_ok() {
	run "$@" > "$work/out" 2>&1 || { cat "$work/out" >&2; fail "$* exited non-zero"; }
}
run_stop() {
	if run "$@" > "$work/out" 2>&1; then
		cat "$work/out" >&2
		fail "$* did not stop"
	fi
	grep -q '^STOP: ' "$work/out" || { cat "$work/out" >&2; fail "$* failed without STOP"; }
}
sectors() {
	dd if="$loop" bs=512 skip="$1" count="$2" 2>/dev/null | sha256sum | cut -d' ' -f1
}
file_sectors() {
	dd if="$1" bs=512 skip="$2" count="$3" 2>/dev/null | sha256sum | cut -d' ' -f1
}
expect_state() {
	run_ok state "$idb" "$idb_sha"
	grep -qx "$1" "$work/out" || { cat "$work/out" >&2; fail "state lacks \"$1\""; }
}

disk=$work/disk.img
truncate -s $((5898240 * 512 + 2 * 1024 * 1024)) "$disk"
sgdisk -a 1 -n 1:16384:+1M -n 16:5850112:5882879 -c 16:smatek "$disk" > /dev/null
head -c $((1024 * 512)) /dev/urandom > "$work/vendor-body"
dd if="$idb" of="$disk" bs=512 count=1 seek=64 conv=notrunc 2>/dev/null
dd if="$work/vendor-body" of="$disk" bs=512 skip=1 seek=65 count=1023 conv=notrunc 2>/dev/null
dd if="$disk" of="$disk" bs=512 skip=64 seek=1088 count=1024 conv=notrunc 2>/dev/null
dd if="$disk" of="$work/backup" bs=512 count=16384 2>/dev/null
backup_sha=$(sha256sum "$work/backup" | cut -d' ' -f1)
loop=$(losetup -P --show -f "$disk")
idb_sha=$(sha256sum "$idb" | cut -d' ' -f1)
itb_sha=$(sha256sum "$itb" | cut -d' ' -f1)
idb_n=$(($(wc -c < "$idb") / 512))
itb_n=$((($(wc -c < "$itb") + 511) / 512))
start=$(sectors 0 16384)
smatek_start=$(sectors 5850112 32768)

run_ok state
grep -qx 'header (sector 64): other-valid' "$work/out" && grep -qx 'marker (sector 5882879): zero' "$work/out" &&
	grep -qx 'copy 2 header (sector 1088): valid' "$work/out" || { cat "$work/out" >&2; fail "fresh state"; }
ok "state of the vendor layout"

for c in "s1" "s2 $idb $idb_sha $itb $itb_sha" "arm $idb $idb_sha" "rearm" "disarm" "way-back $work/backup $backup_sha"; do
	run_ok $c
	[ "$(sectors 0 16384)" = "$start" ] && [ "$(sectors 5850112 32768)" = "$smatek_start" ] || fail "dry run $c wrote"
done
ok "dry runs write nothing"

run_stop --write s1
run_stop --write --lock "other owner" s1
ok "--write needs the held lock"

run_stop --write --lock "test owner" s2 "$idb" "$idb_sha" "$itb" "$itb_sha"
[ "$(sectors 0 16384)" = "$start" ] || fail "s2 wrote with the header in place"
ok "s2 stops while sector 64 holds a header"

head -c $(((idb_n - 1) * 512)) "$idb" > "$work/short.img"
run_stop state "$work/short.img" "$(sha256sum "$work/short.img" | cut -d' ' -f1)"
run_stop state "$idb" 0000
ok "idbloader size, header0 and sha256 checks"

run_ok --write --lock "test owner" s1
[ "$(sectors 64 1)" = "$(file_sectors /dev/zero 0 1)" ] || fail "s1 did not zero 64"
[ "$(sectors 65 1023)" = "$(file_sectors "$work/backup" 65 1023)" ] || fail "s1 touched 65+"
expect_state 'next start: vendor chain from copy 2'
ok "s1 zeroes only sector 64"

run_stop --write --lock "test owner" arm "$idb" "$idb_sha"
[ "$(sectors 64 1)" = "$(file_sectors /dev/zero 0 1)" ] || fail "arm wrote the header over a vendor body"
ok "arm stops while the body is not the idbloader's"

run_ok --write --lock "test owner" s2 "$idb" "$idb_sha" "$itb" "$itb_sha"
[ "$(sectors 64 "$idb_n")" = "$(file_sectors "$idb" 0 "$idb_n")" ] || fail "idbloader not at 64"
[ "$(sectors $((64 + idb_n)) $((1024 - idb_n)))" = "$(file_sectors "$work/backup" $((64 + idb_n)) $((1024 - idb_n)))" ] || fail "s2 wrote past the idbloader"
[ "$(sectors 1088 15296)" = "$(file_sectors "$work/backup" 1088 15296)" ] || fail "s2 touched copies 2-5"
dd if="$itb" of="$work/itb.pad" bs=512 conv=sync 2>/dev/null
[ "$(sectors 5850112 "$itb_n")" = "$(file_sectors "$work/itb.pad" 0 "$itb_n")" ] || fail "itb not in smatek"
grep -q "wrote idbloader body: $((idb_n - 1)) sectors to 65-$((63 + idb_n))" "$work/out" || fail "body count"
expect_state 'marker (sector 5882879): WTRY'
expect_state 'header (sector 64): idbloader'
ok "s2 writes itb, WTRY, $((idb_n - 1)) body sectors, then the header"

run_ok --write --lock "test owner" arm "$idb" "$idb_sha"
expect_state 'marker (sector 5882879): TRIL'
run_ok --write --lock "test owner" disarm
expect_state 'marker (sector 5882879): zero'
run_ok --write --lock "test owner" rearm
expect_state 'marker (sector 5882879): TRIL'
ok "arm, disarm, rearm"

run_stop --write --lock "test owner" way-back "$work/backup" 0000
run_ok --write --lock "test owner" way-back "$work/backup" "$backup_sha"
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back did not restore sectors 0-16383"
expect_state 'marker (sector 5882879): zero'
ok "way-back restores copy 1 and zeroes the marker"

run_ok --write --lock "test owner" way-back "$work/backup" "$backup_sha"
order=$(grep -o '^wrote [a-z ]*' "$work/out" | tr '\n' '|')
[ "$order" = "wrote zero to the marker|wrote zero to sector |wrote backup body of copy |wrote backup header of copy |" ] || fail "way-back order: $order"
ok "way-back order: marker, header zero, body, header"

echo "all $pass passed"
