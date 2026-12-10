#!/bin/sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/obc-rescue-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
pass=0
fail=0

ok() {
	pass=$((pass + 1))
	echo "ok   $1"
}

bad() {
	fail=$((fail + 1))
	echo "FAIL $1"
}

sha() {
	shasum -a 256 "$1" | awk '{ print $1 }'
}

cat >"$tmp/rkdev" <<'EOF'
#!/bin/sh
sim=$OBC_SIM
echo "$*" >>"$sim/calls"
case $1 in
ld)
	if [ -e "$sim/absent" ]; then
		echo "not found any devices!"
		exit 1
	fi
	if [ -e "$sim/loader" ] && [ ! -e "$sim/label-stays" ]; then
		echo "DevNo=1	Vid=0x2207,Pid=0x330d,LocationID=101	Loader"
	else
		echo "DevNo=1	Vid=0x2207,Pid=0x330d,LocationID=101	Maskrom"
	fi
	;;
db)
	[ -e "$sim/db-fails" ] && exit 1
	touch "$sim/loader"
	;;
wl)
	[ -e "$sim/loader" ] || exit 1
	if [ -s "$sim/wl-fails" ]; then
		left=$(cat "$sim/wl-fails")
		[ "$left" = 0 ] || {
			echo $((left - 1)) >"$sim/wl-fails"
			exit 1
		}
	fi
	dd if="$3" of="$sim/disk" bs=512 seek="$2" conv=notrunc 2>/dev/null
	if [ -e "$sim/wl-corrupts" ]; then
		printf 'X' | dd of="$sim/disk" bs=1 seek=$(($2 * 512)) conv=notrunc 2>/dev/null
	fi
	;;
rl)
	[ -e "$sim/loader" ] || exit 1
	[ -e "$sim/rl-fails" ] && exit 1
	dd if="$sim/disk" of="$4" bs=512 skip="$2" count="$3" 2>/dev/null
	;;
rd)
	[ -e "$sim/rd-fails" ] && exit 1
	rm -f "$sim/loader"
	;;
*)
	exit 1
	;;
esac
EOF
chmod +x "$tmp/rkdev"

python3 -I - "$tmp/backup.img" <<'EOF'
import os, sys
data = bytearray(os.urandom(16384 * 512))
for n in (64, 1088, 2112, 3136, 4160):
    data[n * 512:n * 512 + 4] = b"RKNS"
data[1088 * 512:2112 * 512] = data[64 * 512:1088 * 512]
open(sys.argv[1], "wb").write(data)
EOF
printf 'RKBOOT' >"$tmp/loader.bin"
backup_sha=$(sha "$tmp/backup.img")

new_sim() {
	rm -rf "$tmp/sim"
	mkdir "$tmp/sim"
	dd if=/dev/urandom of="$tmp/sim/disk" bs=512 count=20000 2>/dev/null
	cp "$tmp/sim/disk" "$tmp/sim/disk.before"
	: >"$tmp/sim/calls"
}

rescue() {
	OBC_SIM=$tmp/sim OBC_RKDEV=$tmp/rkdev OBC_WAIT=${WAIT:-5} sh "$here/obc-rescue.sh" "$@" >"$tmp/out" 2>&1
}

idb_check_loader_stub() {
	mkdir -p "$tmp/tools"
	cp "$here/obc-rescue.sh" "$tmp/tools/"
	cat >"$tmp/tools/idb-check.py" <<'EOF'
import subprocess, sys
if sys.argv[1] == "loader":
    sys.exit(0 if open(sys.argv[2], "rb").read(6) == b"RKBOOT" else 1)
sys.exit(subprocess.call([sys.executable, "-I", sys.argv[0].replace("tools/idb-check.py", "real-idb-check.py")] + sys.argv[1:]))
EOF
	cp "$here/idb-check.py" "$tmp/real-idb-check.py"
	here=$tmp/tools
}

idb_check_loader_stub
loader_sha=$(sha "$tmp/loader.bin")

new_sim
if rescue zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'dry run' "$tmp/out" &&
	cmp -s "$tmp/sim/disk" "$tmp/sim/disk.before" && ! grep -qE '^(db|wl|rl|rd)' "$tmp/sim/calls"; then
	ok "dry run touches no device"
else
	bad "dry run touches no device"
fi

