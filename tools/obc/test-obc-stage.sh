#!/bin/sh
set -eu

usage() {
	echo "usage: sudo $0 IDBLOADER ITB [BACKUP]   (Linux host with losetup, sgdisk, busybox; BACKUP: a local copy of sectors 0-16383)" >&2
	exit 2
}

[ $# -eq 2 ] || [ $# -eq 3 ] || usage
[ "$(id -u)" -eq 0 ] || usage
idb=$(readlink -f "$1")
itb=$(readlink -f "$2")
real=
[ $# -eq 2 ] || real=$(readlink -f "$3")
stage=$(readlink -f "$(dirname "$0")/obc-stage.sh")
work=$(mktemp -d)
loop=
loop2=

cleanup() {
	[ -z "$loop" ] || losetup -d "$loop"
	[ -z "$loop2" ] || losetup -d "$loop2"
	rm -rf "$work"
}
trap cleanup EXIT

mkdir "$work/bin" "$work/lock" "$work/regs"
for applet in sh dd od awk tr cut wc cmp sha256sum mktemp basename grep sed cat rm sync printf; do
	ln -s "$(command -v busybox)" "$work/bin/$applet"
done
echo "test owner" > "$work/lock/owner"
cat > "$work/devmem" <<END
#!$work/bin/sh
f=$work/regs/\$1
if [ \$# -eq 3 ]; then
	echo "\$3" > "\$f"
else
	printf '0x%08X\n' "\$(cat "\$f" 2>/dev/null || echo 0)"
fi
END
chmod +x "$work/devmem"

pass=0
fail() {
	echo "FAIL: $*" >&2
	exit 1
}
ok() {
	pass=$((pass + 1))
	echo "ok $pass $*"
}

regs=no
run() {
	disk_dev=$loop
	run_on_disk "$@"
}
run_on_disk() {
	udevadm settle 2>/dev/null || true
	env -i PATH="$work/bin" OBC_DISK="$disk_dev" OBC_LOCK_DIR="$work/lock" OBC_REGS="$regs" OBC_DEVMEM="$work/devmem" "$work/bin/sh" "$stage" "$@"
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
wr() {
	run_ok --write --lock "test owner" "$@"
}
wr_stop() {
	run_stop --write --lock "test owner" "$@"
}
sectors() {
	dd if="$loop" bs=512 skip="$1" count="$2" 2>/dev/null | sha256sum | cut -d' ' -f1
}
file_sectors() {
	dd if="$1" bs=512 skip="$2" count="$3" 2>/dev/null | sha256sum | cut -d' ' -f1
}
zero_sha() {
	file_sectors /dev/zero 0 "$1"
}
put() {
	dd if="$1" of="$loop" bs=512 skip="$2" seek="$3" count="$4" conv=notrunc,fsync 2>/dev/null
}
zero() {
	dd if=/dev/zero of="$loop" bs=512 seek="$1" count="$2" conv=notrunc,fsync 2>/dev/null
}
order() {
	grep -o '^wrote [^:]*' "$work/out" | tr '\n' '|'
}
expect_out() {
	grep -qx "$1" "$work/out" || { cat "$work/out" >&2; fail "output lacks \"$1\""; }
}
expect_state() {
	run_ok state "$idb" "$idb_sha"
	expect_out "$1"
}
unchanged() {
	[ "$(sectors 0 16384)" = "$start" ] && [ "$(sectors 5850112 32768)" = "$smatek_start" ] || fail "$1"
}

disk=$work/disk.img
truncate -s $((15269888 * 512)) "$disk"
if [ -n "$real" ]; then
	dd if="$real" of="$disk" bs=512 count=16384 conv=notrunc 2>/dev/null
else
	sgdisk -a 1 -n 1:16384:+1M -n 16:5850112:5882879 -c 16:smatek "$disk" > /dev/null
	head -c $((1024 * 512)) /dev/urandom > "$work/vendor-body"
	dd if="$idb" of="$disk" bs=512 count=1 seek=64 conv=notrunc 2>/dev/null
	dd if="$work/vendor-body" of="$disk" bs=512 skip=1 seek=65 count=1023 conv=notrunc 2>/dev/null
	dd if="$disk" of="$disk" bs=512 skip=64 seek=1088 count=1024 conv=notrunc 2>/dev/null
fi
dd if="$disk" of="$work/backup" bs=512 count=16384 2>/dev/null
backup_sha=$(sha256sum "$work/backup" | cut -d' ' -f1)
loop=$(losetup -P --show -f "$disk")
idb_sha=$(sha256sum "$idb" | cut -d' ' -f1)
itb_sha=$(sha256sum "$itb" | cut -d' ' -f1)
idb_n=$(($(wc -c < "$idb") / 512))
itb_n=$((($(wc -c < "$itb") + 511) / 512))
start=$(sectors 0 16384)
smatek_start=$(sectors 5850112 32768)
B="$work/backup $backup_sha"
I="$idb $idb_sha"
T="$itb $itb_sha"
dd if="$itb" of="$work/itb.pad" bs=512 conv=sync 2>/dev/null
dd if="$disk" of="$work/c2h" bs=512 skip=1088 count=1 2>/dev/null

run_ok state
expect_out 'header (sector 64): other-valid'
expect_out 'copy 2 header (sector 1088): valid'
expect_out 'marker (sector 5882879): zero'
ok "state of the vendor layout${real:+ from the local backup}"

for c in "s1 $B" "s2 $B $I $T" "arm $I $T" "rearm" "disarm" "way-back $B" "verify $B $I $T"; do
	run_ok $c
	unchanged "dry run $c wrote"
done
ok "dry runs write nothing"

run_ok way-back $B
[ "$(order)" = "" ] || fail "way-back dry run wrote"
expect_out "dry run: would write zero to sector 64: 1 sectors to 64-64"
ok "way-back dry run passes the backup and copy 2 checks"

run_ok verify $B $I $T
expect_out "sector 64: backup"
expect_out "sectors 65-$((63 + idb_n)): backup"
expect_out "sectors 0-63 and $((64 + idb_n))-16383: backup"
expect_out "smatek: NOT u-boot.itb"
ok "verify of the vendor layout"

run_stop --write s1 $B
run_stop --write --lock "other owner" s1 $B
ok "--write needs the held lock"

wr_stop s2 $B $I $T
unchanged "s2 wrote with the header in place"
ok "s2 stops while sector 64 holds a header"

head -c $(((idb_n - 1) * 512)) "$idb" > "$work/short.img"
run_stop state "$work/short.img" "$(sha256sum "$work/short.img" | cut -d' ' -f1)"
run_stop state "$idb" 0000
ok "idbloader size, header0 and sha256 checks"

head -c $((itb_n * 512)) /dev/urandom > "$work/notfit"
nf_sha=$(sha256sum "$work/notfit" | cut -d' ' -f1)
{ printf '\320\015\376\355'; head -c $((32768 * 512)) /dev/zero; } > "$work/bigfit"
bf_sha=$(sha256sum "$work/bigfit" | cut -d' ' -f1)
for c in "s2 $B $I $itb 0000" "s2 $B $I $work/notfit $nf_sha" "s2 $B $I $work/bigfit $bf_sha" "arm $I $itb 0000" "arm $I $work/notfit $nf_sha"; do
	run_stop $c
	wr_stop $c
done
unchanged "a bad itb wrote"
rm "$work/bigfit"
ok "bad itb: sha256, not a FIT, too large"

cp "$work/backup" "$work/bad-backup"
dd if=/dev/urandom of="$work/bad-backup" bs=512 seek=1500 count=1 conv=notrunc 2>/dev/null
bb_sha=$(sha256sum "$work/bad-backup" | cut -d' ' -f1)
for c in "s1 $work/bad-backup $bb_sha" "way-back $work/bad-backup $bb_sha" "s1 $work/backup 0000" "way-back $work/backup 0000"; do
	wr_stop $c
done
unchanged "a bad backup wrote"
ok "bad backup: copies 1 and 2 differ, sha256"

zero 1088 1
for c in "s1 $B" "way-back $B"; do
	run_stop $c
	wr_stop $c
	expect_out "STOP: ID block copy 2 on disk has no valid header; nothing written"
done
put "$work/c2h" 0 1088 1
dd if=/dev/urandom of="$loop" bs=512 seek=2000 count=1 conv=notrunc,fsync 2>/dev/null
for c in "s1 $B" "way-back $B"; do
	wr_stop $c
	expect_out "STOP: ID block copy 2 on disk differs from copy 1 of the backup; nothing written"
done
put "$work/backup" 2000 2000 1
unchanged "a bad copy 2 let a command write"
ok "s1 and way-back stop on a bad copy 2 before any write"

wr s1 $B
[ "$(sectors 64 1)" = "$(zero_sha 1)" ] || fail "s1 did not zero 64"
[ "$(sectors 65 16319)" = "$(file_sectors "$work/backup" 65 16319)" ] || fail "s1 touched 65+"
expect_state 'next start: vendor chain from copy 2'
ok "s1 zeroes only sector 64"

zero 1088 1
run_stop s2 $B $I $T
wr_stop s2 $B $I $T
expect_out "STOP: ID block copy 2 on disk has no valid header; nothing written"
put "$work/c2h" 0 1088 1
[ "$(sectors 65 16319)" = "$(file_sectors "$work/backup" 65 16319)" ] && [ "$(sectors 5850112 32768)" = "$smatek_start" ] || fail "s2 wrote with a bad copy 2"
ok "s2 stops on a bad copy 2 before any write"

wr_stop arm $I $T
[ "$(sectors 64 1)" = "$(zero_sha 1)" ] || fail "arm wrote the header over a vendor body"
ok "arm stops while the body is not the idbloader's"

wr s2 $B $I $T
[ "$(order)" = "wrote u-boot.itb to smatek|wrote marker WTRY|wrote idbloader body|wrote idbloader header|" ] || fail "s2 order: $(order)"
[ "$(sectors 64 "$idb_n")" = "$(file_sectors "$idb" 0 "$idb_n")" ] || fail "idbloader not at 64"
[ "$(sectors $((64 + idb_n)) $((1024 - idb_n)))" = "$(file_sectors "$work/backup" $((64 + idb_n)) $((1024 - idb_n)))" ] || fail "s2 wrote past the idbloader"
[ "$(sectors 1088 15296)" = "$(file_sectors "$work/backup" 1088 15296)" ] || fail "s2 touched copies 2-5"
[ "$(sectors 5850112 "$itb_n")" = "$(file_sectors "$work/itb.pad" 0 "$itb_n")" ] || fail "itb not in smatek"
grep -q "wrote idbloader body: $((idb_n - 1)) sectors to 65-$((63 + idb_n))" "$work/out" || fail "body count"
expect_state 'marker (sector 5882879): WTRY'
expect_state 'header (sector 64): idbloader'
ok "s2 writes itb, WTRY, $((idb_n - 1)) body sectors, then the header, in this order"

zero 64 1
zero 5882879 1
run_ok verify $B $I $T
expect_out "sector 64: zero"
expect_out "sectors 65-$((63 + idb_n)): idbloader"
expect_out "sectors 0-63 and $((64 + idb_n))-16383: backup"
expect_out "smatek: u-boot.itb"
expect_out "marker (sector 5882879): zero"
ok "verify after a guard run (the S2 pass check)"

dd if=/dev/urandom of="$loop" bs=512 seek=5850112 count=1 conv=notrunc,fsync 2>/dev/null
run_ok arm $I $T
expect_out "dry run: u-boot.itb in smatek on disk differs; with --write this stops here"
wr_stop arm $I $T
[ "$(sectors 64 1)" = "$(zero_sha 1)" ] && [ "$(sectors 5882879 1)" = "$(zero_sha 1)" ] || fail "arm wrote with a damaged itb"
put "$work/itb.pad" 0 5850112 1
ok "arm re-verifies u-boot.itb in smatek"

wr arm $I $T
expect_state 'marker (sector 5882879): TRIL'
expect_state 'header (sector 64): idbloader'
wr disarm
expect_state 'marker (sector 5882879): zero'
wr rearm
expect_state 'marker (sector 5882879): TRIL'
ok "arm, disarm, rearm"

zero 64 1
zero 65 $((idb_n - 1))
expect_state 'next start: vendor chain from copy 2'
wr_stop arm $I $T
wr s2 $B $I $T
expect_state 'header (sector 64): idbloader'
ok "s2 cut off after the itb and WTRY: header zero, vendor chain, s2 reruns"

zero 64 1
expect_state 'next start: vendor chain from copy 2'
wr s2 $B $I $T
expect_state 'header (sector 64): idbloader'
ok "s2 cut off before the header: header zero, vendor chain, s2 reruns"

wr_stop way-back "$work/backup" 0000
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back did not restore sectors 0-16383"
[ "$(order)" = "wrote zero to sector 64|wrote zero to the marker|wrote backup body of copy 1|wrote backup header of copy 1|" ] || fail "way-back order: $(order)"
expect_state 'marker (sector 5882879): zero'
ok "way-back order: header zero, marker zero, body, header; sectors 0-16383 restored"

wr s1 $B
wr s2 $B $I $T
wr arm $I $T
zero 64 1
expect_state 'next start: vendor chain from copy 2'
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back after a cut after the header zero"
wr s1 $B
wr s2 $B $I $T
zero 64 1
zero 5882879 1
zero 65 100
expect_state 'next start: vendor chain from copy 2'
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back after a cut within the body"
ok "way-back cut off after the header zero or within the body: vendor chain, way-back reruns"

wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "second way-back"
ok "way-back is idempotent"

run_stop tries4
wr_stop tries4
regs=yes
run_ok tries4
[ ! -e "$work/regs/0xff01021c" ] || fail "tries4 dry run wrote OS_REG7"
wr tries4
[ "$(cat "$work/regs/0xff01021c")" = 0x57565404 ] || fail "tries4 value"
run_ok state
expect_out "OS_REG7: 0x57565404"
regs=no
ok "tries4: needs the registers, dry run, write and read back"

truncate -s $((15269888 * 512)) "$work/disk2.img"
sgdisk -a 1 -n 16:5850112:5882879 -c 16:other "$work/disk2.img" > /dev/null
loop2=$(losetup -P --show -f "$work/disk2.img")
disk_dev=$loop2
run_on_disk state > "$work/out" 2>&1 && fail "p16 not named smatek"
expect_out "STOP: $(basename "$loop2")p16 is not named smatek"
losetup -d "$loop2"
loop2=
sgdisk -Z "$work/disk2.img" > /dev/null
sgdisk -a 1 -n 16:5850113:5882879 -c 16:smatek "$work/disk2.img" > /dev/null
loop2=$(losetup -P --show -f "$work/disk2.img")
disk_dev=$loop2
run_on_disk state > "$work/out" 2>&1 && fail "p16 at the wrong start"
expect_out "STOP: $(basename "$loop2")p16 does not start at 5850112"
disk_dev=$work/disk2.img
run_on_disk state > "$work/out" 2>&1 && fail "a file as the disk"
expect_out "STOP: $work/disk2.img is not a block device"
ok "bad disk: p16 name, p16 start, not a block device"

echo "all $pass passed"
