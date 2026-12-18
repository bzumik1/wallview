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
for applet in sh dd od awk tr cut wc cmp sha256sum mktemp basename grep sed cat rm sync printf readlink stat; do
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
cat > "$work/boot-tool" <<END
#!$work/bin/sh
echo "\$*" >> "$work/holds"
case \$1 in
hold) read -r up rest < /proc/uptime; echo \$((\${up%%.*} + \$2)) > "$work/no-reboot" ;;
release) rm -f "$work/no-reboot" ;;
esac
END
cat > "$work/boot-tool-fails" <<END
#!$work/bin/sh
echo "\$*" >> "$work/holds"
exit 1
END
chmod +x "$work/boot-tool" "$work/boot-tool-fails"
boot_tool=$work/boot-tool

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
fallback_idb=none
run() {
	disk_dev=$loop
	run_on_disk "$@"
}
run_on_disk() {
	udevadm settle 2>/dev/null || true
	env -i PATH="$work/bin" OBC_DISK="$disk_dev" OBC_LOCK_DIR="$work/lock" OBC_REGS="$regs" OBC_DEVMEM="$work/devmem" OBC_IDB_PIN="$idb_pin" OBC_ITB_PIN="$itb_pin" OBC_KEY_ITB_PIN="$key_pin" OBC_FALLBACK_IDB="$fallback_idb" OBC_BOOT_TOOL="$boot_tool" OBC_NO_REBOOT="$work/no-reboot" "$work/bin/sh" "$stage" "$@"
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
marker() {
	zero 5882879 1
	printf '%s' "$1" | dd of="$loop" bs=512 seek=5882879 conv=notrunc,fsync 2>/dev/null
}
order() {
	grep -o '^wrote [^:]*' "$work/out" | tr '\n' '|'
}
expect_out() {
	grep -qx "$1" "$work/out" || { cat "$work/out" >&2; fail "output lacks \"$1\""; }
}
expect_stop() {
	grep -q "^STOP: $1" "$work/out" || { cat "$work/out" >&2; fail "output lacks \"STOP: $1\""; }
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
idb_pin=$idb_sha
itb_pin=$itb_sha
idb_n=$(($(wc -c < "$idb") / 512))
itb_n=$((($(wc -c < "$itb") + 511) / 512))
dd if="$itb" of="$work/itb.pad" bs=512 conv=sync 2>/dev/null
key=$work/key.itb
{ printf '\320\015\376\355'; head -c $((itb_n * 512 + 3 * 512 - 4)) /dev/urandom; } > "$key"
key_sha=$(sha256sum "$key" | cut -d' ' -f1)
key_pin=$key_sha
start=$(sectors 0 16384)
smatek_start=$(sectors 5850112 32768)
B="$work/backup $backup_sha"
I="$idb $idb_sha"
T="$itb $itb_sha"
K="$key $key_sha"
key_n=$((itb_n + 3))
dd if="$disk" of="$work/c2h" bs=512 skip=1088 count=1 2>/dev/null

run_ok state
expect_out 'header (sector 64): other-valid'
expect_out 'copy 2 header (sector 1088): valid'
expect_out 'marker (sector 5882879): zero'
ok "state of the vendor layout${real:+ from the local backup}"

for c in "s1 $B" "s2 $B $I $T" "arm $B $I $T" "rearm $B" "disarm" "way-back $B" "verify $B $I $T" "copy2 $B" "smatek $B $I $T" "smatek $B $I $K"; do
	run_ok $c
	unchanged "dry run $c wrote"
done
[ ! -e "$work/holds" ] || fail "a dry run held reboots"
ok "dry runs write nothing"

wr copy2 $B
[ "$(cat "$work/holds")" = "$(printf 'hold 900\nrelease')" ] || fail "copy2 did not hold and release reboots: $(cat "$work/holds")"
[ ! -e "$work/no-reboot" ] || fail "copy2 left the hold"
rm "$work/holds"
wr disarm
expect_out "disarm keeps the reboot hold; it ends by itself within 900 s"
[ "$(cat "$work/holds")" = "hold 900" ] || fail "disarm released its hold: $(cat "$work/holds")"
[ -e "$work/no-reboot" ] || fail "disarm removed its hold"
rm "$work/holds" "$work/no-reboot"
boot_tool=$work/boot-tool-fails
wr_stop disarm
expect_stop "$work/boot-tool-fails hold 900 failed; nothing written"
[ "$(cat "$work/holds")" = "hold 900" ] || fail "a failed hold was released: $(cat "$work/holds")"
rm "$work/holds"
boot_tool=$work/missing
run_stop disarm
expect_stop "no $work/missing to hold reboots; nothing written"
boot_tool=$work/boot-tool
unchanged "a write without a hold"
ok "writes hold reboots and release them, disarm keeps its hold; no hold, no write"

awk -v log_file="$work/syncs" '$0 == "\tsync" { print "\techo sync >> " log_file; n++ } { print } END { exit n != 1 }' "$stage" > "$work/stage-logs-sync" ||
	fail "obc-stage.sh does not have exactly one sync line"
production=$stage
stage=$work/stage-logs-sync
for c in "state" "verify $B $I $T" "--write --lock test-owner s1 $B" "--write --lock test-owner disarm"; do
	[ "${c#--write}" = "$c" ] || echo "test-owner" > "$work/lock/owner"
	run_ok --no-sync $c
	[ ! -e "$work/syncs" ] || fail "--no-sync $c called sync"
done
echo "test owner" > "$work/lock/owner"
expect_state 'header (sector 64): zero'
[ -e "$work/syncs" ] || fail "state did not call sync"
stage=$production
rm -f "$work/no-reboot"
wr way-back $B
for c in "s2 $B $I $T" "arm $B $I $T" "rearm $B" "tries4 $B" "way-back $B" "copy2 $B"; do
	run_stop --no-sync $c
	expect_stop "${c%% *} does not take --no-sync"
done
rm -f "$work/holds" "$work/no-reboot"
unchanged "--no-sync"
ok "--no-sync: state, verify, s1 and disarm never call sync, the other commands refuse it"

other_pin=$(printf other | sha256sum | cut -d' ' -f1)
for idb_pin in "$idb_sha $other_pin" "$other_pin $idb_sha"; do
	run_ok s2 $B $I $T
done
idb_pin=$other_pin
run_stop s2 $B $I $T
expect_stop "sha256 of $idb is not the pinned idbloader.img"
idb_pin=$idb_sha
unchanged "the pin list"
ok "either pinned idbloader.img is taken, another is refused"

uptime_now() {
	read -r up rest < /proc/uptime
	echo "${up%%.*}"
}
for c in "state" "verify $B $I $T"; do
	echo $(($(uptime_now) + 5000)) > "$work/no-reboot"
	wr_stop $c
	expect_stop "${c%% *} is read-only; run it without --write"
	[ ! -e "$work/holds" ] || fail "--write $c touched the hold: $(cat "$work/holds")"
	[ -e "$work/no-reboot" ] || fail "--write $c removed a hold it did not take"
done
rm "$work/no-reboot"
ok "state and verify refuse --write and leave a pending hold alone"

prior=$(($(uptime_now) + 5000))
echo "$prior" > "$work/no-reboot"
wr copy2 $B
expect_out "reboots are already held until uptime $prior s; this command does not release them"
[ ! -e "$work/holds" ] || fail "a longer pending hold was replaced: $(cat "$work/holds")"
[ "$(cat "$work/no-reboot")" = "$prior" ] || fail "a longer pending hold changed"
echo $(($(uptime_now) + 300)) > "$work/no-reboot"
wr copy2 $B
[ "$(cat "$work/holds")" = "hold 900" ] || fail "a shorter pending hold was not extended or was released: $(cat "$work/holds")"
[ -e "$work/no-reboot" ] || fail "a pending hold was released"
rm "$work/holds"
echo 1 > "$work/no-reboot"
wr copy2 $B
[ "$(cat "$work/holds")" = "$(printf 'hold 900\nrelease')" ] || fail "an expired hold kept the new one: $(cat "$work/holds")"
rm "$work/holds"
ok "a pending hold is never shortened or released; an expired one does not count"

zero 1088 1
wr disarm
[ "$(cat "$work/holds")" = "hold 900" ] || fail "disarm released reboots with a bad copy 2: $(cat "$work/holds")"
[ -e "$work/no-reboot" ] || fail "disarm removed the hold with a bad copy 2"
rm "$work/holds"
wr_stop rearm $B
! grep -q release "$work/holds" 2>/dev/null || fail "rearm released a kept hold: $(cat "$work/holds")"
[ -e "$work/no-reboot" ] || fail "a stopped command removed the hold"
put "$work/c2h" 0 1088 1
rm -f "$work/holds" "$work/no-reboot"
unchanged "disarm with a bad copy 2 wrote more than the marker"
ok "disarm keeps the hold while copy 2 has no valid header; a stop keeps it too"

for c in "disarm x" "s1" "rearm $work/backup" "s2 $B" "arm $B $I" "smatek $B $I" "smatek $B $I $K x" "way-back $B x" "nosuch"; do
	if run --write --lock "test owner" $c > "$work/out" 2>&1; then
		cat "$work/out" >&2
		fail "--write $c ran"
	fi
	grep -q '^usage: ' "$work/out" || { cat "$work/out" >&2; fail "--write $c did not print the usage"; }
done
[ ! -e "$work/holds" ] || fail "a --write with bad arguments held reboots: $(cat "$work/holds")"
unchanged "a --write with bad arguments wrote"
ok "a --write with bad arguments holds nothing and writes nothing"

run_ok way-back $B
[ "$(order)" = "" ] || fail "way-back dry run wrote"
expect_out "dry run: would write zero to sector 64: 1 sectors to 64-64"
ok "way-back dry run passes the backup and copy 2 checks"

run_ok verify $B $I $T
expect_out "sector 64: backup"
expect_out "sectors 65-$((63 + idb_n)): backup"
expect_out "sectors 0-63 and $((64 + idb_n))-1087: backup"
expect_out "sectors 1088-16383: backup"
expect_out "smatek: NOT u-boot.itb"
ok "verify of the vendor layout"

run_stop --write s1 $B
run_stop --write --lock "other owner" s1 $B
ok "--write needs the held lock"

wr_stop s2 $B $I $T
unchanged "s2 wrote with the header in place"
ok "s2 stops while sector 64 holds a header"

original=$stage
stage=$work/zero-test
cat > "$stage" <<EOF
od() {
	if [ "\$3" = -tx1 ] && [ "\$(cat "$work/fault")" = od ]; then return 1; fi
	"$work/bin/od" "\$@"
}
dd() {
	case " \$* " in
	*" of=$loop "*) echo write >> "$work/writes"; return 1 ;;
	*" if=$loop "*" skip=\$(cat "$work/target") count=1 "*)
		case \$(cat "$work/fault") in
		unreadable) return 1 ;;
		truncated) "$work/bin/dd" if=/dev/zero "\$2" bs=511 count=1; return ;;
		esac ;;
	*" of="*/zero" "*)
		case \$(cat "$work/fault") in
		fail) return 1 ;;
		short) "$work/bin/dd" if=/dev/zero "\$2" bs=511 count=1; return ;;
		esac ;;
	esac
	"$work/bin/dd" "\$@"
}
cmp() {
	case "\${3:-}" in
	*/zero) [ "\$(cat "$work/fault")" != compare ] || return 2 ;;
	esac
	"$work/bin/cmp" "\$@"
}
EOF
cat "$original" >> "$stage"
marker WTRY
for fault in od fail short compare unreadable truncated; do
	echo "$fault" > "$work/fault"
	for command in "s2 $B $I $T" "copy2 $B"; do
		case $command in
		s2*) echo 64 > "$work/target" ;;
		*) echo 5882879 > "$work/target" ;;
		esac
		wr_stop $command
		[ ! -e "$work/writes" ] || fail "$command wrote after $fault"
		case $fault in
		od)
			case $command in
			s2*) expect_stop 'sector 64 is other-valid' ;;
			*) expect_stop 'the marker is WTRY' ;;
			esac ;;
		fail) expect_stop 'cannot create zero sector' ;;
		short) expect_stop 'wrong zero comparison length' ;;
		compare) expect_stop 'zero comparison failed' ;;
		unreadable) expect_stop 'direct read of 1 sectors' ;;
		truncated) expect_stop 'short direct read of 1 sectors' ;;
		esac
	done