for mode in zero64 copy1 head; do
	new_sim
	case $mode in
	zero64) dd if=/dev/zero of="$tmp/want" bs=512 count=1 2>/dev/null; start=64 count=1 ;;
	copy1) dd if="$tmp/backup.img" of="$tmp/want" bs=512 skip=64 count=1024 2>/dev/null; start=64 count=1024 ;;
	head) cp "$tmp/backup.img" "$tmp/want"; start=0 count=16384 ;;
	esac
	if rescue --run "$mode" "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q PASS "$tmp/out"; then
		dd if="$tmp/sim/disk" of="$tmp/got" bs=512 skip="$start" count="$count" 2>/dev/null
		dd if="$tmp/sim/disk" of="$tmp/rest-after" bs=512 skip=$((start + count)) 2>/dev/null
		dd if="$tmp/sim/disk.before" of="$tmp/rest-before" bs=512 skip=$((start + count)) 2>/dev/null
		dd if="$tmp/sim/disk" of="$tmp/low-after" bs=512 count="$start" 2>/dev/null
		dd if="$tmp/sim/disk.before" of="$tmp/low-before" bs=512 count="$start" 2>/dev/null
		if cmp -s "$tmp/got" "$tmp/want" && cmp -s "$tmp/rest-after" "$tmp/rest-before" && cmp -s "$tmp/low-after" "$tmp/low-before" &&
			[ "$(grep -c '^db ' "$tmp/sim/calls")" = 1 ] && [ "$(grep -c '^wl ' "$tmp/sim/calls")" = 1 ] && tail -1 "$tmp/sim/calls" | grep -q '^rd'; then
			ok "$mode writes exactly sectors $start-$((start + count - 1)) and reads them back"
		else
			bad "$mode writes exactly sectors $start-$((start + count - 1)) and reads them back"
		fi
	else
		cat "$tmp/out"
		bad "$mode run"
	fi
done

new_sim
if ! rescue --run copy1 "$tmp/loader.bin" 0000 "$tmp/backup.img" "$backup_sha" && grep -q 'STOP: sha256 of' "$tmp/out" && [ ! -s "$tmp/sim/calls" ]; then
	ok "wrong loader hash stops before any device command"
else
	bad "wrong loader hash stops before any device command"
fi

new_sim
if ! rescue --run copy1 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" 0000 && grep -q 'STOP: sha256 of' "$tmp/out" && [ ! -s "$tmp/sim/calls" ]; then
	ok "wrong backup hash stops before any device command"
else
	bad "wrong backup hash stops before any device command"
fi

cp "$tmp/backup.img" "$tmp/backup-bad.img"
printf 'XXXX' | dd of="$tmp/backup-bad.img" bs=1 seek=$((2112 * 512)) conv=notrunc 2>/dev/null
new_sim
if ! rescue --run copy1 "$tmp/loader.bin" "$loader_sha" "$tmp/backup-bad.img" "$(sha "$tmp/backup-bad.img")" && grep -q 'five ID block copies' "$tmp/out" && [ ! -s "$tmp/sim/calls" ]; then
	ok "a backup without five ID block copies stops"
else
	bad "a backup without five ID block copies stops"
fi

cp "$tmp/backup.img" "$tmp/backup-diff.img"
printf 'Y' | dd of="$tmp/backup-diff.img" bs=1 seek=$((1500 * 512)) conv=notrunc 2>/dev/null
new_sim
if ! rescue --run copy1 "$tmp/loader.bin" "$loader_sha" "$tmp/backup-diff.img" "$(sha "$tmp/backup-diff.img")" && grep -q 'copies 1 and 2 of the backup differ' "$tmp/out" && [ ! -s "$tmp/sim/calls" ]; then
	ok "a backup whose copies 1 and 2 differ stops"
else
	bad "a backup whose copies 1 and 2 differ stops"
fi

new_sim
touch "$tmp/sim/wl-corrupts"
if ! rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'read-back differs' "$tmp/out" && ! grep -q '^rd' "$tmp/sim/calls"; then
	ok "a bad read-back stops without rd"
else
	bad "a bad read-back stops without rd"
fi

new_sim
touch "$tmp/sim/label-stays"
if rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q PASS "$tmp/out" && tail -1 "$tmp/sim/calls" | grep -q '^rd'; then
	ok "a device still labelled Maskrom after db is written"
else
	bad "a device still labelled Maskrom after db is written"
fi

new_sim
echo 2 >"$tmp/sim/wl-fails"
if rescue --run copy1 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q PASS "$tmp/out" && [ "$(grep -c '^wl ' "$tmp/sim/calls")" = 3 ]; then
	ok "wl is retried while usbplug starts"
else
	bad "wl is retried while usbplug starts"
fi

new_sim
echo 1000 >"$tmp/sim/wl-fails"
if ! rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'wl failed for 10 s.*wait for the next window' "$tmp/out" && ! grep -qE '^(rl|rd)' "$tmp/sim/calls"; then
	ok "wl that never works stops after 10 s without rl or rd"
