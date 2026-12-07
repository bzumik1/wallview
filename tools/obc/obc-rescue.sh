#!/bin/sh
set -eu

usage() {
	cat >&2 <<'EOF'
usage: obc-rescue.sh [--run] zero64|copy1|head LOADER LOADER_SHA BACKUP BACKUP_SHA
  zero64  write one zero sector at 64, so the BootROM boots ID block copy 2
  copy1   write ID block copy 1 (sectors 64-1087) from the backup
  head    write sectors 0-16383 from the backup (GPT, ID block copies 1-5, vendor storage)
LOADER is the RKBOOT MaskROM loader for rkdeveloptool db.
BACKUP is the full eMMC image or its first 16384 sectors; --run takes only the
first 16384 sectors (8388608 bytes), cut into a file of their own.
Without --run it checks the files and prints the device commands; it never touches a device.
EOF
	exit 2
}

run=no
if [ "${1:-}" = --run ]; then
	run=yes
	shift
fi
[ $# -eq 5 ] || usage
mode=$1
loader=$2
loader_sha=$3
backup=$4
backup_sha=$5

case $mode in
zero64) sector=64 count=1 ;;
copy1) sector=64 count=1024 ;;
head) sector=0 count=16384 ;;
*) usage ;;
esac

if [ "$mode" = zero64 ]; then
	again="wait for the next window and run again; if no Maskrom device comes back within a minute, unplug and replug micro-USB before running again"
else
	again="no watchdog restarts the board after db, so unplug and replug micro-USB, then run again"
fi

rkdev=${OBC_RKDEV:-rkdeveloptool}
wait_max=${OBC_WAIT:-900}
here=$(cd "$(dirname "$0")" && pwd)

die() {
	echo "STOP: $*" >&2
	exit 1
}

sha() {
	shasum -a 256 "$1" | awk '{ print $1 }'
}

now() {
	date +%s
}

command -v "$rkdev" >/dev/null 2>&1 || die "$rkdev not found"
[ -f "$loader" ] || die "no loader $loader"
[ -f "$backup" ] || die "no backup $backup"
backup_size=$(wc -c <"$backup" | tr -d ' ')
[ "$backup_size" -ge 8388608 ] || die "backup shorter than 16384 sectors ($backup_size bytes)"
if [ "$run" = yes ] && [ "$backup_size" != 8388608 ]; then
	die "--run takes the first 16384 sectors of the backup (8388608 bytes), not $backup_size bytes: cut them with dd if=BACKUP of=HEAD bs=512 count=16384, hash HEAD and run again"
fi
[ "$(sha "$loader")" = "$loader_sha" ] || die "sha256 of $loader is not $loader_sha"
echo "loader sha256 ok"
python3 -I "$here/idb-check.py" loader "$loader" >/dev/null || die "$loader is not a valid RKBOOT loader"
echo "loader parses, crc ok"
echo "hashing the backup"
[ "$(sha "$backup")" = "$backup_sha" ] || die "sha256 of $backup is not $backup_sha"
echo "backup sha256 ok"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/obc-rescue.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
dd if="$backup" of="$tmp/head.img" bs=512 count=16384 2>/dev/null
[ "$(wc -c <"$tmp/head.img" | tr -d ' ')" = 8388608 ] || die "backup shorter than 16384 sectors"
python3 -I "$here/idb-check.py" idb "$tmp/head.img" >"$tmp/idb.txt" || {
	cat "$tmp/idb.txt" >&2
	die "the backup does not hold all five ID block copies"
}
dd if="$tmp/head.img" of="$tmp/copy1.img" bs=512 skip=64 count=1024 2>/dev/null
dd if="$tmp/head.img" of="$tmp/copy2.img" bs=512 skip=1088 count=1024 2>/dev/null
cmp -s "$tmp/copy1.img" "$tmp/copy2.img" || die "ID block copies 1 and 2 of the backup differ"
echo "backup: five ID block copies, copy 1 = copy 2"

case $mode in
zero64) dd if=/dev/zero of="$tmp/write.img" bs=512 count=1 2>/dev/null ;;
copy1) cp "$tmp/copy1.img" "$tmp/write.img" ;;
head) cp "$tmp/head.img" "$tmp/write.img" ;;
esac
write_sha=$(sha "$tmp/write.img")

echo "plan ($mode): wait for Maskrom, then"
echo "  $rkdev db $loader"
echo "  $rkdev wl $sector <$count sectors, sha256 $write_sha>, retried for up to 10 s while usbplug starts"
echo "  $rkdev rl $sector $count readback.img, compare"
echo "  $rkdev rd"

if [ "$run" = no ]; then
	echo "dry run: no device touched"
	"$rkdev" ld || true
	exit 0
fi

wait_for_maskrom() {
	limit=$(($(now) + wait_max))
	while [ "$(now)" -le "$limit" ]; do
		if "$rkdev" ld 2>/dev/null | grep -q Maskrom; then
			return 0
		fi
		sleep 0.2
	done
	return 1
}

after_write() {
	if [ "$mode" = zero64 ]; then
		die "$1 after wl succeeded ($(($(now) - t0)) s): sector 64 may be zero, so the next start may boot vendor copy 2; if the device stays listed by $rkdev ld for a minute without dropping off USB, no watchdog restarts the board, so unplug and replug micro-USB; then wait 15 minutes for SSH before running again"
	fi
	die "$1 after wl succeeded ($(($(now) - t0)) s); $again, writing the same sectors again is harmless"
}

echo "$(date '+%H:%M:%S') waiting up to $wait_max s for Maskrom"
wait_for_maskrom || die "no Maskrom device within $wait_max s"
t0=$(now)
echo "$(date '+%H:%M:%S') Maskrom found"
"$rkdev" db "$loader" || die "db failed after $(($(now) - t0)) s; $again"
wl_limit=$(($(now) + 10))
until "$rkdev" wl "$sector" "$tmp/write.img"; do
	[ "$(now)" -lt "$wl_limit" ] || die "wl failed for 10 s after db ($(($(now) - t0)) s); $again"
	sleep 0.5
done
echo "$(date '+%H:%M:%S') wl done in $(($(now) - t0)) s"
"$rkdev" rl "$sector" "$count" "$tmp/readback.img" || after_write "rl failed"
[ "$(sha "$tmp/readback.img")" = "$write_sha" ] || after_write "read-back differs from what was written"
echo "$(date '+%H:%M:%S') written and read back in $(($(now) - t0)) s: PASS"
"$rkdev" rd || echo "rd failed; the write is read back and good; if the board does not restart within a minute, unplug and replug micro-USB"