done
zero 5882879 1
stage=$original
rm -f "$work/no-reboot"
ok "failed and short reads, bad zero references and comparison errors stop header and marker checks before any write"

head -c $(((idb_n - 1) * 512)) "$idb" > "$work/short.img"
run_stop state "$work/short.img" "$(sha256sum "$work/short.img" | cut -d' ' -f1)"
run_stop state "$idb" 0000
ok "idbloader size, header0 and sha256 checks"

head -c $((itb_n * 512)) /dev/urandom > "$work/notfit"
nf_sha=$(sha256sum "$work/notfit" | cut -d' ' -f1)
{ printf '\320\015\376\355'; head -c $((32768 * 512)) /dev/zero; } > "$work/bigfit"
bf_sha=$(sha256sum "$work/bigfit" | cut -d' ' -f1)
for c in "s2 $B $I $itb 0000" "s2 $B $I $work/notfit $nf_sha" "s2 $B $I $work/bigfit $bf_sha" "arm $B $I $itb 0000" "arm $B $I $work/notfit $nf_sha" "smatek $B $I $key 0000" "smatek $B $I $work/notfit $nf_sha" "smatek $B $I $work/bigfit $bf_sha"; do
	run_stop $c
	wr_stop $c
done
unchanged "a bad itb wrote"
rm "$work/bigfit"
ok "bad itb: sha256, not a FIT, too large"