else
	bad "wl that never works stops after 10 s without rl or rd"
fi

new_sim
touch "$tmp/sim/rl-fails"
if ! rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'stays listed by .* ld for a minute without dropping off USB.*unplug and replug micro-USB; then wait 15 minutes for SSH' "$tmp/out" && ! grep -q '^rd' "$tmp/sim/calls"; then
	ok "zero64: a failed rl after wl says to replug if no watchdog restarts the board, then SSH"
else
	bad "zero64: a failed rl after wl says to replug if no watchdog restarts the board, then SSH"
fi

new_sim
touch "$tmp/sim/rl-fails"
if ! rescue --run copy1 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'unplug and replug micro-USB, then run again, writing the same sectors again is harmless' "$tmp/out" && ! grep -q '^rd' "$tmp/sim/calls"; then
	ok "copy1: a failed rl after wl says to replug and run again"
else
	bad "copy1: a failed rl after wl says to replug and run again"
fi

new_sim
touch "$tmp/sim/db-fails"
if ! rescue --run copy1 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'db failed.*unplug and replug micro-USB, then run again' "$tmp/out" && ! grep -q 'next window' "$tmp/out"; then
	ok "copy1: a failed db says to replug, not to wait for a window"
else
	bad "copy1: a failed db says to replug, not to wait for a window"
fi

new_sim
echo 1000 >"$tmp/sim/wl-fails"
if ! rescue --run head "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'wl failed for 10 s.*unplug and replug micro-USB, then run again' "$tmp/out" && ! grep -q 'next window' "$tmp/out"; then
	ok "head: wl that never works says to replug, not to wait for a window"
else
	bad "head: wl that never works says to replug, not to wait for a window"
fi

new_sim
touch "$tmp/sim/db-fails"
if ! rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'db failed' "$tmp/out" && ! grep -q '^wl' "$tmp/sim/calls"; then
	ok "a failed db stops before any write"
else
	bad "a failed db stops before any write"
fi

new_sim
touch "$tmp/sim/absent"
if ! WAIT=1 rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q 'no Maskrom device' "$tmp/out" && ! grep -qE '^(db|wl)' "$tmp/sim/calls"; then
	ok "no device: stops after the wait"
else
	bad "no device: stops after the wait"
fi

new_sim
touch "$tmp/sim/rd-fails"
if rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && grep -q PASS "$tmp/out" &&
	grep -q 'rd failed.*unplug and replug micro-USB' "$tmp/out" && ! grep -q 'plug power cycle' "$tmp/out"; then
	ok "a failed rd after PASS says to replug micro-USB"
else
	bad "a failed rd after PASS says to replug micro-USB"
fi

cp "$tmp/backup.img" "$tmp/backup-full.img"
dd if=/dev/urandom bs=512 count=64 2>/dev/null >>"$tmp/backup-full.img"
full_sha=$(sha "$tmp/backup-full.img")
new_sim
if ! rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup-full.img" "$full_sha" &&
	grep -q 'STOP: --run takes the first 16384 sectors of the backup (8388608 bytes), not 8421376 bytes' "$tmp/out" &&
	! grep -q 'hashing the backup' "$tmp/out" && [ ! -s "$tmp/sim/calls" ]; then
	ok "--run with more than the first 16384 sectors stops before hashing and before any device command"
else
	bad "--run with more than the first 16384 sectors stops before hashing and before any device command"
fi

head -c 4194304 "$tmp/backup.img" >"$tmp/backup-short.img"
new_sim
if ! rescue --run zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup-short.img" "$(sha "$tmp/backup-short.img")" &&
	grep -q 'STOP: backup shorter than 16384 sectors (4194304 bytes)' "$tmp/out" && ! grep -q 'cut them' "$tmp/out" && [ ! -s "$tmp/sim/calls" ]; then
	ok "a backup shorter than 16384 sectors stops with its own message"
else
	bad "a backup shorter than 16384 sectors stops with its own message"
fi

new_sim
if rescue zero64 "$tmp/loader.bin" "$loader_sha" "$tmp/backup-full.img" "$full_sha" && grep -q 'dry run' "$tmp/out" &&
	! grep -qE '^(db|wl|rl|rd)' "$tmp/sim/calls"; then
	ok "the dry run takes the full image"
else
	bad "the dry run takes the full image"
fi

new_sim
if ! rescue --run other "$tmp/loader.bin" "$loader_sha" "$tmp/backup.img" "$backup_sha" && [ ! -s "$tmp/sim/calls" ]; then
	ok "unknown mode refused"
else
	bad "unknown mode refused"
fi

echo "$pass passed, $fail failed"
[ "$fail" = 0 ]