idb_pin=0000
for c in "state $I" "verify $B $I $T" "s2 $B $I $T" "arm $B $I $T"; do
	run_stop $c
	expect_stop "sha256 of $idb is not the pinned idbloader.img 0000"
	wr_stop $c
done
idb_pin=$idb_sha
itb_pin=0000
for c in "verify $B $I $T" "s2 $B $I $T" "arm $B $I $T"; do
	run_stop $c
	expect_stop "sha256 of $itb is not the pinned u-boot.itb 0000"
	wr_stop $c
done
itb_pin=$itb_sha
unchanged "an idbloader or itb other than the pinned one wrote"
ok "only the pinned idbloader and itb are accepted"

cp "$work/backup" "$work/bad-backup"
dd if=/dev/urandom of="$work/bad-backup" bs=512 seek=1500 count=1 conv=notrunc 2>/dev/null
bb_sha=$(sha256sum "$work/bad-backup" | cut -d' ' -f1)
for c in "s1 $work/bad-backup $bb_sha" "way-back $work/bad-backup $bb_sha" "s1 $work/backup 0000" "way-back $work/backup 0000"; do
	wr_stop $c
done
unchanged "a bad backup wrote"
ok "bad backup: copies 1 and 2 differ, sha256"

advice="Do not reboot. If the marker is not zero, run disarm; if sector 64 holds a valid header, run copy2 BACKUP SHA256, otherwise tell Jakub"
zero 1088 1
for c in "s1 $B" "way-back $B" "arm $B $I $T"; do
	run_stop $c
	wr_stop $c
	expect_stop "ID block copy 2 on disk has no valid header; nothing written. $advice\$"
done
put "$work/c2h" 0 1088 1
dd if=/dev/urandom of="$loop" bs=512 seek=2000 count=1 conv=notrunc,fsync 2>/dev/null
for c in "s1 $B" "way-back $B" "arm $B $I $T"; do
	wr_stop $c
	expect_stop "ID block copy 2 on disk differs from copy 1 of the backup; nothing written. $advice\$"
done
put "$work/backup" 2000 2000 1
unchanged "a bad copy 2 let a command write"
ok "s1, arm and way-back stop on a bad copy 2 before any write and say what to do"

zero 1088 1
dd if=/dev/urandom of="$loop" bs=512 seek=2000 count=1 conv=notrunc,fsync 2>/dev/null
damaged=$(sectors 0 16384)
run_ok verify $B $I $T
expect_out "sector 64: backup"
expect_out "sectors 0-63 and $((64 + idb_n))-1087: backup"
expect_out "sectors 1088-16383: DIFFERS"
for m in WTRY TRIL; do
	marker $m
	run_ok copy2 $B
	expect_out "dry run: the marker is $m, not zero; with --write this stops here (run disarm first)"
	wr_stop copy2 $B
	expect_stop "the marker is $m, not zero; nothing written. Do not reboot, run disarm first\$"
	[ "$(sectors 0 16384)" = "$damaged" ] || fail "copy2 wrote with the marker $m"
done
zero 5882879 1
ok "verify shows a bad copy 2 apart from copy 1; copy2 refuses with the marker WTRY or TRIL"

run_ok copy2 $B
expect_out "dry run: would write copy 1 of the backup to ID block copy 2: 1024 sectors to 1088-2111"
[ "$(sectors 0 16384)" = "$damaged" ] || fail "copy2 dry run wrote"
wr copy2 $B
[ "$(order)" = "wrote copy 1 of the backup to ID block copy 2|" ] || fail "copy2 order: $(order)"
expect_out "ID block copy 2 equals copy 1 of the backup"
unchanged "copy2 did not restore exactly sectors 1088-2111"
wr copy2 $B
unchanged "a second copy2"
wr_stop copy2 "$work/bad-backup" $bb_sha
wr_stop copy2 "$work/backup" 0000
unchanged "copy2 with a bad backup wrote"
ok "copy2 restores sectors 1088-2111 from the backup under a valid copy 1, read back, rerunnable"

wr s1 $B
[ "$(sectors 64 1)" = "$(zero_sha 1)" ] || fail "s1 did not zero 64"
[ "$(sectors 65 16319)" = "$(file_sectors "$work/backup" 65 16319)" ] || fail "s1 touched 65+"
expect_state 'next start: vendor chain from copy 2'
ok "s1 zeroes only sector 64"

zero 1088 1
run_stop s2 $B $I $T
wr_stop s2 $B $I $T
expect_stop "ID block copy 2 on disk has no valid header; nothing written. $advice\$"
put "$work/c2h" 0 1088 1
[ "$(sectors 65 16319)" = "$(file_sectors "$work/backup" 65 16319)" ] && [ "$(sectors 5850112 32768)" = "$smatek_start" ] || fail "s2 wrote with a bad copy 2"
ok "s2 stops on a bad copy 2 before any write"

wr_stop arm $B $I $T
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
expect_out "sectors 0-63 and $((64 + idb_n))-1087: backup"
expect_out "sectors 1088-16383: backup"
expect_out "smatek: u-boot.itb"
expect_out "marker (sector 5882879): zero"
ok "verify after a guard run (the S2 pass check)"

zero 1088 1
for c in "arm $B $I $T" "way-back $B"; do
	wr_stop $c
	expect_stop "ID block copy 2 on disk has no valid header; nothing written. $advice\$"
done
[ "$(sectors 64 1)" = "$(zero_sha 1)" ] && [ "$(sectors 5882879 1)" = "$(zero_sha 1)" ] || fail "arm or way-back wrote with a bad copy 2"
wr_stop copy2 $B
expect_stop "sector 64 holds no valid header, so copy 2 is the only ID block; nothing written. Do not reboot, tell Jakub\$"
[ "$(sectors 1088 1)" = "$(zero_sha 1)" ] || fail "copy2 wrote under a zero sector 64"
put "$work/c2h" 0 1088 1
ok "arm stops on a bad copy 2 after s2; copy2 refuses under a zero sector 64"

dd if=/dev/urandom of="$loop" bs=512 seek=5850112 count=1 conv=notrunc,fsync 2>/dev/null
run_ok arm $B $I $T
expect_out "dry run: u-boot.itb in smatek on disk differs; with --write this stops here"
wr_stop arm $B $I $T
[ "$(sectors 64 1)" = "$(zero_sha 1)" ] && [ "$(sectors 5882879 1)" = "$(zero_sha 1)" ] || fail "arm wrote with a damaged itb"
put "$work/itb.pad" 0 5850112 1
ok "arm re-verifies u-boot.itb in smatek"

wr arm $B $I $T
expect_state 'marker (sector 5882879): TRIL'
expect_state 'header (sector 64): idbloader'
wr disarm
expect_state 'marker (sector 5882879): zero'
wr rearm $B
expect_state 'marker (sector 5882879): TRIL'
ok "arm, disarm, rearm"

run_ok arm $B $I $T
expect_out "dry run: sector 64 is other-valid, not zero; with --write this stops here (run s1 first)"
wr_stop arm $B $I $T
expect_stop "sector 64 is other-valid, not zero; run s1 first"
expect_state 'marker (sector 5882879): TRIL'
ok "arm stops while sector 64 holds a header"

wr disarm
zero 1088 1
wr_stop rearm $B
expect_stop "ID block copy 2 on disk has no valid header; nothing written. $advice\$"
put "$work/c2h" 0 1088 1
wr_stop rearm "$work/bad-backup" $bb_sha
wr_stop rearm "$work/backup" 0000
expect_state 'marker (sector 5882879): zero'
wr rearm $B
expect_state 'marker (sector 5882879): TRIL'
ok "rearm stops on a bad copy 2 or backup before writing the marker"

zero 64 1
zero 65 $((idb_n - 1))
expect_state 'next start: vendor chain from copy 2'
wr_stop arm $B $I $T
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
zero 64 1
wr arm $B $I $T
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

wr s1 $B
wr s2 $B $I $T
zero 64 1
wr arm $B $I $T
dd if=/dev/urandom of="$loop" bs=512 seek=1500 count=1 conv=notrunc,fsync 2>/dev/null
wr_stop way-back $B
expect_state 'header (sector 64): idbloader'
wr disarm
wr copy2 $B
expect_state 'next start: open chain from copy 1'
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back after copy2"
ok "bad copy 2 under the armed chain: way-back stops, disarm, copy2, way-back restores"

production=$stage
guard_area() {
	[ "$(sectors 0 16384)" = "$parked" ] && [ "$(sectors 5882879 1)" = "$parked_marker" ] || fail "$1 touched sectors 0-16383 or the marker"
}
smatek_is() {
	[ "$(sectors 5850112 "$2")" = "$(file_sectors "$1" 0 "$2")" ] || fail "$3"
}
arm_refuses() {
	wr_stop arm $B $I $K
	expect_stop "u-boot.itb in smatek on disk differs; run smatek with the file that is meant, or way-back\$"
	guard_area "arm $1"
	expect_state 'next start: vendor chain from copy 2'
}
fault() {
	cat > "$work/faulty-dd" <<END
#!$work/bin/sh
for a in "\$@"; do
	[ "\$a" != "seek=$1" ] || hit=yes
	case \$a in if=*) src=\${a#if=} ;; esac
done
[ "\${hit:-no}" = yes ] || exec $work/bin/dd "\$@"
$2
END
	chmod +x "$work/faulty-dd"
	awk -v dd="$work/faulty-dd" 'index($0, "\tdd if=\"$TMP/part\" of=\"$DISK\" ") == 1 { sub(/dd/, dd); n++ } { print } END { exit n != 1 }' "$production" > "$work/stage-faulty" ||
		fail "obc-stage.sh does not have exactly one disk write"
	stage=$work/stage-faulty
}

idb_pin=$idb_sha
itb_pin=$itb_sha
rm -f "$work/holds" "$work/no-reboot"
wr s1 $B
wr s2 $B $I $T
wr_stop smatek $B $I $K
expect_stop "sector 64 is other-valid, not zero; run s1 first"
run_ok smatek $B $I $K
expect_out "dry run: sector 64 is other-valid, not zero; with --write this stops here (run s1 first)"
smatek_is "$work/itb.pad" "$itb_n" "smatek wrote under a live header"
expect_state 'header (sector 64): idbloader'
ok "smatek stops while sector 64 holds a header"

wr s1 $B
for m in "" TRIL WTRY other; do
	marker "$m"
	parked=$(sectors 0 16384)
	parked_marker=$(sectors 5882879 1)
	rm -f "$work/holds" "$work/no-reboot"
	wr smatek $B $I $K
	[ "$(order)" = "wrote u-boot.itb to smatek|" ] || fail "smatek order: $(order)"
	[ "$(cat "$work/holds")" = "$(printf 'hold 900\nrelease')" ] || fail "smatek did not hold and release reboots: $(cat "$work/holds")"
	expect_out "smatek before: NOT this u-boot.itb (another one or a write cut off)"
	smatek_is "$key" "$key_n" "the new u-boot.itb is not in smatek"
	[ "$(sectors $((5850112 + key_n)) $((32767 - key_n)))" = "$(zero_sha $((32767 - key_n)))" ] || fail "smatek wrote past u-boot.itb"
	guard_area "smatek with the marker \"$m\""
	expect_state 'next start: vendor chain from copy 2'
	wr smatek $B $I $K
	expect_out "smatek before: this u-boot.itb"
	guard_area "a second smatek"
	wr smatek $B $I $T
	smatek_is "$work/itb.pad" "$itb_n" "the proven u-boot.itb is not back in smatek"
	guard_area "smatek back"
	zero $((5850112 + itb_n)) 3
done
marker ""
parked_marker=$(sectors 5882879 1)
ok "smatek writes only u-boot.itb: header, body, copies 2-5 and the marker stay, whatever the marker holds; it reruns and takes the proven file back"

run_stop s2 $B $I $K
expect_stop "s2 takes the u-boot.itb $key_sha only if smatek holds it already; write it with smatek\$"
wr_stop s2 $B $I $K
smatek_is "$work/itb.pad" "$itb_n" "s2 wrote the new u-boot.itb over the proven one"
guard_area "s2 with the new u-boot.itb"
wr smatek $B $I $K
zero $((5850112 + key_n - 1)) 1
wr_stop s2 $B $I $K
expect_stop "s2 takes the u-boot.itb $key_sha only if smatek holds it already; write it with smatek\$"
guard_area "s2 with a damaged new u-boot.itb"
wr smatek $B $I $K
wr s2 $B $I $K
smatek_is "$key" "$key_n" "s2 changed the new u-boot.itb in smatek"
run_ok verify $B $I $K
expect_out "smatek: u-boot.itb"
expect_out "marker (sector 5882879): WTRY"
wr s1 $B
wr smatek $B $I $T
zero $((5850112 + itb_n)) 3
marker ""
key_pin=0000
for c in "smatek $B $I $K" "arm $B $I $K" "verify $B $I $K" "s2 $B $I $K"; do
	run_stop $c
	expect_stop "sha256 of $key is not the pinned u-boot.itb $itb_sha or 0000\$"
done
wr_stop smatek $B $I $K
key_pin=$key_sha
idb_pin=0000
wr_stop smatek $B $I $K
expect_stop "sha256 of $idb is not the pinned idbloader.img 0000"
idb_pin=$idb_sha
smatek_is "$work/itb.pad" "$itb_n" "a refused u-boot.itb was written"
ok "the new u-boot.itb: smatek, arm and verify take it, s2 only when smatek holds it whole, no other image is taken"

zero 1088 1
wr_stop smatek $B $I $K
expect_stop "ID block copy 2 on disk has no valid header; nothing written. $advice\$"
put "$work/c2h" 0 1088 1
dd if=/dev/urandom of="$loop" bs=512 seek=2000 count=1 conv=notrunc,fsync 2>/dev/null
wr_stop smatek $B $I $K
expect_stop "ID block copy 2 on disk differs from copy 1 of the backup; nothing written. $advice\$"
put "$work/backup" 2000 2000 1
wr_stop smatek "$work/bad-backup" $bb_sha $I $K
wr_stop smatek "$work/backup" 0000 $I $K
put "$work/backup" $((62 + idb_n)) $((62 + idb_n)) 1
run_ok smatek $B $I $K
expect_out "dry run: the idbloader body on disk differs; with --write this stops here"
wr_stop smatek $B $I $K
expect_stop "the idbloader body on disk differs; run s2 or way-back\$"
put "$idb" $((idb_n - 2)) $((62 + idb_n)) 1
smatek_is "$work/itb.pad" "$itb_n" "smatek wrote with a bad copy 2, backup or body"
guard_area "a refused smatek"
run_stop --write smatek $B $I $K
run_stop --write --lock "other owner" smatek $B $I $K
boot_tool=$work/boot-tool-fails
rm -f "$work/holds" "$work/no-reboot"
wr_stop smatek $B $I $K
expect_stop "$work/boot-tool-fails hold 900 failed; nothing written"
boot_tool=$work/boot-tool
smatek_is "$work/itb.pad" "$itb_n" "smatek wrote without the lock or a hold"
ok "smatek stops on a bad copy 2, backup or body, without the lock and without a hold"

for k in 1 2 $((key_n / 2)) $((key_n - 1)); do
	put "$work/itb.pad" 0 5850112 "$itb_n"
	zero $((5850112 + itb_n)) 3
	put "$key" 0 5850112 "$k"
	guard_area "the test's cut"
	arm_refuses "after a cut after $k sectors"
	wr_stop arm $B $I $T
	guard_area "arm of the old file after a cut after $k sectors"
	wr smatek $B $I $K
	expect_out "smatek before: NOT this u-boot.itb (another one or a write cut off)"
	smatek_is "$key" "$key_n" "smatek did not finish a write cut off after $k sectors"
done
for k in 0 1 $((key_n / 2)) $((key_n - 1)); do
	dd if=/dev/urandom of="$loop" bs=512 seek=$((5850112 + k)) count=1 conv=notrunc,fsync 2>/dev/null
	arm_refuses "with sector $k of smatek damaged"
	run_ok verify $B $I $K
	expect_out "smatek: NOT u-boot.itb"
	put "$key" "$k" $((5850112 + k)) 1
done
ok "a power cut at any point of the smatek write: vendor chain next, neither file arms, smatek reruns; any damaged sector stops arm"

half=$((key_n / 2))
put "$work/itb.pad" 0 5850112 "$itb_n"
fault 5850112 "$work/bin/dd if=\$src of=$loop bs=512 seek=5850112 count=$half conv=fsync,notrunc 2>/dev/null; exit 1"
rm -f "$work/holds" "$work/no-reboot"
wr_stop smatek $B $I $K
expect_stop "write of u-boot.itb to smatek failed, read the state before anything else\$"
[ "$(cat "$work/holds")" = "hold 900" ] || fail "a failed write released its hold: $(cat "$work/holds")"
stage=$production
smatek_is "$key" "$half" "the write error left no half-written file, so the test shows nothing"
arm_refuses "after a write error"
fault 5850112 "$work/bin/dd \"\$@\" || exit 1; $work/bin/dd if=/dev/urandom of=$loop bs=512 count=1 seek=$((5850112 + half)) conv=notrunc,fsync 2>/dev/null"
wr_stop smatek $B $I $K
expect_stop "read-back of u-boot.itb to smatek differs, read the state before anything else\$"
stage=$production
arm_refuses "after a bad read-back"
wr smatek $B $I $T
wr arm $B $I $T
expect_state 'next start: open chain from copy 1'
wr s1 $B
marker ""
ok "a write error or a bad read-back in the middle: STOP, the hold stays, the new file does not arm, the proven one goes back and arms"

fault 5850112 "echo \"\$*\" > $work/write-args; exec $work/bin/dd \"\$@\""
wr smatek $B $I $K
stage=$production
grep -q ' conv=fsync,notrunc$' "$work/write-args" || fail "the smatek write is not flushed: $(cat "$work/write-args")"
ok "the smatek write ends with a flush"

fault 5882879 "exit 1"
wr_stop arm $B $I $K
expect_stop "write of marker TRIL failed"
stage=$production
guard_area "arm with a failed marker write"
fault 64 "exit 1"
wr_stop arm $B $I $K
expect_stop "write of idbloader header failed"
stage=$production
expect_state 'marker (sector 5882879): TRIL'
expect_state 'next start: vendor chain from copy 2'
wr arm $B $I $K
[ "$(order)" = "wrote marker TRIL|wrote idbloader header|" ] || fail "arm order: $(order)"
expect_state 'marker (sector 5882879): TRIL'
expect_state 'next start: open chain from copy 1'
run_ok verify $B $I $K
expect_out "smatek: u-boot.itb"
run_ok verify $B $I $T
expect_out "smatek: NOT u-boot.itb"
ok "arm of the new u-boot.itb: the header is written last, a cut before it leaves the vendor chain, arm reruns"

if grep -q -- '--no-sync' "$stage"; then
	run_stop --no-sync smatek $B $I $K
	expect_stop "smatek does not take --no-sync"
	ok "smatek refuses --no-sync"
fi

wr s1 $B
wr smatek $B $I $T
wr arm $B $I $T
expect_state 'next start: open chain from copy 1'
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back after smatek"
ok "ways back after smatek: the proven u-boot.itb, and the vendor chain"

older=$work/older.img
cp "$idb" "$older"
dd if=/dev/urandom of="$older" bs=512 seek=1 count=$((idb_n - 1)) conv=notrunc 2>/dev/null
older_sha=$(sha256sum "$older" | cut -d' ' -f1)
O="$older $older_sha"
idb_pin="$older_sha $idb_sha"
fallback_idb=$idb_sha
lacks="the idbloader.img $idb_sha trains at 666 MHz on every start and needs the fallback in the u-boot.itb $key_sha; $itb_sha lacks it"
pair_refused() {
	run_stop $1 $B $I $T
	expect_stop "$lacks\$"
	wr_stop $1 $B $I $T
	expect_stop "$lacks\$"
	guard_area "a refused $1 $2"
}
park() {
	wr s1 $B
	marker "$1"
	parked=$(sectors 0 16384)
	parked_marker=$(sectors 5882879 1)
}
park ""
pair_refused s2 "on the vendor layout"
smatek_is "$work/itb.pad" "$itb_n" "a refused s2 wrote smatek"
wr_stop s2 $B $I $K
expect_stop "s2 takes the u-boot.itb $key_sha only if smatek holds it already; write it with smatek\$"
wr s2 $B $O $T
park WTRY
pair_refused s2 "over the older idbloader and the proven u-boot.itb"
wr smatek $B $O $K
pair_refused s2 "while smatek holds the fallback"
smatek_is "$key" "$key_n" "a refused s2 wrote smatek"
wr arm $B $O $K
expect_state 'next start: open chain from copy 1'
ok "s2 takes the 666 MHz idbloader only with the fallback, whatever smatek holds; the older one arms with both"

wr s1 $B
wr s2 $B $I $K
expect_state 'next start: open chain from copy 1'
park TRIL
pair_refused arm "while smatek holds the fallback"
wr smatek $B $I $T
guard_area "smatek of the proven u-boot.itb under the 666 MHz idbloader"
pair_refused arm "without the fallback in smatek"
wr_stop arm $B $I $K
expect_stop "u-boot.itb in smatek on disk differs; run smatek with the file that is meant, or way-back\$"
guard_area "arm of the fallback that smatek does not hold"
expect_state 'next start: vendor chain from copy 2'
wr smatek $B $I $K
wr arm $B $I $K
expect_state 'next start: open chain from copy 1'
ok "arm takes the 666 MHz idbloader only with the fallback, given and in smatek"

reach() {
	wr way-back $B
	wr s1 $B
	wr s2 $B $O $T
	wr s1 $B
	wr smatek $B $O $K
	wr s2 $B $I $K
	if [ "$1" = live ]; then
		marker "$2"
		return
	fi
	park "$2"
	case $1 in
	parked) ;;
	"no fallback") wr smatek $B $I $T ;;
	"cut in smatek") put "$work/itb.pad" 0 5850112 "$half" ;;
	"cut in the body") put "$older" 1 65 $((idb_n / 2)) ;;
	"cut in the body, no fallback")
		wr smatek $B $I $T
		put "$older" 1 65 $((idb_n / 2))
		;;
	esac
	expect_state 'next start: vendor chain from copy 2'
}
for m in "" TRIL WTRY; do
	for s in live parked "no fallback" "cut in smatek" "cut in the body" "cut in the body, no fallback"; do
		reach "$s" "$m"
		[ "$s" != live ] || wr s1 $B
		wr s2 $B $O $T
		expect_state 'next start: open chain from copy 1'
		run_ok verify $B $O $T
		expect_out "sectors 65-$((63 + idb_n)): idbloader"
		expect_out "sectors 0-63 and $((64 + idb_n))-1087: backup"
		expect_out "sectors 1088-16383: backup"
		expect_out "smatek: u-boot.itb"
		expect_out "marker (sector 5882879): WTRY"
		wr s1 $B
		wr arm $B $O $T
		case $s in
		live | parked | "cut in the body")
			reach "$s" "$m"
			[ "$s" != live ] || wr s1 $B
			wr s2 $B $O $K
			expect_state 'next start: open chain from copy 1'
			wr s1 $B
			wr arm $B $O $K
			;;
		esac
		reach "$s" "$m"
		wr way-back $B
		[ "$(sectors 0 16384)" = "$start" ] || fail "way-back from \"$s\", marker \"$m\""
		expect_state 'marker (sector 5882879): zero'
	done
done
idb_pin=$idb_sha
fallback_idb=none
wr s1 $B
wr s2 $B $I $T
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back after the pairs"
ok "from every state of the 666 MHz idbloader, also cut off, the ways back: the older idbloader with s2 and arm, over the proven u-boot.itb and over the fallback, and the vendor chain"

run_stop tries4 $B
wr_stop tries4 $B
regs=yes
run_ok tries4 $B
[ ! -e "$work/regs/0xff01021c" ] || fail "tries4 dry run wrote OS_REG7"
wr_stop tries4 "$work/backup" 0000
dd if=/dev/urandom of="$loop" bs=512 seek=1500 count=1 conv=notrunc,fsync 2>/dev/null
wr_stop tries4 $B
expect_stop "ID block copy 2 on disk differs from copy 1 of the backup"
zero 1088 1
wr_stop tries4 $B
expect_stop "ID block copy 2 on disk has no valid header"
[ ! -e "$work/regs/0xff01021c" ] || fail "tries4 wrote OS_REG7 with a bad backup or copy 2"
put "$work/backup" 1088 1088 1024
[ "$(sectors 0 16384)" = "$start" ] || fail "copy 2 not restored after the tries4 checks"
wr tries4 $B
[ "$(cat "$work/regs/0xff01021c")" = 0x57565404 ] || fail "tries4 value"
run_ok state
expect_out "OS_REG7: 0x57565404"
regs=no
ok "tries4: needs the registers, the backup and copy 2 checks, dry run, write and read back"

raced=$work/raced
hook() {
	cat > "$work/hook"
	chmod +x "$work/hook"
	awk -v name="$1" -v args="$2" -v path="$work/hook" '{ i = index($0, name args) } i { $0 = substr($0, 1, i - 1) path substr($0, i + length(name)); n++ } { print } END { exit n != 1 }' "$production" > "$work/stage-hooked" ||
		fail "obc-stage.sh does not have exactly one $1$2"
	stage=$work/stage-hooked
}
race() {
	cp "$1" "$raced"
	cp "$1" "$work/changed"
	dd if=/dev/urandom of="$work/changed" bs=512 seek="$2" count=1 conv=notrunc 2>/dev/null
	hook sha256sum ' "$1" | cut' <<END
#!$work/bin/sh
sum=\$($work/bin/sha256sum "\$@") || exit 1
echo "\$sum"
case \$sum in
"$(sha256sum "$1" | cut -d' ' -f1) "*) $work/bin/cat "$work/changed" > "$raced" ;;
esac
END
}
race_end() {
	stage=$production
	cmp -s "$raced" "$work/changed" || fail "$1 did not change under the command, so the test shows nothing"
}

rm -f "$work/holds" "$work/no-reboot"
for k in 64 65; do
	race "$work/backup" "$k"
	run_ok verify "$raced" $backup_sha $I $T
	race_end "sector $k of the backup of verify on the vendor layout"
	expect_out "sector 64: backup"
	expect_out "sectors 65-$((63 + idb_n)): backup"
done
wr s1 $B
race "$itb" $((itb_n - 1))
wr s2 $B $I "$raced" $itb_sha
race_end "the u-boot.itb of s2"
smatek_is "$work/itb.pad" "$itb_n" "s2 wrote a u-boot.itb that changed after its hash"
for k in 0 1 $((idb_n - 1)); do
	wr s1 $B
	race "$idb" "$k"
	wr s2 $B "$raced" $idb_sha $T
	race_end "sector $k of the idbloader of s2"
	[ "$(sectors 64 "$idb_n")" = "$(file_sectors "$idb" 0 "$idb_n")" ] || fail "s2 wrote sector $k of an idbloader that changed after its hash"
done
race "$idb" 0
run_ok state "$raced" $idb_sha
race_end "the idbloader of state"
expect_out 'header (sector 64): idbloader'
cp "$work/backup" "$work/other-header"
head -c 8 /dev/urandom > "$work/word"
for k in 64 1088; do
	dd if="$work/word" of="$work/other-header" bs=1 seek=$((k * 512 + 100)) conv=notrunc 2>/dev/null
done
oh_sha=$(sha256sum "$work/other-header" | cut -d' ' -f1)
for k in 0 $((idb_n - 1)); do
	race "$idb" "$k"
	run_ok verify "$work/other-header" $oh_sha "$raced" $idb_sha $T
	race_end "sector $k of the idbloader of verify"
	expect_out "sector 64: idbloader"
	expect_out "sectors 65-$((63 + idb_n)): idbloader"
done
for k in 0 64 $((64 + idb_n)) 3000; do
	race "$work/backup" "$k"
	run_ok verify "$raced" $backup_sha $I $T
	race_end "sector $k of the backup of verify"
	expect_out "sectors 0-63 and $((64 + idb_n))-1087: backup"
	expect_out "sectors 1088-16383: backup"
done
wr s1 $B
race "$key" $((key_n - 1))
wr smatek $B $I "$raced" $key_sha
race_end "the u-boot.itb of smatek"
smatek_is "$key" "$key_n" "smatek wrote a u-boot.itb that changed after its hash"
for k in 0 1; do
	race "$idb" "$k"
	wr smatek $B "$raced" $idb_sha $K
	race_end "sector $k of the idbloader of smatek"
done
race "$key" $((key_n - 1))
wr arm $B $I "$raced" $key_sha
race_end "the u-boot.itb of arm"
wr s1 $B
race "$work/backup" 500
wr arm "$raced" $backup_sha $I $K
race_end "the backup of arm"
for k in 0 1; do
	wr s1 $B
	race "$idb" "$k"
	wr arm $B "$raced" $idb_sha $K
	race_end "sector $k of the idbloader of arm"
	[ "$(sectors 64 "$idb_n")" = "$(file_sectors "$idb" 0 "$idb_n")" ] || fail "arm wrote sector $k of an idbloader that changed after its hash"
done
for k in 64 500; do
	race "$work/backup" "$k"
	wr way-back "$raced" $backup_sha
	race_end "sector $k of the backup of way-back"
	[ "$(sectors 0 16384)" = "$start" ] || fail "way-back wrote sector $k of a backup that changed after its hash"
done
ok "a file that changes after its hash changes nothing: every command uses the copy it hashed"

wr s1 $B
wr s2 $B $I $T
wr s1 $B
parked=$(sectors 0 16384)
parked_marker=$(sectors 5882879 1)
rm -f "$work/holds" "$work/no-reboot"
hook cat ' "$1" > "$TMP/$3"' <<END
#!$work/bin/sh
[ "\$1" = "$raced" ] || exec $work/bin/cat "\$@"
exec $work/bin/dd if="\$1" bs=512 count=700 2>/dev/null
END
for f in "$work/backup" "$idb" "$key"; do
	cp "$f" "$raced"
	truncate -s $((701 * 512)) "$raced"
	sha=$(sha256sum "$raced" | cut -d' ' -f1)
	case $f in
	"$work/backup") set -- "$raced" $sha $I $K ;;
	"$idb") set -- $B "$raced" $sha $K ;;
	*) set -- $B $I "$raced" $sha ;;
	esac
	for c in smatek arm; do
		run_stop $c "$@"
		expect_stop "sha256 of $raced is not $sha\$"
		wr_stop $c "$@"
		expect_stop "sha256 of $raced is not $sha\$"
	done
done
stage=$production
guard_area "a copy cut short"
smatek_is "$work/itb.pad" "$itb_n" "a command wrote smatek with a copy cut short"
wr way-back $B
[ "$(sectors 0 16384)" = "$start" ] || fail "way-back after the copies cut short"
ok "a copy that is not the whole file stops the command: the hash is the copy's"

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

mknod "$work/emmc" b 179 0
ln -s /dev/mmcblk0 "$work/link-name"
ln -s "$work/emmc" "$work/link-node"
for d in /dev/mmcblk0 "$work/emmc" "$work/link-name" "$work/link-node"; do
	disk_dev=$d
	for c in "--write --lock test-owner disarm" "state" "verify $B $I $T"; do
		run_on_disk $c > "$work/out" 2>&1 && fail "$c on $d with test hooks"
		expect_out "STOP: OBC_LOCK_DIR, OBC_REGS, OBC_DEVMEM, OBC_IDB_PIN, OBC_ITB_PIN, OBC_KEY_ITB_PIN, OBC_FALLBACK_IDB, OBC_BOOT_TOOL or OBC_NO_REBOOT set with $d, the eMMC; they are for tests only"
	done
done
for hook in OBC_LOCK_DIR OBC_REGS OBC_DEVMEM OBC_IDB_PIN OBC_ITB_PIN OBC_KEY_ITB_PIN OBC_FALLBACK_IDB OBC_BOOT_TOOL OBC_NO_REBOOT; do
	env -i PATH="$work/bin" OBC_DISK="$work/emmc" "$hook=x" "$work/bin/sh" "$stage" state > "$work/out" 2>&1 && fail "state on the eMMC with $hook"
	grep -q '^STOP: OBC_LOCK_DIR, .* they are for tests only$' "$work/out" || { cat "$work/out" >&2; fail "$hook alone is not refused on the eMMC"; }
done
rm "$work/emmc" "$work/link-name" "$work/link-node"
disk_dev=$loop
run_on_disk state > "$work/out" 2>&1 || { cat "$work/out" >&2; fail "the hook check stopped a loop device"; }
ok "the test hooks, also one alone, are refused on the eMMC: its name, 179:0, and symlinks to either"

echo "all $pass passed"
