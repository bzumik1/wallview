#!/bin/bash
set -euo pipefail

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
SOURCE=$WALLVIEW/initramfs/state/wallview-state.c
READER_COMMIT=b51cd8b89e02107e987a9ea6df2ae8fb8b337a13
LOADER_COMMIT=402160a2c3bcef488cae00e50ee26ca9b9680865
BUSYBOX=$(command -v busybox)
MIB=1048576
DISK_SECTORS=15269888
LOCK_TIMEOUT_TEST=${LOCK_TIMEOUT_TEST:-1}
LAYOUT="uboot 16384 8192
trust 24576 8192
misc 32768 8192
resource 40960 32768
kernel 73728 65536
boot 139264 65536
recovery 204800 131072
backup 335872 229376
security 565248 8192
cache 573440 786432
system 1359872 3145728
metadata 4505600 32768
vendor 4538368 786432
oem 5324800 524288
frp 5849088 1024
smatek 5850112 32768
keypart 5882880 512
STSN 5883392 512
stback 5883904 2097152
userdata 7981056 7288799"

CMD_a="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60 release=a"
CMD_b="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60 release=b"
CMD_legacy="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=180 legacy"
CMD_golden="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=180 golden"
CMDLINE_LEGACY="$CMD_legacy wallview.slot=primary"
CMDLINE_GOLDEN="$CMD_golden wallview.slot=golden"
CMDLINE_A="rauc.slot=A $CMD_a wallview.slot=primary"
CMDLINE_B="rauc.slot=B $CMD_b wallview.slot=primary"

work=$(mktemp -d -p /var/tmp wallview-state-test.XXXXXX)
loops=()
dm_name=""
holder=""
cleanup() {
	set +e
	[ -z "$holder" ] || sudo kill "$holder" 2>/dev/null
	[ -z "$dm_name" ] || sudo dmsetup remove "$dm_name"
	for ((i = ${#loops[@]} - 1; i >= 0; i--)); do
		sudo losetup -d "${loops[i]}"
	done
	sudo rm -rf "$work"
}
trap cleanup EXIT

passed=0
failed=0
failures=()
ok() {
	passed=$((passed + 1))
	echo "ok   $1"
}
not_ok() {
	failed=$((failed + 1))
	failures+=("$1")
	echo "FAIL $1"
	[ -z "${2:-}" ] || echo "     $2"
}
check() {
	local label=$1
	shift
	if "$@"; then ok "$label"; else not_ok "$label"; fi
}
section() {
	echo
	echo "== $1"
}

for name in misc backup cache system metadata stback; do
	if grep -qsx "PARTNAME=$name" /sys/class/block/*/uevent; then
		echo "a block device with PARTNAME=$name already exists in this VM, the test needs the names to itself" >&2
		exit 1
	fi
done

section "build"
cc -O2 -s -static -Wall -Wextra -Werror -o "$work/wallview-state" "$SOURCE"
git -C "$WALLVIEW" show "$READER_COMMIT:initramfs/state/wallview-state.c" > "$work/previous.c"
cc -O2 -static -Wall -Wextra -Werror -o "$work/previous" "$work/previous.c"
sed "s|@SOURCE@|$SOURCE|" > "$work/io-fault.c" <<'EOF'
#include "@SOURCE@"

ssize_t __real_pwrite(int fd, const void *buffer, size_t count, off_t offset);

ssize_t __wrap_pwrite(int fd, const void *buffer, size_t count, off_t offset)
{
	static long record_writes;

	if (fd == partitions[METADATA].write_fd && getenv("DROP_RECORD_WRITE"))
		return count;
	if (fd == partitions[METADATA].write_fd && ++record_writes == environment_number("FAIL_RECORD_WRITE")) {
		errno = EIO;
		return -1;
	}
	return __real_pwrite(fd, buffer, count, offset);
}

ssize_t __real_pread(int fd, void *buffer, size_t count, off_t offset);

ssize_t __wrap_pread(int fd, void *buffer, size_t count, off_t offset)
{
	static int attempts[RECORD_COPIES];
	static long failures[RECORD_COPIES];
	unsigned int bit = offset == 0 ? 1 : 2;

	if (fd == partitions[METADATA].read_fd && getenv("SHORT_RECORD_READ")) {
		if (count == RECORD_SIZE && __real_pread(fd, buffer, count, offset) == RECORD_SIZE)
			return RECORD_SIZE / 2;
		errno = EIO;
		return -1;
	}
	if (fd == partitions[METADATA].read_fd && count == RECORD_SIZE &&
	    (((environment_number("FAIL_RECORD_READ") & bit) && (!write_count || !getenv("HEAL_ON_WRITE")) &&
	      (!getenv("FAIL_FIRST_RECORD_READS") || ++failures[bit - 1] <= environment_number("FAIL_FIRST_RECORD_READS"))) ||
	     ((environment_number("RETRY_RECORD_READ") & bit) && ++attempts[bit - 1] < RECORD_READ_ATTEMPTS))) {
		if (getenv("SLOW_RECORD_READ_MS")) {
			long delay = environment_number("SLOW_RECORD_READ_MS");
			struct timespec pause = { .tv_sec = delay / 1000, .tv_nsec = delay % 1000 * 1000000L };

			nanosleep(&pause, NULL);
			fprintf(stderr, "slow failed read of copy %u\n", bit - 1);
		}
		errno = EIO;
		return -1;
	}
	return __real_pread(fd, buffer, count, offset);
}
EOF
cc -O2 -static -Wall -Wextra -Werror -Wl,--wrap=pread,--wrap=pwrite -o "$work/io-fault" "$work/io-fault.c"
sed "s|@SOURCE@|$SOURCE|" > "$work/digest.c" <<'EOF'
#define main wallview_state_main
#include "@SOURCE@"
#undef main

int main(int argc, char **argv)
{
	static const size_t steps[] = { 1, 63, 64, 65, 127, 4096, 100000 };
	struct digest first, second;
	uint8_t sha1_out[SHA1_SIZE], sha256_out[SHA256_SIZE];
	uint8_t *data = NULL;
	size_t size = 0, capacity = 0, offset = 0, step = 0;
	FILE *input;

	if (argc != 2 || !(input = fopen(argv[1], "rb")))
		return 2;
	for (;;) {
		if (size == capacity) {
			capacity = capacity ? capacity * 2 : 65536;
			data = realloc(data, capacity);
			if (!data)
				return 2;
		}
		size_t count = fread(data + size, 1, capacity - size, input);
		if (count == 0)
			break;
		size += count;
	}
	fclose(input);
	sha1_init(&first);
	sha256_init(&second);
	while (offset < size) {
		size_t take = steps[step++ % (sizeof(steps) / sizeof(steps[0]))];
		if (take > size - offset)
			take = size - offset;
		digest_update(&first, data + offset, take);
		digest_update(&second, data + offset, take);
		offset += take;
	}
	digest_final(&first, sha1_out);
	digest_final(&second, sha256_out);
	for (int i = 0; i < SHA1_SIZE; i++)
		printf("%02x", sha1_out[i]);
	putchar(' ');
	for (int i = 0; i < SHA256_SIZE; i++)
		printf("%02x", sha256_out[i]);
	printf(" %08x\n", crc32_ieee(data, size));
	return 0;
}
EOF
cc -O2 -Wall -Wextra -Werror -o "$work/digest" "$work/digest.c"
sed "s|@SOURCE@|$SOURCE|" > "$work/unit.c" <<'EOF'
#define main wallview_state_main
#include "@SOURCE@"
#undef main

int main(int argc, char **argv)
{
	struct stat status;

	for (int i = 0; i < TARGETS; i++) {
		partitions[i].read_fd = -1;
		partitions[i].write_fd = -1;
	}
	if (argc == 4 && !strcmp(argv[1], "hooks")) {
		partitions[METADATA].disk_number = makedev((unsigned int)strtoul(argv[2], NULL, 10), (unsigned int)strtoul(argv[3], NULL, 10));
		load_test_hooks();
		printf("%ld %ld %ld\n", cut_after_write, corrupt_readback_of_write, drop_write);
		return 0;
	}
	if (argc == 2 && !strcmp(argv[1], "backup-writable")) {
		printf("%d", write_allowed(BACKUP, 0, SECTOR_SIZE));
		golden_writable = 1;
		printf(" %d %d\n", write_allowed(BACKUP, 0, SECTOR_SIZE), write_allowed(BACKUP, BOOT_AREA - SECTOR_SIZE, 2 * SECTOR_SIZE));
		return 0;
	}
	if (argc == 4 && !strcmp(argv[1], "open") && !stat(argv[3], &status)) {
		snprintf(partitions[METADATA].device, sizeof(partitions[METADATA].device), "%s", argv[2]);
		partitions[METADATA].device_number = status.st_rdev;
		open_partition(METADATA, 0);
		puts("opened");
		return 0;
	}
	return 2;
}
EOF
cc -O2 -Wall -Wextra -Werror -o "$work/unit" "$work/unit.c"
ok "wallview-state builds with cc -O2 -s -static -Wall -Wextra -Werror"

cat > "$work/ns.py" <<'EOF'
import os
import sys

boottime, cmdline, *command = sys.argv[1:]
if boottime != "-":
    os.unshare(os.CLONE_NEWTIME)
    with open("/proc/uptime") as uptime:
        now = int(float(uptime.read().split()[0]))
    with open("/proc/self/timens_offsets", "w") as offsets:
        offsets.write(f"boottime {int(boottime) - now} 0")
os.execvp("unshare", ["unshare", "-m", "sh", "-c", 'mount --bind "$0" /proc/cmdline && exec "$@"', cmdline] + command)
EOF

cat > "$work/record.py" <<'EOF'
import struct
import sys
import zlib

RESERVED = [15, 18, 19, 122, 123] + list(range(260, 508))
FIELDS = {"primary": 12, "flags": 13, "repair": 14, "slot_a": 16, "slot_b": 120}


def load(path):
    with open(path, "rb") as source:
        data = source.read(8192)
    return [bytearray(data[0:512]), bytearray(data[4096:4608])]


def crc_ok(record):
    return zlib.crc32(bytes(record[0:508])) == struct.unpack_from("<I", record, 508)[0]


def valid(record):
    return record[0:4] == b"WVAB" and struct.unpack_from("<H", record, 4)[0] == 1 and crc_ok(record)


def sequence(record):
    return struct.unpack_from("<I", record, 8)[0]


def newer(candidate, current):
    return 0 < (candidate - current) & 0xFFFFFFFF < 0x80000000


def winner(copies):
    best = None
    for index, record in enumerate(copies):
        if valid(record) and (best is None or newer(sequence(record), sequence(copies[best]))):
            best = index
    return best


def seal(record):
    struct.pack_into("<I", record, 508, zlib.crc32(bytes(record[0:508])))


def content(record):
    return bytes(record[0:8]) + bytes(record[12:508])


def write(record, index, path):
    with open(path, "wb") as out:
        out.write(bytes(record))
    print(index * 4096)


def main():
    command = sys.argv[1]
    copies = load(sys.argv[2])
    best = winner(copies)
    if command == "show":
        print(" ".join(str(sequence(r)) if valid(r) else "invalid" for r in copies), "winner", best)
    elif command == "newer":
        record = bytearray(copies[best])
        struct.pack_into("<H", record, 6, 7)
        record[13] |= 0xf0
        for offset in RESERVED:
            record[offset] = (offset * 7 + 3) & 0xFF
        struct.pack_into("<I", record, 8, sequence(record) + 1)
        seal(record)
        write(record, 1 - best, sys.argv[3])
    elif command == "preserved":
        before = load(sys.argv[3])
        old = before[winner(before)]
        new = copies[best]
        same = all(old[o] == new[o] for o in RESERVED + [6, 7]) and new[13] & 0xF0 == old[13] & 0xF0
        sys.exit(0 if same and struct.unpack_from("<H", new, 6)[0] == 7 else 1)
    elif command == "format":
        for index in range(2):
            record = bytearray(copies[index])
            if record[0:4] == b"WVAB":
                struct.pack_into("<H", record, 4, int(sys.argv[3]))
                seal(record)
                copies[index] = record
        with open(sys.argv[4], "wb") as out:
            out.write(bytes(copies[0]) + bytes(4096 - 512) + bytes(copies[1]))
    elif command == "wrap":
        records = []
        for value, version in ((0xFFFFFFFF, b"old"), (0, b"new")):
            record = bytearray(copies[best])
            struct.pack_into("<I", record, 8, value)
            record[124:148] = version.ljust(24, b"\0")
            seal(record)
            records.append(record)
        with open(sys.argv[3], "wb") as out:
            out.write(bytes(records[0]) + bytes(4096 - 512) + bytes(records[1]))
    elif command == "mirrored":
        same = all(valid(record) for record in copies) and content(copies[0]) == content(copies[1])
        sys.exit(0 if same and sequence(copies[best]) == (sequence(copies[1 - best]) + 1) & 0xFFFFFFFF else 1)
    elif command == "edit":
        copies = [bytearray(copies[best]), bytearray(copies[best])]
        for argument in ["newest=0"] + sys.argv[4:]:
            name, value = argument.split("=")
            targets, name = ([int(name[0])], name[2:]) if name[1] == ":" else ([0, 1], name)
            if name == "newest":
                for index in targets:
                    struct.pack_into("<I", copies[index], 8, 101 if index == int(value) else 100)
                continue
            for index in targets:
                copies[index][FIELDS[name]] = int(value)
        for record in copies:
            seal(record)
        with open(sys.argv[3], "wb") as out:
            out.write(bytes(copies[0]) + bytes(4096 - 512) + bytes(copies[1]))
    elif command == "repair-flags":
        record = bytearray(copies[best])
        record[13] |= 0x02
        record[14] = 2
        struct.pack_into("<I", record, 8, sequence(record) + 1)
        seal(record)
        write(record, 1 - best, sys.argv[3])


main()
EOF

section "SHA-1, SHA-256 and CRC-32 against published test vectors"
digest_vector() {
	local label=$1 expected=$2 actual
	actual=$("$work/digest" "$work/vector")
	if [ "$actual" = "$expected" ]; then ok "$label"; else not_ok "$label" "got $actual"; fi
}
printf '' > "$work/vector"
digest_vector "empty message" "da39a3ee5e6b4b0d3255bfef95601890afd80709 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 00000000"
printf 'abc' > "$work/vector"
digest_vector "\"abc\"" "a9993e364706816aba3e25717850c26c9cd0d89d ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad 352441c2"
printf 'abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq' > "$work/vector"
digest_vector "448-bit message" "84983e441c3bd26ebaae4aa1f95129e5e54670f1 248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1 $(python3 -I -c 'import sys, zlib; print("%08x" % zlib.crc32(open(sys.argv[1], "rb").read()))' "$work/vector")"
printf 'abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu' > "$work/vector"
digest_vector "896-bit message" "a49b2446a02c645bf419f995b67091253a04a259 cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1 $(python3 -I -c 'import sys, zlib; print("%08x" % zlib.crc32(open(sys.argv[1], "rb").read()))' "$work/vector")"
head -c 1000000 /dev/zero | tr '\0' a > "$work/vector"
digest_vector "one million 'a'" "34aa973cd4c4daa4f61eeb2bdbad27316534016f cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0 $(python3 -I -c 'import sys, zlib; print("%08x" % zlib.crc32(open(sys.argv[1], "rb").read()))' "$work/vector")"
printf '123456789' > "$work/vector"
check "CRC-32 check value of \"123456789\" is cbf43926" [ "$("$work/digest" "$work/vector" | cut -d' ' -f3)" = cbf43926 ]
printf 'The quick brown fox jumps over the lazy dog' > "$work/vector"
check "CRC-32 of the quick brown fox is 414fa339" [ "$("$work/digest" "$work/vector" | cut -d' ' -f3)" = 414fa339 ]
for size in 1 55 56 63 64 65 119 120 4095 1000003; do
	head -c "$size" /dev/urandom > "$work/vector"
	expected="$(sha1sum < "$work/vector" | cut -d' ' -f1) $(sha256sum < "$work/vector" | cut -d' ' -f1) $(python3 -I -c 'import sys, zlib; print("%08x" % zlib.crc32(open(sys.argv[1], "rb").read()))' "$work/vector")"
	digest_vector "random $size bytes against sha1sum, sha256sum and zlib" "$expected"
done

section "boot images"
make_boot() {
	local dir=$work/img-$1
	mkdir -p "$dir/ramdisk/boot"
	head -c 3000 /dev/urandom > "$dir/ramdisk/boot/wallview.dtb"
	(cd "$dir/ramdisk" && find . | cpio -o -H newc --owner=0:0 --quiet | gzip -9) > "$dir/initrd"
	head -c "$2" /dev/urandom > "$dir/kernel"
	head -c 2000 /dev/urandom > "$dir/vendor.dtb"
	python3 -I "$WALLVIEW/tools/mkbootimg.py" --kernel "$dir/kernel" --ramdisk "$dir/initrd" --dtb "$dir/vendor.dtb" \
		--cmdline "$3" --output "$work/$1.img" > /dev/null
}
make_slot() {
	truncate -s $((64 * MIB)) "$work/$2.slot"
	dd if="$work/$1.img" of="$work/$2.slot" conv=notrunc status=none
	head -c $((512 * 1024)) /dev/urandom >> "$work/$2.slot"
}
patch_u32() {
	python3 -I -c 'import struct, sys; d = bytearray(open(sys.argv[1], "rb").read()); struct.pack_into("<I", d, int(sys.argv[2]), int(sys.argv[3])); open(sys.argv[1], "wb").write(d)' "$1" "$2" "$3"
}
length_of() { stat -c %s "$work/$1"; }
sha_of() { sha256sum < "$work/$1" | cut -d' ' -f1; }

make_boot a 2500000 "$CMD_a"
make_boot b 2700000 "$CMD_b"
make_boot legacy 2200000 "$CMD_legacy"
make_boot golden 1800000 "$CMD_golden"
make_boot hasslot 1000000 "rauc.slot=B $CMD_a"
make_boot longcmd 1000000 "$(printf 'x%.0s' $(seq 1 505))"
cp "$work/a.img" "$work/badid.img"
python3 -I -c 'import sys; d = bytearray(open(sys.argv[1], "rb").read()); d[2048 + 100] ^= 0xFF; open(sys.argv[1], "wb").write(d)' "$work/badid.img"
cp "$work/a.img" "$work/badpage.img"
patch_u32 "$work/badpage.img" 36 4096
cp "$work/a.img" "$work/huge.img"
patch_u32 "$work/huge.img" 8 $((70 * MIB))
cp "$work/a.img" "$work/nokernel.img"
patch_u32 "$work/nokernel.img" 8 0
make_slot a a
make_slot b b
make_slot b a2
make_slot badid badid
for image in a b legacy golden; do
	ok "$image.img: $(length_of "$image.img") bytes"
done

section "partition table"
make_disk() {
	truncate -s $((DISK_SECTORS * 512)) "$1"
	{
		echo "label: gpt"
		while read -r name start size; do
			echo "start=$start, size=$size, name=$name"
		done <<< "$2"
	} | sfdisk --quiet "$1"
}
attach() {
	local variable=$1 device
	shift
	device=$(sudo losetup -f --show "$@")
	loops+=("$device")
	printf -v "$variable" '%s' "$device"
}
detach() {
	local kept=() item
	sudo losetup -d "$1"
	for item in "${loops[@]}"; do
		[ "$item" = "$1" ] || kept+=("$item")
	done
	loops=("${kept[@]}")
}
wait_partitions() {
	for _ in $(seq 1 100); do
		if [ -b "${1}p$2" ]; then
			udevadm settle -t 10 2>/dev/null || true
			return 0
		fi
		sleep 0.1
	done
	echo "partitions of $1 did not appear" >&2
	exit 1
}

cmdline=$CMDLINE_LEGACY
boottime=3600
fault_env=()
cmdline_file() {
	local file
	file=$work/cmdline-$(printf '%s' "$cmdline" | sha1sum | cut -c1-16)
	if [ ! -f "$file" ]; then
		printf '%s\n' "$cmdline" > "$file.$BASHPID"
		mv "$file.$BASHPID" "$file"
	fi
	echo "$file"
}
state() {
	local file
	file=$(cmdline_file)
	sudo env "${fault_env[@]}" python3 -I "$work/ns.py" "$boottime" "$file" "$work/${state_tool:-wallview-state}" "$@"
}
run() {
	local expected=$1 label=$2 status=0
	shift 2
	state "$@" > "$work/out" 2> "$work/err" || status=$?
	if [ "$status" = "$expected" ]; then
		ok "$label"
	else
		not_ok "$label" "exit $status, expected $expected: $(head -c 400 "$work/err") $(head -c 200 "$work/out")"
	fi
}
run_says() {
	local expected=$1 label=$2 text=$3 status=0
	shift 3
	state "$@" > "$work/out" 2> "$work/err" || status=$?
	if [ "$status" = "$expected" ] && grep -qF -- "$text" "$work/err" "$work/out"; then
		ok "$label"
	else
		not_ok "$label" "exit $status (expected $expected), wanted '$text': $(head -c 400 "$work/err") $(head -c 200 "$work/out")"
	fi
}
value() { sed -n "s/^$1=//p" "$work/status"; }
expect_values() {
	local label=$1 pair key mismatch=""
	shift
	if ! state status > "$work/status" 2> "$work/status.err"; then
		not_ok "$label" "status failed: $(cat "$work/status.err")"
		return
	fi
	for pair in "$@"; do
		key=${pair%%=*}
		[ "$(value "$key")" = "${pair#*=}" ] || mismatch="$mismatch $key=$(value "$key") (want ${pair#*=})"
	done
	if [ -z "$mismatch" ]; then ok "$label"; else not_ok "$label" "$mismatch"; fi
}
output_is() {
	local label=$1 expected=$2 status=0 actual
	shift 2
	actual=$(state "$@" 2> "$work/err") || status=$?
	if [ "$status" = 0 ] && [ "$actual" = "$expected" ]; then ok "$label"; else not_ok "$label" "exit $status, output '$actual', expected '$expected': $(cat "$work/err")"; fi
}

for variant in wrong-start wrong-size missing; do
	case $variant in
	wrong-start) layout=${LAYOUT/misc 32768 8192/misc 32776 8184} want="partition misc" ;;
	wrong-size) layout=${LAYOUT/metadata 4505600 32768/metadata 4505600 32760} want="partition metadata" ;;
	missing) layout=${LAYOUT/backup 335872/backup0 335872} want="partition backup found 0 times" ;;
	esac
	make_disk "$work/$variant.img" "$layout"
	attach other -P "$work/$variant.img"
	wait_partitions "$other" 20
	run_says 1 "refused: $variant" "$want" status
	run_says 1 "refused for a writer too: $variant" "$want" --admin init
	detach "$other"
	rm -f "$work/$variant.img"
done

make_disk "$work/split.img" "${LAYOUT/stback 5883904/stback0 5883904}"
truncate -s $((7981056 * 512 + MIB)) "$work/stback-only.img"
printf 'label: gpt\nstart=5883904, size=2097152, name=stback\n' | sfdisk --quiet "$work/stback-only.img"
attach other -P "$work/split.img"
wait_partitions "$other" 20
attach second -P "$work/stback-only.img"
wait_partitions "$second" 1
run_says 1 "refused: a partition on another disk" "partition stback is not on the disk of partition misc" status
detach "$second"
detach "$other"
rm -f "$work/split.img" "$work/stback-only.img"

make_disk "$work/disk.img" "$LAYOUT"
attach disk -P "$work/disk.img"
wait_partitions "$disk" 20
P_MISC=${disk}p3
P_BACKUP=${disk}p8
P_CACHE=${disk}p10
P_SYSTEM=${disk}p11
P_METADATA=${disk}p12
P_STBACK=${disk}p19
for device in "$P_MISC" "$P_BACKUP" "$P_CACHE" "$P_SYSTEM" "$P_METADATA" "$P_STBACK"; do
	[ -b "$device" ] || { echo "$device missing" >&2; exit 1; }
done
check "test disk has the phase 0 layout" [ "$(sudo sfdisk -d "$disk" | grep -c 'name=')" = 20 ]

truncate -s $((4 * MIB)) "$work/duplicate.img"
printf 'label: gpt\nstart=2048, size=2048, name=metadata\n' | sfdisk --quiet "$work/duplicate.img"
attach other -P "$work/duplicate.img"
wait_partitions "$other" 1
run_says 1 "refused: duplicated PARTNAME" "partition metadata found 2 times" status
detach "$other"
run 0 "accepted: the exact table, once" status
status=0
state status > /dev/full 2> "$work/err" || status=$?
check "an output error is not a success (exit $status)" [ "$status" = 1 ]

section "test hooks and opened devices"
check "test hooks are active on a loop disk (7:0)" \
	[ "$(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=3 WALLVIEW_STATE_TEST_CORRUPT_READBACK=4 WALLVIEW_STATE_TEST_DROP_WRITE=5 "$work/unit" hooks 7 0)" = "3 4 5" ]
check "test hooks are inert on an eMMC disk (179:0)" \
	[ "$(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=3 WALLVIEW_STATE_TEST_CORRUPT_READBACK=4 WALLVIEW_STATE_TEST_DROP_WRITE=5 "$work/unit" hooks 179 0)" = "0 0 0" ]
check "test hooks are inert on a virtio disk (253:0)" \
	[ "$(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=3 WALLVIEW_STATE_TEST_CORRUPT_READBACK=4 WALLVIEW_STATE_TEST_DROP_WRITE=5 "$work/unit" hooks 253 0)" = "0 0 0" ]
check "backup is writable only inside write-golden, and only 0-64 MiB" [ "$("$work/unit" backup-writable)" = "0 1 0" ]
check "an opened partition with the right device and size is accepted" [ "$(sudo "$work/unit" open "${disk}p12" "${disk}p12" 2>&1)" = opened ]
head -c "$MIB" /dev/zero > "$work/small.img"
attach small -r "$work/small.img"
status=0
sudo "$work/unit" open "$small" "${disk}p12" > /dev/null 2> "$work/err" || status=$?
check "an opened node that is not the partition's block device is refused" [ "$status" = 1 ] && check "with the reason" grep -q "is not the block device" "$work/err"
status=0
sudo "$work/unit" open "$small" "$small" > /dev/null 2> "$work/err" || status=$?
check "an opened block device with another size is refused" [ "$status" = 1 ] && check "with the reason" grep -q "does not have the size" "$work/err"
detach "$small"

write_image() {
	sudo dd if="$1" of="$2" bs=1M seek="${3:-0}" conv=notrunc,fsync status=none
}
flip_byte() {
	local byte
	byte=$(sudo dd if="$1" bs=1 skip="$2" count=1 status=none | od -An -tu1 | tr -d ' ')
	printf "$(printf '\\%03o' $((byte ^ 255)))" | sudo dd of="$1" bs=1 seek="$2" conv=notrunc,fsync status=none
}
snapshot() {
	sudo dd if="$P_METADATA" of="$work/snap-$1.metadata" bs=4096 count=2 status=none
	sudo dd if="$P_MISC" of="$work/snap-$1.misc" bs=512 skip=2046 count=1 status=none
	sudo dd if="$P_CACHE" of="$work/snap-$1.cache" bs=1M count=8 status=none
}
restore() {
	sudo dd if="$work/snap-$1.metadata" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
	sudo dd if="$work/snap-$1.misc" of="$P_MISC" bs=512 seek=2046 conv=notrunc,fsync status=none
	sudo dd if="$work/snap-$1.cache" of="$P_CACHE" bs=1M conv=notrunc,fsync status=none
}
fingerprint() {
	{
		sudo dd if="$P_METADATA" bs=4096 count=2 status=none
		sudo dd if="$P_MISC" bs=512 skip=2046 count=1 status=none
		sudo dd if="$P_CACHE" bs=1M count=8 status=none
		sudo dd if="$P_BACKUP" bs=1M count=8 status=none
	} | sha256sum | cut -d' ' -f1
}
record_copies() {
	sudo dd if="$P_METADATA" of="$work/$1" bs=4096 count=2 status=none
}

section "frozen loader $LOADER_COMMIT"
git -C "$WALLVIEW" show "$LOADER_COMMIT:initramfs/init" > "$work/loader-init"
{
	grep -E '^(TRIES_SECTOR|TRIES_PREFIX)=' "$work/loader-init"
	sed -n '/^read_tries() {/,/^}/p' "$work/loader-init"
	sed -n '/^write_tries() {/,/^}/p' "$work/loader-init"
	sed -n '/^partition_u32() {/,/^slot_partition() {/p' "$work/loader-init" | sed '$d'
} > "$work/loader.sh"
for function in read_tries write_tries load_image partition_u32; do
	grep -q "^$function() {" "$work/loader.sh" || { echo "$function not found in $LOADER_COMMIT:initramfs/init" >&2; exit 1; }
done
mkdir "$work/bin"
"$BUSYBOX" --install -s "$work/bin"
printf '#!%s sh\nprintf "%%s\\n" "$@" > %s/kexec.args\n' "$BUSYBOX" "$work" > "$work/bin/kexec"
chmod 0755 "$work/bin/kexec"
ok "read_tries, write_tries and load_image extracted"

loader() {
	cat > "$work/loader-run.sh" <<EOF
mount -t tmpfs tmpfs /tmp || exit 2
. $work/loader.sh
misc=${P_MISC#/dev/}
$1
EOF
	sudo unshare -m env PATH="$work/bin" "$BUSYBOX" sh "$work/loader-run.sh"
}
loader_load() {
	local device=${1:-$P_CACHE}
	sudo rm -f "$work/kexec.args" "$work/loaded-Image" "$work/loaded-dtb"
	loader "load_image ${device#/dev/} ${2:-primary} || exit 1; cp /tmp/Image $work/loaded-Image; cp /tmp/slot/boot/wallview.dtb $work/loaded-dtb" > /dev/null 2>&1
}
loader_matches() {
	local expected
	expected=$(printf '%s\n' -c -l /tmp/Image --initrd=/tmp/initrd --dtb=/tmp/slot/boot/wallview.dtb "--command-line=$2 wallview.slot=${3:-primary}")
	[ "$(cat "$work/kexec.args" 2>/dev/null)" = "$expected" ] &&
		cmp -s "$work/loaded-Image" "$work/img-$1/kernel" &&
		cmp -s "$work/loaded-dtb" "$work/img-$1/ramdisk/boot/wallview.dtb"
}
expect_loader() {
	local label=$1 image=$2 kernel_cmdline=$3
	if loader_load && loader_matches "$image" "$kernel_cmdline"; then
		ok "$label"
	else
		not_ok "$label" "kexec: $(tr '\n' ' ' < "$work/kexec.args" 2>/dev/null)"
	fi
}
loader_tries() { loader 'read_tries'; }

section "legacy system, no state record"
write_image "$work/legacy.img" "$P_CACHE"
head -c "$MIB" /dev/urandom > "$work/legacy-rootfs"
write_image "$work/legacy-rootfs" "$P_CACHE" 64
write_image "$work/golden.img" "$P_BACKUP"
head -c 8192 /dev/urandom > "$work/android-metadata"
write_image "$work/android-metadata" "$P_METADATA"
loader 'write_tries 0'
attach legacy_root -r -o $((64 * MIB)) --sizelimit $((256 * MIB)) "$P_CACHE"
attach legacy_data -r -o $((320 * MIB)) "$P_CACHE"
cmdline=$CMDLINE_LEGACY
expect_values "status: no valid record, no booted slot" record=invalid booted=none tries=0
run_says 1 "get-primary: refused without a record and a booted slot" "no primary slot" get-primary
output_is "get-state A without a record and booted slot: bad" bad get-state A
output_is "get-state B without a record and booted slot: bad" bad get-state B
run 1 "is-trial: no" is-trial
run_says 1 "expect: refused without a valid record" "no valid state record" expect A 2026.12.1 100 "$(printf '0%.0s' $(seq 1 64))"
run_says 1 "reconcile: refused without a booted slot" "needs a booted slot" reconcile
run_says 1 "repair-record: refused without a booted slot" "needs a booted slot" repair-record
run 2 "usage: init without --admin" init
run 2 "usage: tries <n> without --admin" tries 3
run 2 "usage: slot-set without --admin" slot-set B status=good
run 2 "usage: unknown command" frobnicate
run 2 "usage: unknown option" --bogus status
run 2 "usage: slot C" get-state C
run 2 "usage: set-primary without a slot" set-primary
run 2 "usage: expect with a bad length" expect --admin A 2026.12.1 12x "$(sha_of a.slot)"
run 2 "usage: expect with a bad SHA-256" expect --admin A 2026.12.1 100 abc
run 2 "usage: --manual-good on mark-good" mark-good --manual-good
run 2 "usage: tries 10000" --admin tries 10000
run 2 "usage: tries 01" --admin tries 01
run 2 "usage: slot-set with an unknown status" --admin slot-set B status=fine
run 2 "usage: slot-set without fields" --admin slot-set B
expect_loader "frozen loader boots the legacy boot image" legacy "$CMD_legacy"

section "M2 with the admin commands"
write_image "$work/a.slot" "$P_STBACK"
write_image "$work/legacy.img" "$P_SYSTEM"
run 0 "init" --admin init
expect_values "init: empty valid record" record=valid record_minor=0 record_sequence=1 primary=none slot_a_status=empty slot_b_status=empty golden_length=0
run 0 "slot-adopt B (legacy boot image)" --admin slot-adopt B
expect_values "slot-adopt B: references of the legacy image" slot_b_boot_length="$(length_of legacy.img)" slot_b_boot_sha256="$(sha_of legacy.img)"
run 0 "slot-set B status=good primary" --admin slot-set B status=good primary
run 0 "golden-adopt" --admin golden-adopt
expect_values "golden references" golden_length="$(length_of golden.img)" golden_sha256="$(sha_of golden.img)"
run 0 "expect --admin A" expect --admin A 2026.12.1 "$(length_of a.slot)" "$(sha_of a.slot)"
expect_values "M2 record: A installing, B good and primary" primary=B slot_a_status=installing slot_a_version=2026.12.1 \
	slot_a_expected_length="$(length_of a.slot)" slot_a_expected_sha256="$(sha_of a.slot)" slot_b_status=good slot_b_reason=none
record_copies m2.copies
check "record CRC-32 matches zlib in both written copies" [ "$(python3 -I "$work/record.py" show "$work/m2.copies")" = "5 4 winner 0" ]
run 0 "manual-good on (before M4)" manual-good on

section "M4 attempt 1: set-primary A from the legacy system, trial fails"
run 0 "set-primary A with the legacy / and /data loops on cache at 64 and 320 MiB" set-primary A
expect_values "A on trial, boot copy done, tries 0" primary=A slot_a_status=trial copy_pending=0 tries=0 manual_good=1 \
	slot_a_boot_length="$(length_of a.img)" slot_a_boot_sha256="$(sha_of a.img)" repair_counter=0
expect_loader "frozen loader boots A with rauc.slot=A prepended" a "rauc.slot=A $CMD_a"
for expected in 1 2 3; do
	loader 'tries=$(read_tries); write_tries $((tries + 1))'
done
check "three loader runs leave tries 3 (golden next)" [ "$(loader_tries)" = 3 ]
cmdline=$CMDLINE_GOLDEN
write_image "$work/legacy.img" "$P_CACHE"
run 0 "repair from today's golden: A bad, trial failed" --admin slot-set A status=bad reason=trial-failed
run 0 "repair from today's golden: B primary" --admin slot-set B primary
run 0 "repair from today's golden: tries 0" --admin tries 0
expect_values "record after the manual repair" primary=B slot_a_status=bad slot_a_reason=trial-failed slot_b_status=good tries=0
expect_loader "frozen loader boots the legacy image again" legacy "$CMD_legacy"
cmdline=$CMDLINE_LEGACY
run_says 1 "set-primary refuses a bad slot" "slot A is bad" set-primary A
output_is "get-state A (bad) is bad" bad get-state A

section "M4 attempt 2: trial passes, manual mark-good"
run 0 "expect --admin A again" expect --admin A 2026.12.1 "$(length_of a.slot)" "$(sha_of a.slot)"
run 0 "set-primary A" set-primary A
expect_loader "frozen loader boots A" a "rauc.slot=A $CMD_a"
cmdline=$CMDLINE_A
run 0 "A: reconcile with nothing pending" reconcile
run 0 "A: is-trial" is-trial
run_says 1 "A on trial: set-primary B refused" "booted slot A is not good" set-primary B
run_says 0 "A on trial: --admin overrides (dry run)" "dry-run: write cache" --dry-run --admin set-primary B
output_is "A: get-primary" A get-primary
output_is "A: get-state A (trial) is good" good get-state A
output_is "A: get-state B is good" good get-state B
boottime=30
run_says 1 "A: mark-good refused at 30 s of uptime" "before 60 s" mark-good --manual
boottime=59
run_says 1 "A: mark-good refused at 59 s of uptime" "before 60 s" mark-good --manual
run 0 "A: is-trial works before 60 s" is-trial
boottime=3600
run_says 1 "A: mark-good refused while the manual flag is set" "manual mark-good flag" mark-good
run_says 1 "A: set-state A good refused while the manual flag is set" "manual mark-good flag" set-state A good
run_says 1 "A: set-state B good refused (not booted)" "only the booted slot" set-state B good --manual
boottime=61
run 0 "A: mark-good --manual at 61 s" mark-good --manual
boottime=3600
expect_values "A good, tries 0" slot_a_status=good copy_pending=0 tries=0 primary=A
run 1 "A: is-trial now no" is-trial
state status > "$work/status" 2>&1
sequence_before=$(value record_sequence)
run 0 "A: userspace-up with nothing to clear" userspace-up
expect_values "userspace-up skipped the record write" record_sequence="$sequence_before" tries=0
record_copies flags.copies
python3 -I "$work/record.py" repair-flags "$work/flags.copies" "$work/flags.record" > "$work/flags.offset"
sudo dd if="$work/flags.record" of="$P_METADATA" bs=1 seek="$(cat "$work/flags.offset")" conv=notrunc,fsync status=none
expect_values "retry flag and repair counter set by hand" retry=1 repair_counter=2
run 0 "A: userspace-up clears them" userspace-up
expect_values "retry and repair counter cleared" retry=0 repair_counter=0
run 0 "manual-good off" manual-good off
expect_values "manual flag cleared" manual_good=0

section "set-primary of a good slot by its boot image references (way back to the legacy B)"
snapshot pre-back
run 0 "set-primary B (good, references only)" set-primary B
expect_loader "frozen loader boots the legacy image with rauc.slot=B" legacy "rauc.slot=B $CMD_legacy"
restore pre-back
flip_byte "$P_SYSTEM" 5000
run_says 1 "set-primary B refused when B no longer matches its references" "slot B" set-primary B
flip_byte "$P_SYSTEM" 5000
restore pre-back

section "RAUC update A -> B from the running slot A"
run_says 1 "expect refuses the booted slot" "slot A is the booted slot" expect A 2026.12.2 "$(length_of b.slot)" "$(sha_of b.slot)"
cmdline=$CMDLINE_B
run_says 1 "expect from B refuses: primary is not the booted slot" "primary slot is not the booted slot" expect A 2026.12.2 "$(length_of b.slot)" "$(sha_of b.slot)"
cmdline=$CMDLINE_A
run 0 "expect B" expect B 2026.12.2 "$(length_of b.slot)" "$(sha_of b.slot)"
expect_values "B installing with expected values" slot_b_status=installing slot_b_version=2026.12.2 slot_b_boot_length=0 \
	slot_b_expected_length="$(length_of b.slot)"
output_is "get-state B (installing) is bad" bad get-state B
run 0 "set-state B bad after expect" set-state B bad
expect_values "B keeps installing and the expected values" slot_b_status=installing slot_b_expected_sha256="$(sha_of b.slot)"
run_says 1 "set-state A bad refused (booted and primary)" "booted slot" set-state A bad
write_image "$work/b.slot" "$P_SYSTEM"
before=$(fingerprint)
flip_byte "$P_SYSTEM" $((64 * MIB + 1000))
run_says 1 "set-primary B refused: slot does not match the expected image" "does not match its expected image" set-primary B
flip_byte "$P_SYSTEM" $((64 * MIB + 1000))
flip_byte "$P_BACKUP" 9000
run_says 1 "set-primary B refused: golden does not verify" "golden" set-primary B
flip_byte "$P_BACKUP" 9000
check "refused set-primary wrote nothing" [ "$(fingerprint)" = "$before" ]
snapshot pre-b-raw
run 0 "slot-set B status=empty" --admin slot-set B status=empty
run_says 1 "set-primary refuses an empty slot" "slot B is empty" set-primary B
restore pre-b-raw
run 0 "tries 1 before the switch" --admin tries 1
snapshot pre-b

boot_outcome() {
	if ! loader_load; then
		echo none
	elif loader_matches "$1" "rauc.slot=$2 $3"; then
		echo old
	elif loader_matches "$4" "rauc.slot=$5 $6"; then
		echo new
	else
		echo corrupt
	fi
}
power_cut_loop() {
	local label=$1 old_image=$2 old_slot=$3 old_cmd=$4 new_image=$5 new_slot=$6 new_cmd=$7 target=$8 snap=$9
	local cut status outcome total=0 problems=""
	for cut in $(seq 1 40); do
		restore "$snap"
		status=0
		fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=$cut)
		state set-primary "$target" > /dev/null 2>&1 || status=$?
		fault_env=()
		if [ "$status" = 0 ]; then
			total=$((cut - 1))
			break
		fi
		[ "$status" = 137 ] || problems="$problems cut $cut: exit $status;"
		outcome=$(boot_outcome "$old_image" "$old_slot" "$old_cmd" "$new_image" "$new_slot" "$new_cmd")
		state status > "$work/status" 2>&1 || true
		[ "$(value record)" = valid ] || problems="$problems cut $cut: record $(value record);"
		[ "$(value primary)" = "$new_slot" ] || problems="$problems cut $cut: primary $(value primary);"
		[ "$(value "slot_$(echo "$new_slot" | tr AB ab)_status")" = trial ] || problems="$problems cut $cut: new slot not on trial;"
		case $outcome in
		old)
			[ "$(value copy_pending)" = 1 ] || problems="$problems cut $cut: old boot copy without copy pending;"
			cmdline="rauc.slot=$old_slot $old_cmd wallview.slot=primary"
			state reconcile > /dev/null 2>&1 || problems="$problems cut $cut: reconcile in the old slot failed;"
			state status > "$work/status" 2>&1 || true
			[ "$(value primary)" = "$old_slot" ] && [ "$(value copy_pending)" = 0 ] &&
				[ "$(value "slot_$(echo "$new_slot" | tr AB ab)_reason")" = copy-interrupted ] ||
				problems="$problems cut $cut: reconcile did not mark the new slot bad;"
			;;
		new)
			cmdline="rauc.slot=$new_slot $new_cmd wallview.slot=primary"
			state reconcile > /dev/null 2>&1 || problems="$problems cut $cut: reconcile in the new slot failed;"
			state status > "$work/status" 2>&1 || true
			[ "$(value primary)" = "$new_slot" ] && [ "$(value copy_pending)" = 0 ] ||
				problems="$problems cut $cut: reconcile in the new slot left $(value primary) pending $(value copy_pending);"
			state is-trial > /dev/null 2>&1 || problems="$problems cut $cut: new slot not on trial after reconcile;"
			;;
		none)
			[ "$(value copy_pending)" = 1 ] || problems="$problems cut $cut: unloadable boot copy without copy pending;"
			;;
		*)
			problems="$problems cut $cut: loadable boot copy with wrong content;"
			;;
		esac
		echo "     cut after write $cut: exit $status, loader starts: $outcome"
		cmdline="rauc.slot=$old_slot $old_cmd wallview.slot=primary"
	done
	restore "$snap"
	if [ "$total" -gt 0 ] && [ -z "$problems" ]; then ok "$label: $total power-cut points"; else not_ok "$label" "writes $total;$problems"; fi
	cut_points=$total
}
mismatch_loop() {
	local label=$1 old_image=$2 old_slot=$3 old_cmd=$4 new_image=$5 new_slot=$6 new_cmd=$7 target=$8 snap=$9 writes=${10}
	local number status outcome problems=""
	for number in $(seq 1 "$writes"); do
		restore "$snap"
		status=0
		fault_env=(WALLVIEW_STATE_TEST_CORRUPT_READBACK=$number)
		state set-primary "$target" > /dev/null 2> "$work/err" || status=$?
		fault_env=()
		[ "$status" = 3 ] || problems="$problems write $number: exit $status;"
		grep -q "read back" "$work/err" || problems="$problems write $number: no read back error ($(head -c 200 "$work/err"));"
		outcome=$(boot_outcome "$old_image" "$old_slot" "$old_cmd" "$new_image" "$new_slot" "$new_cmd")
		[ "$outcome" != corrupt ] || problems="$problems write $number: loadable boot copy with wrong content;"
		state status > "$work/status" 2>&1 || true
		if [ "$number" -lt "$writes" ]; then
			[ "$(value tries)" = 1 ] || problems="$problems write $number: tries written after the failed read back;"
		else
			[ "$(value tries)" = 0 ] || problems="$problems write $number: tries not written;"
		fi
		echo "     read back of write $number corrupted: exit $status, loader starts: $outcome"
	done
	restore "$snap"
	if [ -z "$problems" ]; then ok "$label: $writes injected read back mismatches, exit 3, no later write"; else not_ok "$label" "$problems"; fi
}

power_cut_loop "set-primary B, full copy" a A "$CMD_a" b B "$CMD_b" B pre-b
full_writes=$cut_points
mismatch_loop "set-primary B, full copy" a A "$CMD_a" b B "$CMD_b" B pre-b "$full_writes"

recovery_problems=""
for number in $(seq 1 "$full_writes"); do
	restore pre-b
	status=0
	fault_env=(WALLVIEW_STATE_TEST_CORRUPT_READBACK=$number)
	state set-primary B > /dev/null 2>&1 || status=$?
	fault_env=()
	[ "$status" = 3 ] || recovery_problems="$recovery_problems write $number: set-primary B exit $status;"
	state status > "$work/status" 2>&1 || true
	pending_after_failure=$(value copy_pending)
	state set-primary A > /dev/null 2> "$work/err" || recovery_problems="$recovery_problems write $number: set-primary A failed: $(head -c 200 "$work/err");"
	{ loader_load && loader_matches a "rauc.slot=A $CMD_a"; } || recovery_problems="$recovery_problems write $number: the loader does not start A;"
	state status > "$work/status" 2>&1 || true
	[ "$(value primary) $(value slot_a_status) $(value copy_pending) $(value tries)" = "A good 0 0" ] ||
		recovery_problems="$recovery_problems write $number: record $(value primary) $(value slot_a_status) $(value copy_pending) $(value tries);"
	if [ "$pending_after_failure" = 1 ]; then
		[ "$(value slot_b_status) $(value slot_b_reason)" = "bad copy-interrupted" ] || recovery_problems="$recovery_problems write $number: B $(value slot_b_status) $(value slot_b_reason);"
	else
		[ "$(value slot_b_status)" = trial ] || recovery_problems="$recovery_problems write $number: B $(value slot_b_status);"
	fi
	echo "     read back of write $number failed, then set-primary A: loader starts A, B $(value slot_b_status) $(value slot_b_reason)"
done
restore pre-b
if [ -z "$recovery_problems" ]; then
	ok "after exit 3 of set-primary B at each write, set-primary A (booted, good) restores A and keeps it good"
else
	not_ok "recovery with set-primary of the booted slot" "$recovery_problems"
fi

fault_env=(WALLVIEW_STATE_TEST_CORRUPT_READBACK=$((full_writes - 1)))
run 3 "set-primary B fails at the read back of its last record write" set-primary B
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "the recovery set-primary A is cut after its record write" set-primary A
fault_env=()
expect_values "record: A primary and good, B on trial, nothing pending" primary=A slot_a_status=good slot_b_status=trial copy_pending=0
expect_loader "the loader still starts B's complete boot copy" b "rauc.slot=B $CMD_b"
snapshot window
cmdline=$CMDLINE_B
run 0 "B: reconcile" reconcile
expect_values "reconcile makes the booted slot that the boot copy names primary, statuses kept" primary=B slot_b_status=trial slot_a_status=good
restore window
run 0 "B: mark-good without a reconcile before it" mark-good
expect_values "mark-good applied the rule: primary B, B good" primary=B slot_b_status=good slot_a_status=good
run 0 "B: expect A is accepted" expect A 2026.12.11 "$(length_of a.slot)" "$(sha_of a.slot)"
cmdline=$CMDLINE_A
restore pre-b

fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "set-primary B cut after its first record write" set-primary B
fault_env=()
expect_values "copy pending, B primary" copy_pending=1 primary=B
run 0 "A: userspace-up without a reconcile before it" userspace-up
expect_values "userspace-up applied the reconcile rule" primary=A copy_pending=0 slot_b_status=bad slot_b_reason=copy-interrupted tries=0
restore pre-b
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "set-primary B cut after its first record write again" set-primary B
fault_env=()
run 0 "slot-set A status=trial" --admin slot-set A status=trial
run 0 "A: mark-good without a reconcile before it" mark-good
expect_values "mark-good applied the reconcile rule" primary=A copy_pending=0 slot_a_status=good slot_b_status=bad slot_b_reason=copy-interrupted
restore pre-b

attach slot_root -r -o $((64 * MIB)) "$P_STBACK"
run 0 "set-primary B with A's root loop on stback at 64 MiB" set-primary B
detach "$slot_root"
expect_values "B on trial, primary, copy done, tries 0" primary=B slot_b_status=trial copy_pending=0 tries=0 \
	slot_b_boot_length="$(length_of b.img)" slot_b_boot_sha256="$(sha_of b.img)"
expect_loader "frozen loader boots B" b "rauc.slot=B $CMD_b"
before=$(fingerprint)
run_says 0 "set-primary B again: no change" "already the primary" set-primary B
check "repeated set-primary wrote nothing" [ "$(fingerprint)" = "$before" ]
status=0
state set-primary B > /dev/full 2> "$work/err" || status=$?
check "a lost informational line keeps a writing command's exit status (exit $status)" [ "$status" = 0 ] &&
	check "and the output error is reported" grep -q "cannot write the output" "$work/err"
run 0 "A: userspace-up after the switch" userspace-up
expect_values "a finished boot copy still awaits its reboot: primary stays B" primary=B slot_b_status=trial slot_a_status=good
run_says 1 "expect from A after the switch: a finished boot copy awaits its reboot" "awaits its reboot" expect B 2026.12.2 "$(length_of b.slot)" "$(sha_of b.slot)"
run_says 1 "set-state B bad refused (primary)" "primary slot" set-state B bad
cmdline=$CMDLINE_B
expect_values "booted B" booted=B
before=$(fingerprint)
run 0 "B: reconcile with nothing pending writes nothing" reconcile
check "reconcile without copy pending wrote nothing" [ "$(fingerprint)" = "$before" ]
run 0 "B: is-trial" is-trial
run 0 "B: set-state B good (rauc status mark-good)" set-state B good
expect_values "B good" slot_b_status=good tries=0 primary=B
run_says 0 "B: set-primary B (rauc status mark-active booted) keeps B good" "already the primary" set-primary B
expect_values "B still good" slot_b_status=good
output_is "B: get-primary" B get-primary
run 0 "B: userspace-up" userspace-up

section "rootfs-only release: sector-0-only path"
run 0 "expect A (same boot image as B)" expect A 2026.12.3 "$(length_of a2.slot)" "$(sha_of a2.slot)"
write_image "$work/a2.slot" "$P_STBACK"
state --dry-run set-primary A > "$work/dry" 2>&1 || true
check "dry run plans one cache write of sector 0" [ "$(grep -c 'dry-run: write cache' "$work/dry")" = 1 ]
check "the cache write is offset 0 length 512" grep -q "dry-run: write cache $P_CACHE offset 0 length 512" "$work/dry"
run 0 "tries 1 before the switch" --admin tries 1
snapshot pre-a2
power_cut_loop "set-primary A, sector 0 only" b B "$CMD_b" b A "$CMD_b" A pre-a2
sector_writes=$cut_points
check "sector-0-only path has 4 writes (record, sector 0, record, tries)" [ "$sector_writes" = 4 ]
mismatch_loop "set-primary A, sector 0 only" b B "$CMD_b" b A "$CMD_b" A pre-a2 "$sector_writes"
run 0 "set-primary A" set-primary A
expect_loader "frozen loader boots A with B's boot image and rauc.slot=A" b "rauc.slot=A $CMD_b"
expect_values "A's references are B's boot image" slot_a_boot_length="$(length_of b.img)" slot_a_boot_sha256="$(sha_of b.img)" slot_a_status=trial

compare_readers() {
	if state_tool=previous state status > "$work/previous.status" &&
		state status | grep -v '^record_copy_[01]=' > "$work/current.status" && cmp -s "$work/previous.status" "$work/current.status"; then
		ok "previous and current readers agree on $1"
	else
		not_ok "previous and current readers agree on $1"
	fi
}

section "record copies"
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
snapshot confirm-trial
run 0 "A: mark-good" mark-good
snapshot copies
state_tool=previous run 0 "write a record with the previous tool" --admin slot-set B version=previous
compare_readers "a record from the previous tool"
run 0 "update the previous tool's record" --admin slot-set B version=current
compare_readers "a record from the current tool"
restore copies
record_copies copies.before
read -r seq0 seq1 _ win < <(python3 -I "$work/record.py" show "$work/copies.before")
older=$((win == 0 ? seq1 : seq0))
flip_byte "$P_METADATA" $((win * 4096 + 100))
expect_values "corrupted winner: the older copy wins" record=valid record_sequence="$older" record_copy_"$win"=invalid
compare_readers "a torn copy"
run 0 "write after a corrupted copy" --admin slot-set B version=torn
record_copies copies.after
if [ "$win" = 0 ]; then expected_copies="$((older + 1)) $older winner 0"; else expected_copies="$older $((older + 1)) winner 1"; fi
check "the new record went over the corrupted copy" [ "$(python3 -I "$work/record.py" show "$work/copies.after")" = "$expected_copies" ]
restore copies
sudo dd if=/dev/urandom of="$P_METADATA" bs=512 seek=$((win * 8)) count=1 conv=notrunc,fsync status=none
expect_values "torn winner: the older copy wins" record=valid record_sequence="$older"
restore copies
sudo dd if=/dev/urandom of="$P_METADATA" bs=512 count=1 conv=notrunc,fsync status=none
sudo dd if=/dev/urandom of="$P_METADATA" bs=512 seek=8 count=1 conv=notrunc,fsync status=none
expect_values "both copies invalid" record=invalid booted=A
output_is "get-primary without a record: the booted slot" A get-primary
output_is "get-state A without a record: good" good get-state A
output_is "get-state B without a record: bad" bad get-state B
run 1 "is-trial without a record: no" is-trial
run_says 1 "set-primary without a record: refused" "no valid state record" set-primary B
run_says 1 "mark-good without a record: refused" "no valid state record" mark-good
restore copies
record_copies copies.format
python3 -I "$work/record.py" format "$work/copies.format" 2 "$work/copies.format2"
sudo dd if="$work/copies.format2" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
expect_values "format 2 in both copies: unknown format" record=unknown-format
run_says 1 "userspace-up refused with an unknown format" "unknown format" userspace-up
restore copies
sudo dd if="$work/copies.format2" of="$P_METADATA" bs=4096 skip="$win" seek="$win" count=1 conv=notrunc,fsync status=none
expect_values "newer format in the winning copy: report the older record" record=valid record_sequence="$older" record_copy_"$win"=unknown-format
before=$(fingerprint)
compare_readers "one copy with a future format"
fault_env=(FAIL_RECORD_READ=$((1 << (1 - win))))
state_tool=io-fault run_says 1 "unknown survivor blocks admin repair" "unknown format" --admin repair-copy "$((1 - win))"
state_tool=io-fault run_says 1 "unknown survivor blocks counter reset" "unknown format" --admin tries 0
fault_env=()
run_says 1 "a newer format blocks a counter change" "unknown format" --admin tries 5
run_says 1 "expect preserves a newer format" "unknown format" expect B 2026.12.3 "$(length_of b.slot)" "$(sha_of b.slot)"
run_says 1 "admin slot-set preserves a newer format" "unknown format" --admin slot-set B version=keep
run_says 1 "init preserves a newer format" "unknown format" --admin init
run_says 1 "clear preserves a newer format" "unknown format" --admin clear
check "newer format: both records, counter and images unchanged" [ "$(fingerprint)" = "$before" ]
restore copies
state_tool=io-fault
fault_env=(RETRY_RECORD_READ=3)
expect_values "both copies recover on the final read" record_copy_0=valid record_copy_1=valid
run 1 "readable copies cannot be replaced" --admin repair-copy "$win"
run 2 "repair needs admin" repair-copy "$win"
run 2 "repair needs an exact copy index" --admin repair-copy 2
fault_env=()
restore confirm-trial
run 0 "simulate loader during trial" --admin tries 2
fault_env=(FAIL_RECORD_READ=1)
expect_values "one copy of a trial unreadable: still a trial" slot_a_status=trial record_copy_0=read-error record_copy_1=valid
before=$(fingerprint)
run 1 "a trial survivor cannot reset tries" userspace-up
run 1 "repair refuses the surviving copy" --admin repair-copy 1
run 0 "preview repair" --dry-run --admin repair-copy 0
check "trial and preview leave media untouched" [ "$(fingerprint)" = "$before" ]
fault_env+=(HEAL_ON_WRITE=1 DROP_RECORD_WRITE=1)
run 3 "repair detects dropped write" --admin repair-copy 0
check "dropped repair preserves media" [ "$(fingerprint)" = "$before" ]
fault_env=(FAIL_RECORD_READ=1 HEAL_ON_WRITE=1)
run 0 "repair a copy of a trial" --admin repair-copy 0
fault_env=()
expect_values "repair preserves trial" slot_a_status=trial tries=2
run 0 "normal confirmation works after recovery" mark-good
expect_values "the recovered trial is confirmed" slot_a_status=good tries=0
restore copies
for copy in 0 1; do
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	before=$(fingerprint)
	expect_values "copy $copy unreadable: report the readable record" record=valid record_copy_"$copy"=read-error record_copy_"$((1 - copy))"=valid
	run_says 1 "copy $copy unreadable: refuse a state change" "cannot be read" --admin slot-set B version=keep
	run_says 1 "copy $copy unreadable: refuse a boot copy change" "cannot be read" --admin set-primary B
	check "copy $copy unreadable: both records, counter and images unchanged" [ "$(fingerprint)" = "$before" ]
	run 3 "copy $copy: persistent error fails repair readback" --admin repair-copy "$copy"
	restore copies
	fault_env+=(HEAL_ON_WRITE=1)
	run 0 "copy $copy: remapped sector verifies" --admin repair-copy "$copy"
	record_copies copies.repaired
	cp "$work/copies.before" "$work/copies.expected"
	dd if="$work/copies.before" of="$work/copies.expected" bs=512 skip=$(((1 - copy) * 8)) seek=$((copy * 8)) count=1 conv=notrunc status=none
	check "copy $copy: only failed sector replaced from survivor" cmp "$work/copies.expected" "$work/copies.repaired"
	fault_env=()
	expect_values "copy $copy: both readable after repair" record_copy_0=valid record_copy_1=valid tries=0
	restore copies
done
fault_env=(FAIL_RECORD_READ=3)
before=$(fingerprint)
run 1 "no survivor for admin repair" --admin repair-copy 0
run 0 "admin rescue hold without a readable copy" --admin tries 99
output_is "rescue hold readback" 99 tries
run 0 "admin counter reset without a readable copy" --admin tries 0
run_says 1 "two read errors never authorise repair" "cannot be read" repair-record
check "read errors during repair leave both records, counter and images unchanged" [ "$(fingerprint)" = "$before" ]
restore copies
fault_env=(SHORT_RECORD_READ=1)
run_says 1 "a partial read followed by EIO never authorises repair" "cannot be read" repair-record
check "partial reads preserve storage" [ "$(fingerprint)" = "$before" ]
fault_env=(DROP_RECORD_WRITE=1)
run_says 3 "a lost record write fails readback" "differs from what was written" --admin slot-set B version=dropped
check "a lost write leaves the previous record in place" [ "$(fingerprint)" = "$before" ]
fault_env=()
unset state_tool
restore copies
record_copies copies.minor
python3 -I "$work/record.py" newer "$work/copies.minor" "$work/newer.record" > "$work/newer.offset"
sudo dd if="$work/newer.record" of="$P_METADATA" bs=1 seek="$(cat "$work/newer.offset")" conv=notrunc,fsync status=none
record_copies copies.minor.crafted
expect_values "minor version 7 with reserved bytes and unknown flags is valid" record=valid record_minor=7 slot_a_status=good
compare_readers "a newer minor version"
run 0 "write over a newer minor version" --admin slot-set B version=keep
record_copies copies.minor.after
check "minor version, reserved bytes and unknown flag bits kept" python3 -I "$work/record.py" preserved "$work/copies.minor.after" "$work/copies.minor.crafted"
expect_values "the write itself landed" slot_b_version=keep record_minor=7
restore copies
record_copies wrap.copies
python3 -I "$work/record.py" wrap "$work/wrap.copies" "$work/wrap.record"
sudo dd if="$work/wrap.record" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
expect_values "sequence 0 is newer than 0xFFFFFFFF" record=valid record_sequence=0 slot_b_version=new
compare_readers "sequence wrap"
run 0 "write after the wrap" --admin slot-set A version=wrapped
record_copies wrap.after
check "it went over the copy with 0xFFFFFFFF, with sequence 1" [ "$(python3 -I "$work/record.py" show "$work/wrap.after")" = "1 0 winner 0" ]
expect_values "the record after the wrap" record_sequence=1 slot_a_version=wrapped slot_b_version=new
restore copies

section "mirrored record copies"
max_tries=$(sed -n 's/^MAX_PRIMARY_TRIES=//p' "$work/loader-init")
check "the frozen loader allows 2 starts without a reset" [ "$max_tries" = 2 ]
craft() {
	record_copies craft.copies
	python3 -I "$work/record.py" edit "$work/craft.copies" "$work/craft.edited" "$@"
	sudo dd if="$work/craft.edited" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
}
shown() {
	record_copies shown.copies
	python3 -I "$work/record.py" show "$work/shown.copies"
}
mirrored() {
	record_copies mirrored.copies
	python3 -I "$work/record.py" mirrored "$work/mirrored.copies"
}
copy_hash() { sudo dd if="$P_METADATA" bs=512 skip=$(($1 * 8)) count=1 status=none | sha256sum | cut -d' ' -f1; }
records_hash() { echo "$(copy_hash 0) $(copy_hash 1)"; }
sequences() { if [ "$1" = 0 ]; then echo "$2 $3 winner $4"; else echo "$3 $2 winner $4"; fi; }
loader_start() {
	local tries
	tries=$(loader 'tries=$(($(read_tries) + 1)); write_tries "$tries" > /dev/null 2>&1; echo "$tries"')
	[ "$tries" -le "$max_tries" ]
}
health() {
	if state is-trial 2> /dev/null; then
		state mark-good
	else
		state userspace-up
	fi > "$work/out" 2> "$work/err"
}
stays_in_service() {
	local label=$1 problems="" start status
	for start in 1 2 3 4; do
		if ! loader_start; then
			problems="$problems start $start: the loader starts golden;"
			break
		fi
		status=0
		health || status=$?
		[ "$status $(loader_tries)" = "0 0" ] || problems="$problems start $start: exit $status, tries $(loader_tries), $(head -c 200 "$work/err");"
	done
	if [ -z "$problems" ]; then ok "$label: 4 starts in service, each resets the counter"; else not_ok "$label: 4 starts in service, each resets the counter" "$problems"; fi
}

for newest in 0 1; do
	stale=$((1 - newest))
	where="newest trial record in copy $newest"
	restore confirm-trial
	craft newest=$newest slot_a=2 $stale:flags=4 $newest:flags=0
	expect_values "$where: as set-primary leaves it" slot_a_status=trial primary=A copy_pending=0 record_sequence=101
	snapshot updated
	run 0 "$where: the loader counted a start" --admin tries 1
	state --dry-run mark-good > "$work/dry" 2>&1 || true
	check "$where: a dry run of mark-good plans record, counter, mirror" \
		[ "$(sed -n 's/^dry-run: write \([a-z]*\) .* offset \([0-9]*\) .*/\1 \2/p' "$work/dry" | tr '\n' ' ')" = "metadata $((stale * 4096)) misc $((2046 * 512)) metadata $((newest * 4096)) " ]
	run 0 "$where: mark-good" mark-good
	expect_values "$where: good, tries 0" slot_a_status=good primary=A copy_pending=0 tries=0 record_copy_0=valid record_copy_1=valid
	check "$where: mark-good wrote the record and one mirror" [ "$(shown)" = "$(sequences "$newest" 103 102 "$newest")" ]
	check "$where: both copies say the same" mirrored
	compare_readers "$where: the pair mark-good leaves"
	before=$(records_hash)
	run 0 "$where: mark-good again" mark-good
	run 0 "$where: userspace-up" userspace-up
	run 0 "$where: manual-good off" manual-good off
	check "$where: matching copies are not written again" [ "$(records_hash)" = "$before" ]
	state_tool=io-fault
	for copy in 0 1; do
		fault_env=(FAIL_RECORD_READ=$((1 << copy)))
		stays_in_service "$where: copy $copy unreadable after mark-good"
		check "$where: copy $copy unreadable: no record write" [ "$(records_hash)" = "$before" ]
		run 0 "$where: copy $copy unreadable: mark-good on a good survivor" mark-good
		check "$where: copy $copy unreadable: mark-good on a good survivor writes no record" [ "$(records_hash)" = "$before" ]
		state --admin tries 0 > /dev/null 2>&1
	done
	fault_env=()

	restore updated
	run 0 "$where: tries 1 before a failing mirror" --admin tries 1
	survivor=$(copy_hash "$newest")
	fault_env=(FAIL_RECORD_WRITE=2)
	run_says 0 "$where: mark-good with a failing mirror write only warns" "the second record copy was not refreshed" mark-good
	fault_env=()
	expect_values "$where: good and tries 0 without the mirror" slot_a_status=good tries=0
	check "$where: the failing mirror write changed nothing" [ "$(copy_hash "$newest")" = "$survivor" ]
	restore updated
	fault_env=(WALLVIEW_STATE_TEST_CORRUPT_READBACK=3)
	run_says 0 "$where: mark-good with a wrong mirror read back only warns" "the second record copy was not refreshed" mark-good
	fault_env=()
	expect_values "$where: good and tries 0 after a wrong mirror read back" slot_a_status=good tries=0
	for cut in 1 2 3; do
		restore updated
		run 0 "$where: tries 1 before the cut" --admin tries 1
		fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=$cut)
		run 137 "$where: mark-good cut after write $cut" mark-good
		fault_env=()
		expect_values "$where: cut after write $cut: good" slot_a_status=good primary=A copy_pending=0 tries=$((cut == 1 ? 1 : 0))
		stays_in_service "$where: after a cut at write $cut"
		check "$where: after a cut at write $cut: the next start leaves equal copies" mirrored
	done

	restore updated
	craft newest=$newest slot_a=2 flags=0 repair=0 $newest:slot_a=3
	loader 'write_tries 1' > /dev/null 2>&1
	snapshot stale-pair
	for command in userspace-up "manual-good off" mark-good; do
		restore stale-pair
		fault_env=()
		run 0 "$where: $command on a stale pair" $command
		check "$where: $command on a stale pair: one record write" [ "$(shown)" = "$(sequences "$newest" 101 102 "$stale")" ]
		check "$where: $command on a stale pair: both copies say the same" mirrored
		restore stale-pair
		flip_byte "$P_METADATA" $((stale * 4096 + 100))
		run 0 "$where: $command with an invalid second copy" $command
		check "$where: $command replaces the invalid copy" [ "$(shown)" = "$(sequences "$newest" 101 102 "$stale")" ]
		compare_readers "$where: the pair $command leaves"
		for fault in DROP_RECORD_WRITE FAIL_RECORD_WRITE; do
			restore stale-pair
			before=$(records_hash)
			fault_env=($fault=1)
			run_says 0 "$where: $command with $fault for the mirror only warns" "the second record copy was not refreshed" $command
			fault_env=()
			check "$where: $command with $fault: both records unchanged" [ "$(records_hash)" = "$before" ]
			if [ "$command" = "manual-good off" ]; then expected_tries=1; else expected_tries=0; fi
			check "$where: $command with $fault: tries $expected_tries" [ "$(loader_tries)" = "$expected_tries" ]
		done
	done
	restore stale-pair
	run 0 "$where: manual-good on" manual-good on
	check "$where: manual-good on writes the record and one mirror" [ "$(shown)" = "$(sequences "$newest" 103 102 "$newest")" ]
	check "$where: manual-good on: both copies say the same" mirrored
	expect_values "$where: the manual flag is set" manual_good=1 slot_a_status=good
	unset state_tool
done

section "mark-good with one unreadable record copy"
refused_unchanged() {
	local label=$1 text=$2 before
	shift 2
	before=$(records_hash)
	loader 'write_tries 1' > /dev/null 2>&1
	run_says 1 "copy $copy unreadable: $label" "$text" "$@"
	check "copy $copy unreadable: $label: records and counter unchanged" [ "$(records_hash) $(loader_tries)" = "$before 1" ]
}
state_tool=io-fault
for copy in 0 1; do
	survivor=$((1 - copy))
	for pending in 0 4; do
		if [ "$pending" = 4 ]; then newest=$copy; else newest=$survivor; fi
		where="copy $copy unreadable, survivor on trial with flags $pending"
		sequence=$((newest == survivor ? 101 : 100))
		restore confirm-trial
		craft newest=$newest slot_a=2 flags=0 $survivor:flags=$pending
		run 0 "$where: the loader counted a start" --admin tries 1
		snapshot half-trial
		kept=$(copy_hash "$survivor")
		before=$(records_hash)

		fault_env=(FAIL_RECORD_READ=$((1 << copy)) HEAL_ON_WRITE=1)
		run 0 "$where: mark-good rewrites the unreadable copy" mark-good
		fault_env=()
		expect_values "$where: good, tries 0" slot_a_status=good slot_b_status=good primary=A copy_pending=0 tries=0 \
			record_sequence=$((sequence + 1)) record_copy_0=valid record_copy_1=valid
		check "$where: the survivor is untouched in the same call" [ "$(copy_hash "$survivor")" = "$kept" ]
		compare_readers "$where: the rewritten pair"
		snapshot rewritten
		fault_env=(FAIL_RECORD_READ=$((1 << survivor)))
		stays_in_service "$where: the old survivor unreadable after the rewrite"
		fault_env=()
		restore rewritten
		run 0 "$where: the next userspace-up" userspace-up
		check "$where: the next userspace-up mirrors the rewritten record" mirrored
		check "$where: and writes one record" [ "$(shown)" = "$(sequences "$copy" $((sequence + 1)) $((sequence + 2)) "$survivor")" ]
		for failing in 0 1; do
			fault_env=(FAIL_RECORD_READ=$((1 << failing)))
			stays_in_service "$where: copy $failing unreadable after the mirror"
		done

		for fault in DROP_RECORD_WRITE FAIL_RECORD_WRITE; do
			restore half-trial
			fault_env=(FAIL_RECORD_READ=$((1 << copy)) $fault=1)
			started=$(date +%s%N)
			run 3 "$where: $fault: mark-good fails" mark-good
			elapsed_ms=$((($(date +%s%N) - started) / 1000000))
			check "$where: $fault: it gives up well inside 10 s (${elapsed_ms} ms)" [ "$elapsed_ms" -ge 1900 -a "$elapsed_ms" -lt 5000 ]
			check "$where: $fault: records and counter unchanged" [ "$(records_hash) $(loader_tries)" = "$before 1" ]
		done
		restore half-trial
		fault_env=(FAIL_RECORD_READ=$((1 << copy)))
		run 3 "$where: the copy stays unreadable after the write" mark-good
		check "$where: the survivor and the counter are untouched" [ "$(copy_hash "$survivor") $(loader_tries)" = "$kept 1" ]
		for cut in 1 2; do
			restore half-trial
			fault_env=(FAIL_RECORD_READ=$((1 << copy)) HEAL_ON_WRITE=1 WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=$cut)
			run 137 "$where: the rewrite cut after write $cut" mark-good
			fault_env=()
			expect_values "$where: cut after write $cut: good" slot_a_status=good primary=A copy_pending=0 tries=$((cut == 1 ? 1 : 0))
			check "$where: cut after write $cut: the survivor is untouched" [ "$(copy_hash "$survivor")" = "$kept" ]
			stays_in_service "$where: after a cut at write $cut"
		done

		for reads in 3 12; do
			restore half-trial
			fault_env=(FAIL_RECORD_READ=$((1 << copy)) FAIL_FIRST_RECORD_READS=$reads)
			run 0 "$where: the read error passes after $reads reads" mark-good
			fault_env=()
			expect_values "$where: $reads failed reads: good, tries 0" slot_a_status=good primary=A copy_pending=0 tries=0 \
				record_sequence=103
			check "$where: $reads failed reads: the normal path with a mirror" mirrored
		done
		restore half-trial
		fault_env=(FAIL_RECORD_READ=$((1 << copy)) FAIL_FIRST_RECORD_READS=15)
		run 0 "$where: the read error passes only after the fourth re-read" mark-good
		fault_env=()
		check "$where: the copy was rewritten and the survivor kept" [ "$(copy_hash "$survivor")" = "$kept" ]
		expect_values "$where: rewritten after 15 failed reads" slot_a_status=good record_sequence=$((sequence + 1)) tries=0
	done

	fault_env=(FAIL_RECORD_READ=$((1 << copy)) HEAL_ON_WRITE=1)
	restore confirm-trial
	for primary in 0 2; do
		craft newest=$survivor slot_a=2 flags=0 primary=$primary
		refused_unchanged "another primary ($primary)" "refusing to confirm" mark-good
	done
	craft newest=$survivor slot_a=2 flags=4 primary=2
	refused_unchanged "another primary with a pending copy" "refusing to confirm" mark-good
	cmdline=$CMDLINE_B
	craft newest=$survivor slot_a=3 slot_b=2 flags=0 primary=2
	refused_unchanged "the boot copy names the other slot" "refusing to confirm" mark-good
	cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
	for status in 0 1 4; do
		craft newest=$survivor slot_a=$status flags=0 primary=1
		refused_unchanged "booted slot with status $status" "neither on trial nor good" mark-good
	done
	craft newest=$survivor slot_a=2 flags=1 primary=1
	refused_unchanged "manual flag without --manual" "manual mark-good flag" mark-good
	boottime=59
	refused_unchanged "mark-good at 59 s of uptime" "before 60 s" mark-good --manual
	boottime=3600
	run 0 "copy $copy unreadable: manual flag with --manual" mark-good --manual
	restore confirm-trial
	record_copies unknown.copies
	python3 -I "$work/record.py" format "$work/unknown.copies" 2 "$work/unknown.format2"
	sudo dd if="$work/unknown.format2" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
	refused_unchanged "the survivor has an unknown format" "unknown format" mark-good
	restore confirm-trial
	flip_byte "$P_METADATA" $((survivor * 4096 + 100))
	refused_unchanged "the survivor is invalid" "no valid state record" mark-good
	restore confirm-trial
	record_copies healed.copies
	python3 -I "$work/record.py" format "$work/healed.copies" 2 "$work/healed.format2"
	sudo dd if="$work/healed.format2" of="$P_METADATA" bs=4096 skip="$copy" seek="$copy" count=1 conv=notrunc,fsync status=none
	fault_env=(FAIL_RECORD_READ=$((1 << copy)) FAIL_FIRST_RECORD_READS=3)
	refused_unchanged "the copy reads again and has an unknown format" "unknown format" mark-good
done
restore confirm-trial
copy="0 and 1"
fault_env=(FAIL_RECORD_READ=3 HEAL_ON_WRITE=1)
refused_unchanged "no survivor" "cannot be read" mark-good

section "userspace-up with one unreadable record copy"
allowed_unchanged() {
	local before
	before=$(records_hash)
	loader 'write_tries 2' > /dev/null 2>&1
	run 0 "copy $copy unreadable: userspace-up: $1" userspace-up
	check "copy $copy unreadable: userspace-up: $1: only the counter is written" [ "$(records_hash) $(loader_tries)" = "$before 0" ]
}
for copy in 0 1; do
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	restore confirm-trial
	craft newest=$((1 - copy)) slot_a=3 slot_b=3 flags=0 primary=1
	allowed_unchanged "booted primary"
	craft slot_a=3 slot_b=3 flags=4 primary=1
	refused_unchanged "userspace-up: booted primary with a pending copy" "cannot confirm" userspace-up
	for status in 0 1 2 4; do
		craft slot_a=3 slot_b=$status flags=0 primary=2
		allowed_unchanged "rolled back from a primary with status $status"
	done
	craft slot_a=3 slot_b=3 flags=2 primary=2
	allowed_unchanged "switched from a good primary after a retry"
	craft slot_a=3 slot_b=3 flags=0 primary=2
	refused_unchanged "userspace-up: another good primary without a retry" "cannot confirm" userspace-up
	craft slot_a=3 slot_b=3 flags=0 primary=0
	refused_unchanged "userspace-up: no primary" "cannot confirm" userspace-up
	craft slot_a=2 slot_b=3 flags=0 primary=1
	refused_unchanged "userspace-up: a trial survivor" "is not good" userspace-up
	cmdline=$CMDLINE_B
	for status in 2 4; do
		craft slot_a=$status slot_b=3 flags=0 primary=1
		refused_unchanged "userspace-up: the boot copy names the other slot with status $status" "cannot confirm" userspace-up
	done
	cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
done

section "slowly failing record reads"
slow_read() {
	local label=$1 expected=$2 delay=$3 reads=$4 limit=$5 status=0 started elapsed_ms count
	shift 5
	fault_env+=(SLOW_RECORD_READ_MS="$delay")
	started=$(date +%s%N)
	state "$@" > "$work/out" 2> "$work/err" || status=$?
	elapsed_ms=$((($(date +%s%N) - started) / 1000000))
	count=$(grep -c '^slow failed read' "$work/err" || true)
	if [ "$status" = "$expected" ] && [ "$count" = "$reads" ] && [ "$elapsed_ms" -lt "$limit" ]; then
		ok "$label, $delay ms per failing read: exit $status after $count failing reads (${elapsed_ms} ms)"
	else
		not_ok "$label, $delay ms per failing read" "exit $status (want $expected), $count failing reads (want $reads), $elapsed_ms ms (limit $limit): $(head -c 400 "$work/err")"
	fi
}
for copy in 0 1; do
	survivor=$((1 - copy))
	for timing in "100 3 1000" "600 2 2000" "1200 1 2000" "3500 1 4500"; do
		read -r delay reads limit <<< "$timing"
		restore confirm-trial
		craft newest=$survivor slot_a=3 slot_b=3 flags=0 primary=1
		loader 'write_tries 2' > /dev/null 2>&1
		before=$(records_hash)
		fault_env=(FAIL_RECORD_READ=$((1 << copy)))
		slow_read "copy $copy unreadable: userspace-up" 0 "$delay" "$reads" "$limit" userspace-up
		check "copy $copy unreadable, $delay ms: only the counter is written" [ "$(records_hash) $(loader_tries)" = "$before 0" ]
	done
	restore confirm-trial
	craft newest=$survivor slot_a=2 flags=0 primary=1
	loader 'write_tries 1' > /dev/null 2>&1
	snapshot slow-trial
	kept=$(copy_hash "$survivor")
	for timing in "1200 2 4500" "2100 1 3500"; do
		read -r delay reads limit <<< "$timing"
		restore slow-trial
		fault_env=(FAIL_RECORD_READ=$((1 << copy)) HEAL_ON_WRITE=1)
		slow_read "copy $copy unreadable: mark-good rewrites it" 0 "$delay" "$reads" "$limit" mark-good
		fault_env=()
		expect_values "copy $copy unreadable, $delay ms: good, tries 0" slot_a_status=good primary=A tries=0
	done
	restore slow-trial
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	slow_read "copy $copy stays unreadable: mark-good fails" 3 1900 3 8000 mark-good
	check "copy $copy stays unreadable, 1900 ms: survivor and counter unchanged" [ "$(copy_hash "$survivor") $(loader_tries)" = "$kept 1" ]
done
for command in userspace-up mark-good; do
	restore slow-trial
	before=$(records_hash)
	fault_env=(FAIL_RECORD_READ=3)
	slow_read "both copies unreadable: $command" 1 1200 2 3500 "$command"
	check "both copies unreadable, 1200 ms: $command writes nothing" [ "$(records_hash) $(loader_tries)" = "$before 1" ]
done
fault_env=()
unset state_tool
restore copies

section "repair-record"
run_says 1 "repair-record refused with a valid record" "nothing to repair" repair-record
state status > "$work/status" 2>&1
sequence_before=$(value record_sequence)
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "clear cut after its first write" --admin clear
fault_env=()
expect_values "clear zeroes the older copy first: the record is unchanged" record=valid record_sequence="$sequence_before"
run 0 "clear" --admin clear
record_copies cleared.copies
check "clear invalidated both copies" [ "$(python3 -I "$work/record.py" show "$work/cleared.copies")" = "invalid invalid winner None" ]
boottime=30
run_says 1 "repair-record refused at 30 s of uptime" "before 60 s" repair-record
boottime=3600
cmdline=$CMDLINE_B
run_says 1 "repair-record refused when the boot copy names another slot" "booted slot's rauc.slot=" repair-record
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
run 0 "--admin tries 2" --admin tries 2
run 2 "usage: repair-record with an invalid version" repair-record a=b
sudo dd if="$work/copies.format2" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
run_says 1 "repair-record refuses to overwrite records of an unknown format" "unknown format" repair-record
sudo dd if=/dev/zero of="$P_METADATA" bs=512 seek=8 count=1 conv=notrunc,fsync status=none
run_says 1 "repair-record refuses with one copy of an unknown format" "unknown format" repair-record
sudo dd if=/dev/zero of="$P_METADATA" bs=512 count=1 conv=notrunc,fsync status=none
run 0 "repair-record with a valid golden and a version" repair-record 2026.12.10
expect_values "repaired: A good with the boot copy's references and the version, B bad, golden adopted, tries 0" record=valid primary=A slot_a_version=2026.12.10 \
	slot_a_status=good slot_b_status=bad slot_a_boot_length="$(length_of b.img)" slot_a_boot_sha256="$(sha_of b.img)" \
	golden_length="$(length_of golden.img)" golden_sha256="$(sha_of golden.img)" tries=0
run 0 "clear again" --admin clear
flip_byte "$P_BACKUP" 9000
run_says 0 "repair-record with an invalid golden" "golden not adopted" repair-record
expect_values "repaired without golden references" record=valid slot_a_status=good golden_length=0
flip_byte "$P_BACKUP" 9000
restore copies

section "boot image checks"
snapshot images
for bad in badid:"header id does not match" badpage:"page size is not 2048" huge:"larger than 64 MiB" \
	hasslot:"already contains rauc.slot=" longcmd:"does not fit 511 bytes" nokernel:"kernel size is 0"; do
	write_image "$work/${bad%%:*}.img" "$P_STBACK"
	run_says 1 "slot-adopt refuses ${bad%%:*}" "${bad#*:}" --admin slot-adopt A
done
write_image "$work/badid.slot" "$P_SYSTEM"
run 0 "expect --admin B with the values of an image with a wrong id" expect --admin B 2026.12.4 "$(length_of badid.slot)" "$(sha_of badid.slot)"
before=$(fingerprint)
run_says 1 "set-primary refuses a slot whose header id does not match" "header id does not match" set-primary B
check "refused set-primary wrote nothing" [ "$(fingerprint)" = "$before" ]
write_image "$work/badid.img" "$P_BACKUP"
run_says 1 "golden-adopt refuses a golden with a wrong id" "header id does not match" --admin golden-adopt
write_image "$work/golden.img" "$P_BACKUP"
run 0 "init" --admin init
run 0 "slot-set A status=installing" --admin slot-set A status=installing
cmdline=$CMDLINE_LEGACY
run_says 1 "set-primary refuses installing without expected values" "without expected image values" set-primary A
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
write_image "$work/a2.slot" "$P_STBACK"
restore images

section "targets in use"
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
free_loop=$(sudo losetup -f)
run 0 "an unconfigured loop device ($free_loop) does not refuse" --admin tries 3
head -c "$MIB" /dev/zero > "$work/regular.img"
attach regular -r "$work/regular.img"
run 0 "a loop backed by a regular file does not refuse" --admin tries 3
detach "$regular"
attach range -r -o 4096 --sizelimit 512 "$P_METADATA"
run_says 1 "a loop on the record range of metadata refuses a record write" "overlaps the writable range of partition metadata" manual-good on
run 0 "readers ignore loop devices" status
detach "$range"
attach range -r -o $((64 * MIB - 4096)) --sizelimit 8192 "$P_CACHE"
run_says 1 "a loop overlapping the end of the boot area refuses set-primary" "overlaps the writable range of partition cache" set-primary B
run_says 1 "the same refusal in a dry run" "overlaps the writable range of partition cache" --dry-run set-primary B
detach "$range"
attach range -r -o $((2046 * 512)) --sizelimit 512 "$P_MISC"
run_says 1 "a loop on the counter sector refuses tries" "overlaps the writable range of partition misc" --admin tries 4
detach "$range"
attach whole -r "$disk"
run_says 1 "a loop on the whole disk refuses writes" "overlaps the writable range" --admin tries 4
run 0 "a loop on the whole disk does not stop readers" status
detach "$whole"
attach regular -r "$work/regular.img"
hidden_status=0
sudo unshare -m sh -c 'mount --bind /dev/null "$1" && mount --bind "$2" /proc/cmdline && exec "$3" --admin tries 3' sh \
	"$regular" "$(cmdline_file)" "$work/wallview-state" > "$work/out" 2> "$work/err" || hidden_status=$?
if [ "$hidden_status" = 1 ] && grep -q "has no usable node" "$work/err"; then
	ok "a configured loop device without a usable /dev node refuses"
else
	not_ok "a configured loop device without a usable /dev node refuses" "exit $hidden_status: $(cat "$work/err")"
fi
detach "$regular"
attach range -r -o $((8 * MIB)) "$P_METADATA"
run 0 "a loop on metadata beyond the record range does not refuse" manual-good off
detach "$range"
sudo dd if="$P_METADATA" of="$work/metadata.full" bs=1M status=none
sudo mkfs.ext2 -q -F "$P_METADATA" > /dev/null 2>&1
mkdir "$work/mnt"
mount_status=0
sudo unshare -m sh -c 'mount -t ext2 "$1" "$2" && mount --bind "$3" /proc/cmdline && exec "$4" --admin init' sh \
	"$P_METADATA" "$work/mnt" "$(cmdline_file)" "$work/wallview-state" > "$work/out" 2> "$work/err" || mount_status=$?
if [ "$mount_status" = 1 ] && grep -q "is mounted" "$work/err"; then ok "a directly mounted metadata partition refuses"; else not_ok "a directly mounted metadata partition refuses" "exit $mount_status: $(cat "$work/err")"; fi
sudo dd if="$work/metadata.full" of="$P_METADATA" bs=1M conv=notrunc,fsync status=none
if command -v dmsetup > /dev/null; then
	dm_name=wvstate-test-$$
	sudo dmsetup create "$dm_name" --table "0 16 linear $P_METADATA 0"
	run_says 1 "a device-mapper holder on metadata refuses" "is held by" manual-good on
	sudo dmsetup remove "$dm_name"
	dm_name=""
fi
expect_values "record intact after the target tests" record=valid slot_a_status=good

section "dry run and wallview.test=1 write nothing"
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
run 0 "expect B for the dry runs (a boot image that differs from the boot copy)" expect B 2026.12.5 "$(length_of a.slot)" "$(sha_of a.slot)"
write_image "$work/a.slot" "$P_SYSTEM"
before=$(fingerprint)
state --dry-run set-primary B > "$work/dry" 2>&1 || true
check "--dry-run set-primary plans record, boot copy and counter writes" \
	[ "$(grep -c '^dry-run: write ' "$work/dry")" = 6 ]
check "--dry-run lists partition, device, offset and length" grep -qE "^dry-run: write metadata $P_METADATA offset (0|4096) length 512$" "$work/dry"
check "--dry-run lists the body of the boot copy" grep -qx "dry-run: write cache $P_CACHE offset 512 length $(($(length_of a.img) - 512))" "$work/dry"
for command in "--admin init" "--admin clear" "--admin tries 7" "mark-good" "userspace-up" "manual-good on" "set-state B bad"; do
	run 0 "--dry-run $command" --dry-run $command
done
check "--dry-run wrote nothing" [ "$(fingerprint)" = "$before" ]
status=0
state --dry-run --admin tries 7 > /dev/full 2> /dev/null || status=$?
check "a dry run whose output is lost fails (exit $status)" [ "$status" = 1 ]
cmdline="rauc.slot=A $CMD_b wallview.slot=primary wallview.test=1"
run_says 0 "wallview.test=1: set-primary is a dry run" "dry-run: write cache" set-primary B
for command in "--admin init" "--admin clear" "--admin tries 7" "mark-good" "userspace-up" "manual-good on" "reconcile"; do
	run 0 "wallview.test=1: $command" $command
done
check "wallview.test=1 wrote nothing" [ "$(fingerprint)" = "$before" ]
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"

section "counter and the frozen loader"
tries_problems=""
for value in 0 1 2 3 9 10 99 100 999 1000 9998 9999; do
	state --admin tries "$value" > /dev/null 2>&1 || tries_problems="$tries_problems write $value failed;"
	[ "$(loader_tries)" = "$value" ] || tries_problems="$tries_problems loader read $(loader_tries) for $value;"
	[ "$(state tries 2>/dev/null)" = "$value" ] || tries_problems="$tries_problems tool read back $(state tries) for $value;"
	printf 'WALLVIEW-TRIES=%s' "$value" | dd bs=512 conv=sync status=none > "$work/expected-sector"
	sudo dd if="$P_MISC" bs=512 skip=2046 count=1 status=none | cmp -s - "$work/expected-sector" ||
		tries_problems="$tries_problems sector is not exactly WALLVIEW-TRIES=$value padded with NUL bytes;"
done
if [ -z "$tries_problems" ]; then ok "loader read_tries reads every counter value the tool writes (0 to 9999)"; else not_ok "counter values" "$tries_problems"; fi
tries_problems=""
for value in 0 1 2 3 4 9999; do
	loader "write_tries $value"
	[ "$(state tries 2>/dev/null)" = "$value" ] || tries_problems="$tries_problems $value;"
done
if [ -z "$tries_problems" ]; then ok "the tool reads what the loader's write_tries writes"; else not_ok "loader write_tries" "$tries_problems"; fi
printf 'garbage' | sudo dd of="$P_MISC" bs=512 seek=2046 count=1 conv=sync,fsync status=none
check "an invalid counter reads as 0, as in the loader" [ "$(state tries 2>/dev/null)" = 0 ] && check "the loader agrees" [ "$(loader_tries)" = 0 ]
run 0 "tries 0" --admin tries 0

section "command line changes with the same kernel and ramdisk"
make_boot_like() {
	local dir=$work/img-$1
	mkdir -p "$dir"
	cp -r "$work/img-$2/." "$dir/"
	python3 -I "$WALLVIEW/tools/mkbootimg.py" --kernel "$dir/kernel" --ramdisk "$dir/initrd" --dtb "$dir/vendor.dtb" \
		--cmdline "$3" --output "$work/$1.img" > /dev/null
}
snapshot cmdline-changes
long=$(printf 'x%.0s' $(seq 1 440))
make_boot_like tailone b "${long}one"
make_boot_like tailtwo b "${long}two"
make_boot_like shortone b "short=one $CMD_b"
make_boot_like shorttwo b "short=two $CMD_b"
for image in tailone tailtwo shortone shorttwo; do
	make_slot "$image" "$image"
done
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"
run 0 "expect B (a 443-byte command line ending in 'one')" expect B 2026.12.6 "$(length_of tailone.slot)" "$(sha_of tailone.slot)"
write_image "$work/tailone.slot" "$P_SYSTEM"
run 0 "set-primary B" set-primary B
expect_loader "frozen loader boots B with the long command line" tailone "rauc.slot=B ${long}one"
cmdline="rauc.slot=B ${long}one wallview.slot=primary"
run 0 "B: mark-good" mark-good
run 0 "expect A (the same command line ending in 'two', past byte 447 of the boot copy's)" expect A 2026.12.7 "$(length_of tailtwo.slot)" "$(sha_of tailtwo.slot)"
write_image "$work/tailtwo.slot" "$P_STBACK"
state --dry-run set-primary A > "$work/dry" 2>&1 || true
check "a command line change in sector 1 takes the full copy" [ "$(grep -c 'dry-run: write cache' "$work/dry")" = 3 ]
run 0 "set-primary A" set-primary A
expect_loader "frozen loader boots A with the changed end of the command line" tailtwo "rauc.slot=A ${long}two"
cmdline="rauc.slot=A ${long}two wallview.slot=primary"
run 0 "A: mark-good" mark-good
run 0 "expect B (short=one)" expect B 2026.12.8 "$(length_of shortone.slot)" "$(sha_of shortone.slot)"
write_image "$work/shortone.slot" "$P_SYSTEM"
run 0 "set-primary B" set-primary B
expect_loader "frozen loader boots B with short=one" shortone "rauc.slot=B short=one $CMD_b"
cmdline="rauc.slot=B short=one $CMD_b wallview.slot=primary"
run 0 "B: mark-good" mark-good
run 0 "expect A (short=two)" expect A 2026.12.9 "$(length_of shorttwo.slot)" "$(sha_of shorttwo.slot)"
write_image "$work/shorttwo.slot" "$P_STBACK"
state --dry-run set-primary A > "$work/dry" 2>&1 || true
check "a command line change in sector 0 takes the sector-0-only path" [ "$(grep -c 'dry-run: write cache' "$work/dry")" = 1 ]
run 0 "set-primary A" set-primary A
expect_loader "frozen loader boots A with short=two" shorttwo "rauc.slot=A short=two $CMD_b"
restore cmdline-changes
write_image "$work/a2.slot" "$P_STBACK"
cmdline="rauc.slot=A $CMD_b wallview.slot=primary"

section "golden decisions"
snapshot pre-golden
cmdline_before_golden=$cmdline
golden_options=()
golden() {
	local expected=$1 label=$2 pair status=0 mismatch=""
	shift 2
	state golden-repair "${golden_options[@]}" > "$work/out" 2> "$work/err" || status=$?
	[ "$status" = "$expected" ] || mismatch=" exit $status (want $expected)"
	for pair in "$@"; do
		grep -qxF -- "$pair" "$work/out" || mismatch="$mismatch missing $pair"
	done
	if [ -z "$mismatch" ]; then ok "$label"; else not_ok "$label" "$mismatch: $(tr '\n' ' ' < "$work/out" | head -c 400) $(head -c 300 "$work/err")"; fi
}
zero_boot_copy() { sudo dd if=/dev/zero of="$P_CACHE" bs=512 count=1 conv=notrunc,fsync status=none; }
cache_hash() { sudo dd if="$P_CACHE" bs=1M count=8 status=none | sha256sum | cut -d' ' -f1; }
cmdline=$CMDLINE_A
write_image "$work/a.slot" "$P_STBACK"
write_image "$work/b.slot" "$P_SYSTEM"
write_image "$work/golden.img" "$P_BACKUP"
run 0 "golden setup: init" --admin init
run 0 "golden setup: slot-adopt A" --admin slot-adopt A
run 0 "golden setup: slot-adopt B" --admin slot-adopt B
run 0 "golden setup: A good, B good" --admin slot-set A status=good version=2026.12.1
run 0 "golden setup: B good" --admin slot-set B status=good version=2026.12.2
run 0 "golden setup: golden-adopt" --admin golden-adopt
run 0 "golden setup: set-primary A from the good slot A" set-primary A
run 0 "golden setup: tries 3 (the loader's golden turn)" --admin tries 3
expect_values "golden base: A good and primary, B good" primary=A slot_a_status=good slot_b_status=good tries=3 repair_counter=0
snapshot golden-base
cmdline=$CMDLINE_GOLDEN

cmdline="rauc.slot=A $CMDLINE_GOLDEN"
run_says 1 "golden-repair refused with rauc.slot= next to wallview.slot=golden" "runs only in golden" golden-repair
cmdline=$CMDLINE_A
run_says 1 "golden-repair refused on a slot" "runs only in golden" golden-repair
run_says 0 "golden-decide on a slot reports the decision" "decision=retry" golden-decide
cmdline=$CMDLINE_GOLDEN
before=$(fingerprint)
run_says 0 "golden-decide in golden" "decision=retry" golden-decide
check "golden-decide wrote nothing" [ "$(fingerprint)" = "$before" ]

run 0 "rescue hold: tries 95" --admin tries 95
before=$(fingerprint)
golden 1 "rescue hold: rescue only" decision=rescue-hold action=rescue-only
check "rescue hold: nothing written" [ "$(fingerprint)" = "$before" ]
restore golden-base

run 0 "no record: clear" --admin clear
before=$(fingerprint)
golden 1 "no valid record: rescue only" decision=no-record action=rescue-only
check "no valid record: nothing written" [ "$(fingerprint)" = "$before" ]
restore golden-base

record_copies golden.copies
python3 -I "$work/record.py" format "$work/golden.copies" 2 "$work/golden.format2"
sudo dd if="$work/golden.format2" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
before=$(fingerprint)
golden 1 "a copy of an unknown format: rescue only" decision=unknown-format action=rescue-only
check "unknown format: nothing written" [ "$(fingerprint)" = "$before" ]
restore golden-base
state_tool=io-fault
for copy in 0 1; do
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	before=$(fingerprint)
	golden 1 "golden cannot read copy $copy: rescue only" decision=read-error action=rescue-only
	check "golden cannot read copy $copy: nothing written" [ "$(fingerprint)" = "$before" ]
	restore golden-base
done
fault_env=()
unset state_tool

write_image "$work/legacy.img" "$P_CACHE"
before=$(fingerprint)
golden 1 "legacy boot copy without rauc.slot=: rescue only" decision=legacy action=rescue-only
check "legacy boot copy: nothing written" [ "$(fingerprint)" = "$before" ]
restore golden-base

cmdline=$CMDLINE_A
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=2)
run 137 "copy pending: set-primary B cut after the record and the zeroed sector 0" set-primary B
fault_env=()
cmdline=$CMDLINE_GOLDEN
expect_values "copy pending: B primary on trial, pending" primary=B slot_b_status=trial copy_pending=1
snapshot golden-pending
golden 0 "no magic, copy pending: copy A" decision=copy-interrupted action=copy source=A switched=0
expect_values "copy pending: B bad (copy interrupted), A primary, counter 1, tries 0" primary=A slot_a_status=good \
	slot_b_status=bad slot_b_reason=copy-interrupted copy_pending=0 repair_counter=1 tries=0 switched_by_golden=0 retry=0
expect_loader "copy pending: the frozen loader boots A" a "rauc.slot=A $CMD_a"
restore golden-pending
run 0 "copy pending, A bad" --admin slot-set A status=bad reason=trial-failed
cache_before=$(cache_hash)
golden 1 "no magic, copy pending, no good slot: rescue with a message" decision=copy-interrupted action=rescue \
	"message=no slot can be started: slot A is bad (trial-failed), slot B is bad (copy-interrupted)"
expect_values "no good slot: B marked bad, counter and tries unchanged" slot_b_status=bad slot_b_reason=copy-interrupted \
	repair_counter=0 tries=3
check "no good slot: boot copy untouched" [ "$(cache_hash)" = "$cache_before" ]
restore golden-base

zero_boot_copy
golden 0 "no magic, nothing pending: copy the primary A" decision=no-boot-copy action=copy source=A switched=0
expect_values "no magic: A primary and good, counter 1" primary=A slot_a_status=good slot_b_status=good repair_counter=1 tries=0
expect_loader "no magic: the frozen loader boots A" a "rauc.slot=A $CMD_a"
restore golden-base

zero_boot_copy
flip_byte "$P_STBACK" 5000
golden 0 "no magic, primary fails verification: copy B" decision=no-boot-copy action=copy source=B switched=1 \
	"slot_a_rejected=the header id does not match the content"
expect_values "switched to B: B primary, switched flag" primary=B slot_a_status=good slot_b_status=good switched_by_golden=1 repair_counter=1
expect_loader "switched to B: the frozen loader boots B" b "rauc.slot=B $CMD_b"
flip_byte "$P_STBACK" 5000
restore golden-base

zero_boot_copy
flip_byte "$P_STBACK" 5000
flip_byte "$P_SYSTEM" 5000
golden 1 "no magic, neither slot verifies: rescue with a message" decision=no-boot-copy action=rescue \
	"message=no slot can be started: slot A: the header id does not match the content, slot B: the header id does not match the content"
flip_byte "$P_STBACK" 5000
flip_byte "$P_SYSTEM" 5000
restore golden-base

cmdline=$CMDLINE_A
run 0 "trial: set-primary B" set-primary B
run 0 "trial: tries 3" --admin tries 3
cmdline=$CMDLINE_GOLDEN
snapshot golden-trial
golden 0 "boot copy names B on trial: B bad, copy A" decision=trial-failed action=copy boot_copy=B source=A switched=0
expect_values "trial failed: B bad (trial failed), A primary" primary=A slot_b_status=bad slot_b_reason=trial-failed \
	repair_counter=1 tries=0 switched_by_golden=0
expect_loader "trial failed: the frozen loader boots A" a "rauc.slot=A $CMD_a"
restore golden-trial
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=2)
run 137 "trial failed: golden cut after its record and the zeroed sector 0" golden-repair
fault_env=()
expect_values "cut golden: the record came first" primary=A slot_b_status=bad slot_b_reason=trial-failed copy_pending=0 repair_counter=1
golden 0 "after the cut: no magic, nothing pending, copy the primary A" decision=no-boot-copy action=copy source=A
expect_loader "after the cut: the frozen loader boots A" a "rauc.slot=A $CMD_a"
restore golden-trial
zero_boot_copy
golden 0 "no magic, primary B on trial: copy B again" decision=no-boot-copy action=copy source=B switched=0
expect_values "B copied again, still on trial" primary=B slot_b_status=trial slot_a_status=good
restore golden-trial
run 0 "trial, A bad" --admin slot-set A status=bad reason=trial-failed
cache_before=$(cache_hash)
golden 1 "trial failed, no good slot: rescue with a message" decision=trial-failed action=rescue \
	"message=no slot can be started: slot A is bad (trial-failed), slot B is bad (trial-failed)"
expect_values "trial failed, no good slot: B bad stored, tries unchanged" slot_b_status=bad slot_b_reason=trial-failed tries=3 repair_counter=0
check "trial failed, no good slot: boot copy untouched" [ "$(cache_hash)" = "$cache_before" ]
restore golden-base

run 0 "boot copy names a slot that is installing" --admin slot-set A status=installing
golden 0 "boot copy names an installing slot: treated as trial failed, copy B" decision=bad-slot action=copy boot_copy=A source=B
expect_values "installing slot: A bad (trial failed)" primary=B slot_a_status=bad slot_a_reason=trial-failed
restore golden-base
cmdline=$CMDLINE_A
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "set-primary B cut after its first record write" set-primary B
fault_env=()
cmdline=$CMDLINE_GOLDEN
golden 0 "boot copy names A, copy pending for B: B bad, retry A" decision=retry action=retry boot_copy=A
expect_values "pending for another slot: B bad (copy interrupted), A primary" primary=A slot_b_status=bad \
	slot_b_reason=copy-interrupted copy_pending=0 retry=1
restore golden-base
run 0 "bad slot: A set bad by hand" --admin slot-set A status=bad
golden 0 "boot copy names a bad slot: treated as trial failed, copy B" decision=bad-slot action=copy boot_copy=A source=B switched=0
expect_values "bad slot: A bad (trial failed), B primary" primary=B slot_a_status=bad slot_a_reason=trial-failed switched_by_golden=0
expect_loader "bad slot: the frozen loader boots B" b "rauc.slot=B $CMD_b"
restore golden-base

cache_before=$(cache_hash)
golden 0 "good slot failed twice, id matches: retry" decision=retry action=retry boot_copy=A source=none
expect_values "retry: flag set, counter 1, tries 0" primary=A retry=1 repair_counter=1 tries=0 switched_by_golden=0
check "retry: boot copy untouched" [ "$(cache_hash)" = "$cache_before" ]
run 0 "retry failed twice again: tries 3" --admin tries 3
snapshot golden-retried
golden 0 "good slot failed twice after the retry: switch to B" decision=switch action=copy source=B switched=1
expect_values "switch: B primary, retry cleared, switched flag, counter 2" primary=B slot_a_status=good slot_b_status=good \
	retry=0 switched_by_golden=1 repair_counter=2 tries=0
expect_loader "switch: the frozen loader boots B" b "rauc.slot=B $CMD_b"
run 0 "B failed twice: tries 3" --admin tries 3
golden 0 "B failed twice: retry (third repair)" decision=retry action=retry boot_copy=B
run 0 "B failed twice again: tries 3" --admin tries 3
before=$(fingerprint)
golden 1 "three repairs: rescue with a message" decision=repair-limit action=rescue \
	"message=3 repairs of the boot copy did not get a slot started"
check "repair limit: nothing written" [ "$(fingerprint)" = "$before" ]
cmdline=$CMDLINE_B
run 0 "set-primary A from the good slot B" set-primary A
expect_values "set-primary clears the switched flag, retry and the counter" primary=A switched_by_golden=0 retry=0 repair_counter=0
cmdline=$CMDLINE_GOLDEN
restore golden-retried
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "switch cut after its record write, before sector 0 is zeroed" golden-repair
fault_env=()
expect_values "cut switch: the record names B, the boot copy still A" primary=B switched_by_golden=1 retry=0 repair_counter=2
golden 0 "boot copy names A, record names B, nothing pending: finish the copy of B" decision=copy-unfinished action=copy \
	boot_copy=A source=B switched=0
expect_values "copy finished: B primary, the switched flag of the cut write kept, counter 3" primary=B slot_a_status=good \
	slot_b_status=good switched_by_golden=1 repair_counter=3 tries=0
expect_loader "copy finished: the frozen loader boots B" b "rauc.slot=B $CMD_b"
restore golden-retried
fault_env=(WALLVIEW_STATE_TEST_CORRUPT_READBACK=3)
run 3 "switch with a readback mismatch in the boot copy body: exit 3" golden-repair
fault_env=()
golden 0 "after the failed copy: no magic, copy the primary B" decision=no-boot-copy action=copy source=B
expect_loader "after the failed copy: the frozen loader boots B" b "rauc.slot=B $CMD_b"
restore golden-retried
run 0 "retried, B bad" --admin slot-set B status=bad reason=trial-failed
golden 1 "switch without another good slot: rescue with a message" decision=switch action=rescue \
	"message=no slot can be started: slot A: did not start after a retry, slot B is bad (trial-failed)"
restore golden-base

flip_byte "$P_CACHE" 3000
golden 0 "good slot, boot copy id mismatch: copy it again" decision=copy-again action=copy source=A switched=0 \
	"boot_copy_problem=the header id does not match the content"
expect_values "copy again: A primary, counter 1, no retry" primary=A retry=0 repair_counter=1 tries=0
expect_loader "copy again: the frozen loader boots A" a "rauc.slot=A $CMD_a"
restore golden-base
flip_byte "$P_CACHE" 3000
flip_byte "$P_STBACK" 5000
golden 0 "boot copy id mismatch, A fails verification: copy B" decision=copy-again action=copy source=B switched=1
flip_byte "$P_STBACK" 5000
restore golden-base

planned_writes() { sed -n 's/^dry-run: write \([a-z]*\) .*/\1/p' "$1" | tr '\n' ' '; }
state --dry-run golden-repair > "$work/dry" 2>&1 || true
check "retry: the counter is written before the record" [ "$(planned_writes "$work/dry")" = "misc metadata " ]
newest_copy() { shown | sed 's/.* //'; }
cut_retry() {
	restore "$1"
	cmdline=$CMDLINE_GOLDEN
	fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=$2)
	run 137 "$1: retry cut after write $2" golden-repair
	fault_env=()
	cmdline=$CMDLINE_A
}
run 0 "retry cuts: B is still installing" --admin slot-set B status=installing
snapshot retry-installing
restore golden-base
cmdline=$CMDLINE_A
fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
run 137 "retry cuts: set-primary B cut after its first record write" set-primary B
fault_env=()
snapshot retry-pending
for base in retry-installing retry-pending; do
	restore "$base"
	written=$((1 - $(newest_copy)))
	before=$(records_hash)
	for cut in 1 2; do
		cut_retry "$base" "$cut"
		[ "$cut" = 2 ] || check "$base: cut after write 1: both records unchanged" [ "$(records_hash)" = "$before" ]
		check "$base: cut after write $cut: tries 0" [ "$(loader_tries)" = 0 ]
		stays_in_service "$base: cut after write $cut"
		expect_values "$base: cut after write $cut: A confirmed itself" primary=A slot_a_status=good retry=0 repair_counter=0 copy_pending=0 tries=0
		cut_retry "$base" "$cut"
		flip_byte "$P_METADATA" $((written * 4096 + 100))
		stays_in_service "$base: cut after write $cut, copy $written torn"
		check "$base: cut after write $cut, copy $written torn: both copies say the same" mirrored
		state_tool=io-fault
		for copy in 0 1; do
			cut_retry "$base" "$cut"
			records=$(records_hash)
			fault_env=(FAIL_RECORD_READ=$((1 << copy)))
			stays_in_service "$base: cut after write $cut, copy $copy unreadable"
			fault_env=()
			check "$base: cut after write $cut, copy $copy unreadable: no record write" [ "$(records_hash)" = "$records" ]
		done
		unset state_tool
	done
	restore "$base"
	cmdline=$CMDLINE_GOLDEN
	state_tool=io-fault
	fault_env=(FAIL_RECORD_WRITE=1)
	run 3 "$base: retry with a failing record write: exit 3" golden-repair
	fault_env=()
	unset state_tool
	cmdline=$CMDLINE_A
	check "$base: retry with a failing record write: both records unchanged" [ "$(records_hash)" = "$before" ]
	stays_in_service "$base: retry with a failing record write"
done
starts_golden_next() {
	local label=$1
	if loader_start && loader_start && ! loader_start; then ok "$label"; else not_ok "$label" "tries $(loader_tries)"; fi
}
for base in retry-installing golden-base; do
	restore "$base"
	before=$(records_hash)
	for number in 1 2 3; do
		cmdline=$CMDLINE_GOLDEN
		fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=1)
		run_says 137 "$base: cut retry $number" "decision=retry" golden-repair
		fault_env=()
		starts_golden_next "$base: cut retry $number: two starts of A, then golden"
	done
	check "$base: three cut retries leave both records unchanged" [ "$(records_hash)" = "$before" ]
	golden 0 "$base: the first retry that is not cut" decision=retry action=retry boot_copy=A
	expect_values "$base: the first retry that is not cut sets the flag" retry=1 repair_counter=1 tries=0
	starts_golden_next "$base: after the finished retry: two starts of A, then golden"
	if [ "$base" = golden-base ]; then
		golden 0 "$base: no further retry, B is copied" decision=switch action=copy source=B switched=1
	else
		golden 1 "$base: no further retry, rescue" decision=switch action=rescue
	fi
done
cmdline=$CMDLINE_GOLDEN
restore golden-base

cmdline="$CMDLINE_GOLDEN wallview.test=1"
zero_boot_copy
before=$(fingerprint)
golden 0 "wallview.test=1: golden reports its decision" decision=no-boot-copy action=copy source=A
check "wallview.test=1: the planned writes are printed" grep -q "dry-run: write cache" "$work/out"
check "wallview.test=1: golden wrote nothing" [ "$(fingerprint)" = "$before" ]
restore golden-base
cmdline=$cmdline_before_golden
restore pre-golden

section "golden with one unreadable record copy"
golden_return() {
	golden_options=(--unreadable-copy)
	golden "$@"
	golden_options=()
}
slot_of() { if [ "$1" = A ]; then echo a; else echo b; fi; }
slot_cmdline() { if [ "$1" = A ]; then echo "$CMDLINE_A"; else echo "$CMDLINE_B"; fi; }
in_service() {
	local image
	image=$(slot_of "$2")
	expect_loader "$1: the frozen loader boots $2" "$image" "$(slot_cmdline "$2" | sed 's/ wallview\.slot=primary$//')"
	cmdline=$(slot_cmdline "$2")
	stays_in_service "$1: $2"
	cmdline=$CMDLINE_GOLDEN
}
returns_to() {
	local slot=$1 action=$2 label="copy $copy unreadable: $3" records
	shift 3
	records=$(records_hash)
	golden_return 0 "$label: $action $slot" decision=read-error "action=$action" "source=$slot" "$@"
	check "$label: tries 0, no record write" [ "$(records_hash) $(loader_tries)" = "$records 0" ]
	in_service "$label" "$slot"
	check "$label: no record write in service" [ "$(records_hash)" = "$records" ]
}
keeps_rescue() {
	local label="copy $copy unreadable: $1" before
	shift
	before=$(fingerprint)
	golden_return 1 "$label: rescue" "$@"
	check "$label: nothing written" [ "$(fingerprint)" = "$before" ]
}
survivor() {
	local base=$1 pairs=() pair
	shift
	restore "$base"
	for pair in "$@"; do pairs+=("$((1 - copy)):$pair"); done
	craft "newest=$copy" slot_a=1 slot_b=1 primary=0 flags=0 repair=0 "${pairs[@]}"
}
cmdline=$CMDLINE_A
restore golden-base
snapshot return-a
zero_boot_copy
snapshot return-none
restore golden-base
flip_byte "$P_CACHE" 3000
snapshot return-torn
restore golden-base
write_image "$work/legacy.img" "$P_CACHE"
snapshot return-legacy
restore golden-base
run 0 "golden return setup: the boot copy names B" set-primary B
run 0 "golden return setup: tries 3" --admin tries 3
snapshot return-b
cmdline=$CMDLINE_GOLDEN
state_tool=io-fault
for copy in 0 1; do
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	for status in 0 1 2 3 4; do
		survivor return-a primary=1 slot_a=3 slot_b=$status
		returns_to A retry "A good and primary, B status $status" boot_copy=A
		[ "$status" = 3 ] || {
			survivor return-a primary=1 slot_a=$status slot_b=3
			returns_to B copy "A primary with status $status, B good" boot_copy=A
			survivor return-a primary=1 slot_a=$status slot_b=2
			keeps_rescue "A primary with status $status, B on trial" decision=read-error action=rescue source=none
		}
	done
	survivor return-a primary=1 slot_a=3 slot_b=3 flags=2
	returns_to A retry "A good after a retry, the boot copy names A"
	survivor return-b primary=1 slot_a=3 slot_b=3 flags=2
	returns_to B retry "A good after a retry, the boot copy names B"
	survivor return-none primary=1 slot_a=3 slot_b=3 flags=2
	returns_to B copy "A good after a retry, no boot copy" boot_copy=none
	survivor return-none primary=1 slot_a=3 slot_b=4 flags=2
	returns_to A copy "A good after a retry, B bad, no boot copy" boot_copy=none
	survivor return-b primary=1 slot_a=3 slot_b=3
	returns_to A copy "A good without a retry, the boot copy names B" boot_copy=B
	survivor return-b primary=2 slot_a=3 slot_b=2
	returns_to A copy "failed trial of B" boot_copy=B
	survivor return-none primary=2 slot_a=3 slot_b=2 flags=4
	returns_to A copy "copy of B on trial cut" boot_copy=none
	survivor return-torn primary=1 slot_a=3 slot_b=3
	returns_to A copy "A good, damaged boot copy" boot_copy=A "boot_copy_problem=the header id does not match the content"
	survivor return-a primary=1 slot_a=3 slot_b=3 flags=4
	keeps_rescue "A good with a pending copy" decision=read-error action=rescue source=none \
		"message=one record copy cannot be read and no slot is started: slot A: a pending copy keeps it from confirming its start, slot B is good"
	survivor return-a primary=0 slot_a=3 slot_b=3
	keeps_rescue "no primary slot" decision=read-error action=rescue source=none
	survivor return-a primary=1 slot_a=3 slot_b=3 repair=3
	keeps_rescue "three repairs" decision=repair-limit action=rescue
	survivor return-legacy primary=1 slot_a=3 slot_b=3
	keeps_rescue "boot copy without a slot" decision=legacy action=rescue-only

	survivor return-b primary=2 slot_a=3 slot_b=2
	flip_byte "$P_STBACK" 5000
	keeps_rescue "the image of A does not verify" decision=read-error action=rescue source=none \
		"slot_a_rejected=the header id does not match the content"
	flip_byte "$P_STBACK" 5000
	write_image "$work/b.slot" "$P_STBACK"
	keeps_rescue "another image in A" decision=read-error action=rescue source=none \
		"slot_a_rejected=the boot image does not match its references"
	write_image "$work/a.slot" "$P_STBACK"
	survivor return-a primary=1 slot_a=3 slot_b=3
	flip_byte "$P_STBACK" 5000
	keeps_rescue "the image of the primary A does not verify, B is not tried" decision=read-error action=rescue source=none
	flip_byte "$P_STBACK" 5000

	survivor return-b primary=2 slot_a=3 slot_b=2
	before=$(fingerprint)
	golden 1 "copy $copy unreadable: without the option rescue only" decision=read-error action=rescue-only
	check "copy $copy unreadable: without the option nothing written" [ "$(fingerprint)" = "$before" ]
	run_says 0 "copy $copy unreadable: golden-decide reports the return" "action=copy" golden-decide --unreadable-copy
	check "copy $copy unreadable: golden-decide wrote nothing" [ "$(fingerprint)" = "$before" ]
	cmdline="$CMDLINE_GOLDEN wallview.test=1"
	golden_return 0 "copy $copy unreadable: wallview.test=1 reports the return" decision=read-error action=copy source=A
	check "copy $copy unreadable: wallview.test=1 wrote nothing" [ "$(fingerprint)" = "$before" ]
	cmdline=$CMDLINE_GOLDEN
	fault_env=()
	run 0 "tries 99 during the wait" --admin tries 99
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	keeps_rescue "tries 99" decision=rescue-hold action=rescue-only

	restore return-a
	record_copies golden.copies
	python3 -I "$work/record.py" format "$work/golden.copies" 2 "$work/golden.format2"
	sudo dd if="$work/golden.format2" of="$P_METADATA" bs=4096 conv=notrunc,fsync status=none
	keeps_rescue "the other has an unknown format" decision=unknown-format action=rescue-only
	restore return-a
	sudo dd if=/dev/zero of="$P_METADATA" bs=512 seek=$(((1 - copy) * 8)) count=1 conv=notrunc,fsync status=none
	keeps_rescue "the other is not valid" decision=read-error action=rescue-only "message=no valid state record can be read"

	for case in "return-b copy primary=2 slot_a=3 slot_b=2" "return-a retry primary=1 slot_a=3 slot_b=3" \
		"return-a copy-b primary=1 slot_a=3 slot_b=3 flags=2"; do
		read -r base action fields <<< "$case"
		slot=A
		if [ "$action" = copy-b ]; then
			base=return-none action=copy slot=B
		fi
		cut=1
		while :; do
			survivor "$base" $fields
			records=$(records_hash)
			fault_env=(FAIL_RECORD_READ=$((1 << copy)) WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=$cut)
			status=0
			state golden-repair --unreadable-copy > "$work/out" 2> "$work/err" || status=$?
			fault_env=(FAIL_RECORD_READ=$((1 << copy)))
			[ "$status" = 137 ] || break
			check "copy $copy unreadable: $action $slot cut after write $cut: no record write" [ "$(records_hash)" = "$records" ]
			if [ "$(loader_tries)" = 0 ]; then
				in_service "copy $copy unreadable: $action $slot cut after the last write $cut" "$slot"
			else
				returns_to "$slot" "$(grep -qxF "boot_copy=$slot" <(state golden-decide --unreadable-copy) && echo retry || echo copy)" \
					"$action $slot cut after write $cut, golden again"
			fi
			cut=$((cut + 1))
		done
		writes=1
		[ "$action" = retry ] || writes=4
		check "copy $copy unreadable: $action $slot: every one of the $((cut - 1)) writes was cut" [ "$status $((cut - 1 >= writes))" = "0 1" ]
	done
	survivor return-b primary=2 slot_a=3 slot_b=2
	records=$(records_hash)
	fault_env=(FAIL_RECORD_READ=$((1 << copy)) WALLVIEW_STATE_TEST_CORRUPT_READBACK=2)
	run 3 "copy $copy unreadable: the boot copy reads back wrong: exit 3" golden-repair --unreadable-copy
	fault_env=(FAIL_RECORD_READ=$((1 << copy)))
	check "copy $copy unreadable: the boot copy reads back wrong: tries and record kept" [ "$(records_hash) $(loader_tries)" = "$records 3" ]
	returns_to A copy "after a wrong read back, golden again"
done

restore golden-base
fault_env=(FAIL_RECORD_READ=3)
before=$(fingerprint)
golden_return 1 "both copies unreadable: rescue only" decision=read-error action=rescue-only "message=no valid state record can be read"
check "both copies unreadable: nothing written" [ "$(fingerprint)" = "$before" ]
fault_env=()
golden_return 0 "both copies read again: the normal table" decision=retry action=retry boot_copy=A
expect_values "both copies read again: the record is written" retry=1 repair_counter=1 tries=0
restore golden-base
unset state_tool
for command in status userspace-up "set-primary A"; do
	run 2 "usage: --unreadable-copy on $command" $command --unreadable-copy
done

cat > "$work/golden-round.sh" <<'ROUND'
. "$WALLVIEW/initramfs/ab.sh"
AB_RUN=$ROUND/run
AB_KMSG=$ROUND/kmsg
AB_TTY=$ROUND/tty
AB_SYSRQ=$ROUND/sysrq
AB_UPTIME=$ROUND/uptime
AB_STATE=$ROUND/state
sleep() {
	if [ "$1" = "$AB_GOLDEN_TIMEOUT" ]; then
		command sleep 60 > /dev/null 2>&1
		return 1
	fi
	echo "$(($(cut -d. -f1 "$AB_UPTIME") + $1)).00 0.00" > "$AB_UPTIME"
}
dmesg() { :; }
sync() { :; }
save_log() { :; }
ab_confirm_chain() { echo confirm >> "$ROUND/events"; }
reboot() {
	echo reboot >> "$ROUND/events"
	exit 0
}
ab_test=""
ab_golden
echo rescue >> "$ROUND/events"
ROUND
golden_round() {
	rm -rf "$work/round"
	mkdir -p "$work/round/run"
	: > "$work/round/run/wallview-ssh"
	: > "$work/round/run/wallview-log3"
	echo "30.00 0.00" > "$work/round/uptime"
	{
		echo '#!/bin/bash'
		echo "exec sudo env $(printf '%q ' "${fault_env[@]}") python3 -I $work/ns.py $boottime $(cmdline_file) $work/io-fault \"\$@\""
	} > "$work/round/state"
	chmod 0755 "$work/round/state"
	WALLVIEW=$WALLVIEW ROUND=$work/round "$BUSYBOX" sh "$work/golden-round.sh"
	tr '\n' ' ' < "$work/round/events"
}
for copy in 0 1; do
	for case in "return-b A primary=2 slot_a=3 slot_b=2" "return-a A primary=1 slot_a=3 slot_b=3" "return-a B primary=1 slot_a=4 slot_b=3"; do
		read -r base slot fields <<< "$case"
		survivor "$base" $fields
		cmdline=$CMDLINE_GOLDEN
		fault_env=(FAIL_RECORD_READ=$((1 << copy)))
		label="ab_golden, copy $copy unreadable, $base, $fields"
		check "$label: golden restarts by itself" [ "$(golden_round)" = "confirm reboot " ]
		check "$label: after 300 s" [ "$(cut -d. -f1 "$work/round/uptime")" = 330 ]
		state_tool=io-fault
		in_service "$label" "$slot"
		unset state_tool
	done
	survivor return-a primary=1 slot_a=2 slot_b=4
	check "ab_golden, copy $copy unreadable, only a trial slot: rescue" [ "$(golden_round)" = "rescue " ]
	fault_env=()
done
restore pre-golden
cmdline=$cmdline_before_golden

section "write-golden"
snapshot pre-write-golden
cmdline_before_write_golden=$cmdline
cmdline=$CMDLINE_A
write_image "$work/a.slot" "$P_STBACK"
write_image "$work/b.slot" "$P_SYSTEM"
write_image "$work/golden.img" "$P_BACKUP"
run 0 "write-golden setup: init" --admin init
run 0 "write-golden setup: slot-adopt A" --admin slot-adopt A
run 0 "write-golden setup: slot-adopt B" --admin slot-adopt B
run 0 "write-golden setup: A good" --admin slot-set A status=good version=2026.12.1
run 0 "write-golden setup: B good" --admin slot-set B status=good version=2026.12.2
run 0 "write-golden setup: golden-adopt" --admin golden-adopt
run 0 "write-golden setup: set-primary A from the good slot A" set-primary A
OLD_GOLDEN_SHA=$(sha_of golden.img)
A_LENGTH=$(length_of a.img)
A_SHA=$(sha_of a.img)
expect_values "write-golden base: A good and primary, today's golden, tries 0" primary=A slot_a_status=good copy_pending=0 tries=0 \
	golden_length="$(length_of golden.img)" golden_sha256="$OLD_GOLDEN_SHA"
snapshot write-golden-base
golden_reset() {
	restore write-golden-base
	write_image "$work/golden.img" "$P_BACKUP"
}
golden_outcome() {
	if ! loader_load "$P_BACKUP" golden; then
		echo none
	elif loader_matches a "$CMD_a" golden; then
		echo new
	elif loader_matches golden "$CMD_golden" golden; then
		echo old
	else
		echo corrupt
	fi
}
golden_references() {
	state status > "$work/status" 2>&1 || true
	case "$(value golden_length) $(value golden_sha256)" in
	"$(length_of golden.img) $OLD_GOLDEN_SHA") echo old ;;
	"$A_LENGTH $A_SHA") echo new ;;
	*) echo other ;;
	esac
}
check "the frozen loader starts today's golden from backup" [ "$(golden_outcome)" = old ]

run 2 "usage: write-golden without the SHA-256" write-golden "$work/a.img"
run 2 "usage: write-golden with a bad SHA-256" write-golden "$work/a.img" abc
before=$(fingerprint)
dry_status=0
state --dry-run write-golden "$work/a.img" "$A_SHA" > "$work/dry" 2>&1 || dry_status=$?
check "--dry-run write-golden exits 0 (exit $dry_status)" [ "$dry_status" = 0 ]
check "--dry-run write-golden plans sector 0 zeroed, the body, then sector 0 of backup" \
	[ "$(sed -n "s|^dry-run: write backup $P_BACKUP ||p" "$work/dry" | tr '\n' ';')" = "offset 0 length 512;offset 512 length $((A_LENGTH - 512));offset 0 length 512;" ]
check "--dry-run write-golden plans one record write after them" \
	[ "$(grep '^dry-run: write ' "$work/dry" | tail -1 | cut -d' ' -f3)" = metadata ] &&
	check "and no other write" [ "$(grep -c '^dry-run: write ' "$work/dry")" = 4 ]
check "--dry-run write-golden says it is a dry run" grep -qx "dry-run: would write golden into backup, golden references: length $A_LENGTH" "$work/dry"
check "--dry-run write-golden wrote nothing" [ "$(fingerprint)" = "$before" ]
cmdline="$CMDLINE_A wallview.test=1"
run_says 0 "wallview.test=1: write-golden is a dry run" "dry-run: write backup" write-golden "$work/a.img" "$A_SHA"
check "wallview.test=1: write-golden wrote nothing" [ "$(fingerprint)" = "$before" ]
cmdline=$CMDLINE_A

cp "$work/a.img" "$work/padded.img"
head -c 2048 /dev/zero >> "$work/padded.img"
refuse_golden() {
	local label=$1 text=$2 image=$3 sum=$4
	run_says 1 "write-golden refused: $label" "$text" write-golden "$image" "$sum"
}
refuse_golden "another file's SHA-256" "does not match the given SHA-256" "$work/a.img" "$(sha_of b.img)"
refuse_golden "the boot image of a slot that is not booted" "is not the boot image of the booted slot A" "$work/b.img" "$(sha_of b.img)"
refuse_golden "a command line with rauc.slot=" "already contains rauc.slot=" "$work/hasslot.img" "$(sha_of hasslot.img)"
refuse_golden "a header id that does not match" "header id does not match" "$work/badid.img" "$(sha_of badid.img)"
refuse_golden "a page size other than 2048" "page size is not 2048" "$work/badpage.img" "$(sha_of badpage.img)"
refuse_golden "a kernel size of 0" "kernel size is 0" "$work/nokernel.img" "$(sha_of nokernel.img)"
refuse_golden "a header above 64 MiB" "larger than 64 MiB" "$work/huge.img" "$(sha_of huge.img)"
refuse_golden "a file longer than its boot image" "is not exactly one boot image" "$work/padded.img" "$(sha_of padded.img)"
refuse_golden "a file above 64 MiB" "a boot image has at least 2048 and at most" "$work/a.slot" "$A_SHA"
refuse_golden "a missing file" "cannot open" "$work/missing.img" "$A_SHA"
refuse_golden "a directory" "is not a regular file" "$work" "$A_SHA"
cmdline=$CMDLINE_LEGACY
refuse_golden "no booted slot" "needs a booted slot" "$work/a.img" "$A_SHA"
cmdline=$CMDLINE_GOLDEN
refuse_golden "in golden" "does not run in golden" "$work/a.img" "$A_SHA"
cmdline="rauc.slot=A $CMDLINE_GOLDEN"
refuse_golden "wallview.slot=golden next to rauc.slot=" "does not run in golden" "$work/a.img" "$A_SHA"
cmdline=$CMDLINE_B
refuse_golden "a good booted slot that is not the primary" "is not the primary" "$work/b.img" "$(sha_of b.img)"
cmdline=$CMDLINE_A
flip_byte "$P_CACHE" 3000
refuse_golden "a boot copy whose id does not match" "the boot copy: the header id does not match" "$work/a.img" "$A_SHA"
flip_byte "$P_CACHE" 3000
flip_byte "$P_CACHE" 0
refuse_golden "a boot copy without magic" "does not name the booted slot" "$work/a.img" "$A_SHA"
flip_byte "$P_CACHE" 0
write_image "$work/b.img" "$P_CACHE"
printf 'rauc.slot=A %s' "$CMD_b" | sudo dd of="$P_CACHE" bs=1 seek=64 conv=notrunc,fsync status=none
refuse_golden "a boot copy that names A but holds another image" "is not the boot image that runs as the boot copy" "$work/a.img" "$A_SHA"
restore write-golden-base
attach range -r -o $((32 * MIB)) --sizelimit 4096 "$P_BACKUP"
refuse_golden "a loop on backup" "overlaps the writable range of partition backup" "$work/a.img" "$A_SHA"
run_says 1 "write-golden: the same refusal in a dry run" "overlaps the writable range of partition backup" --dry-run write-golden "$work/a.img" "$A_SHA"
detach "$range"
check "the refusals wrote nothing" [ "$(fingerprint)" = "$before" ]
run 0 "tries 1" --admin tries 1
refuse_golden "tries 1" "tries is 1" "$work/a.img" "$A_SHA"
restore write-golden-base
run 0 "A on trial" --admin slot-set A status=trial
refuse_golden "a booted slot on trial" "is not good" "$work/a.img" "$A_SHA"
restore write-golden-base
run 0 "no record: clear" --admin clear
refuse_golden "no valid record" "no valid state record" "$work/a.img" "$A_SHA"
restore write-golden-base
check "backup still holds today's golden" [ "$(golden_outcome) $(golden_references)" = "old old" ]

before=$(fingerprint)
fault_env=(WALLVIEW_STATE_TEST_DROP_WRITE=1)
run_says 3 "a silently dropped invalidation stops write-golden" "read back of backup at offset 0 length 512 differs" write-golden "$work/a.img" "$A_SHA"
fault_env=()
check "no body or record write follows a lost invalidation" [ "$(fingerprint)" = "$before" ]
check "the old golden and references still agree" [ "$(golden_outcome) $(golden_references)" = "old old" ]

run_says 0 "write-golden writes A's boot image into backup" "golden written" write-golden "$work/a.img" "$A_SHA"
expect_values "golden references are A's boot image, the rest unchanged" golden_length="$A_LENGTH" golden_sha256="$A_SHA" \
	primary=A slot_a_status=good slot_b_status=good copy_pending=0 tries=0
check "backup holds A's boot image" [ "$(sudo head -c "$A_LENGTH" "$P_BACKUP" | sha256sum | cut -d' ' -f1)" = "$A_SHA" ]
check "the frozen loader starts the new golden from backup" [ "$(golden_outcome)" = new ]
expect_loader "the frozen loader still starts A from the boot copy" a "rauc.slot=A $CMD_a"
run 0 "set-primary B verifies the new golden (dry run)" --dry-run set-primary B
before=$(fingerprint)
run_says 0 "write-golden again: nothing to write" "backup already holds this image" write-golden "$work/a.img" "$A_SHA"
check "the repeated write-golden wrote nothing" [ "$(fingerprint)" = "$before" ]

golden_problems=""
golden_writes=0
for cut in $(seq 1 40); do
	golden_reset
	status=0
	fault_env=(WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=$cut)
	state write-golden "$work/a.img" "$A_SHA" > /dev/null 2>&1 || status=$?
	fault_env=()
	if [ "$status" = 0 ]; then
		golden_writes=$((cut - 1))
		break
	fi
	[ "$status" = 137 ] || golden_problems="$golden_problems cut $cut: exit $status;"
	outcome=$(golden_outcome)
	references=$(golden_references)
	case "$outcome $references" in
	"none old" | "new old" | "new new") ;;
	*) golden_problems="$golden_problems cut $cut: golden $outcome, references $references;" ;;
	esac
	{ loader_load && loader_matches a "rauc.slot=A $CMD_a"; } || golden_problems="$golden_problems cut $cut: the boot copy does not start A;"
	[ "$(value tries)" = 0 ] || golden_problems="$golden_problems cut $cut: tries $(value tries);"
	if [ "$references" = old ]; then
		state --dry-run set-primary B > /dev/null 2> "$work/err" && golden_problems="$golden_problems cut $cut: set-primary accepted the old references;"
		grep -q golden "$work/err" || golden_problems="$golden_problems cut $cut: set-primary refused without naming golden;"
	fi
	state write-golden "$work/a.img" "$A_SHA" > /dev/null 2> "$work/err" || golden_problems="$golden_problems cut $cut: write-golden again failed: $(head -c 200 "$work/err");"
	[ "$(golden_outcome) $(golden_references)" = "new new" ] || golden_problems="$golden_problems cut $cut: write-golden again did not finish;"
	echo "     cut after write $cut: exit $status, golden $outcome, references $references"
done
expected_writes=$((2 + (A_LENGTH - 512 + MIB - 1) / MIB + 1))
if [ "$golden_writes" = "$expected_writes" ] && [ -z "$golden_problems" ]; then
	ok "write-golden: $golden_writes power-cut points, backup without magic or complete, references only after the read back, a second run finishes"
else
	not_ok "write-golden power cuts" "writes $golden_writes (want $expected_writes);$golden_problems"
fi

golden_problems=""
for number in $(seq 1 "$golden_writes"); do
	golden_reset
	status=0
	fault_env=(WALLVIEW_STATE_TEST_CORRUPT_READBACK=$number)
	state write-golden "$work/a.img" "$A_SHA" > /dev/null 2> "$work/err" || status=$?
	fault_env=()
	[ "$status" = 3 ] || golden_problems="$golden_problems write $number: exit $status;"
	grep -q "read back" "$work/err" || golden_problems="$golden_problems write $number: no read back error;"
	outcome=$(golden_outcome)
	references=$(golden_references)
	if [ "$number" -lt "$golden_writes" ]; then
		case "$outcome $references" in
		"none old" | "new old") ;;
		*) golden_problems="$golden_problems write $number: golden $outcome, references $references;" ;;
		esac
	fi
	[ "$outcome" = none ] || [ "$outcome" = new ] || golden_problems="$golden_problems write $number: golden $outcome;"
	state write-golden "$work/a.img" "$A_SHA" > /dev/null 2> "$work/err" || golden_problems="$golden_problems write $number: write-golden again failed: $(head -c 200 "$work/err");"
	[ "$(golden_outcome) $(golden_references)" = "new new" ] || golden_problems="$golden_problems write $number: write-golden again did not finish;"
	echo "     read back of write $number corrupted: exit $status, golden $outcome, references $references"
done
if [ -z "$golden_problems" ]; then
	ok "write-golden: $golden_writes injected read back mismatches, exit 3, no later write, a second run finishes"
else
	not_ok "write-golden read back mismatches" "$golden_problems"
fi
golden_reset
sudo flock -F "$P_METADATA" sleep 2 &
holder=$!
sleep 0.5
start=$(date +%s%N)
(status=0; state write-golden "$work/a.img" "$A_SHA" > /dev/null 2> "$work/writer1.err" || status=$?; echo "$status" > "$work/writer1") &
writer1=$!
(status=0; state set-primary B > /dev/null 2> "$work/writer2.err" || status=$?; echo "$status" > "$work/writer2") &
writer2=$!
wait "$writer1" "$writer2"
wait "$holder" || true
holder=""
elapsed_ms=$((($(date +%s%N) - start) / 1000000))
check "write-golden and set-primary B waited for the lock (${elapsed_ms} ms)" [ "$elapsed_ms" -ge 1400 ]
state status > "$work/status" 2>&1 || true
locked="$(cat "$work/writer1") $(cat "$work/writer2") $(value primary) $(golden_outcome) $(golden_references)"
case "$locked" in
"0 0 B new new" | "1 0 B old old") ok "write-golden and set-primary B ran one after the other ($locked)" ;;
*) not_ok "write-golden and set-primary B under the lock" "$locked: $(head -c 300 "$work/writer1.err") / $(head -c 300 "$work/writer2.err")" ;;
esac
write_image "$work/golden.img" "$P_BACKUP"
cmdline=$cmdline_before_write_golden
restore pre-write-golden

section "concurrency"
expect_values "sequence before the concurrent writers" slot_a_status=good
sequence_before=$(value record_sequence)
sudo flock -F "$P_METADATA" sleep 3 &
holder=$!
sleep 0.5
start=$(date +%s%N)
(state --admin slot-set A version=one > /dev/null 2>&1; echo $? > "$work/writer1") &
writer1=$!
(state --admin slot-set B version=two > /dev/null 2>&1; echo $? > "$work/writer2") &
writer2=$!
sleep 0.5
reader_start=$(date +%s%N)
state status > /dev/null 2>&1 && reader_status=0 || reader_status=$?
reader_ms=$((($(date +%s%N) - reader_start) / 1000000))
check "a reader does not wait for the lock (${reader_ms} ms)" [ "$reader_status" = 0 -a "$reader_ms" -lt 1500 ]
wait "$writer1" "$writer2"
wait "$holder" || true
holder=""
elapsed_ms=$((($(date +%s%N) - start) / 1000000))
check "both writers succeeded" [ "$(cat "$work/writer1") $(cat "$work/writer2")" = "0 0" ]
check "the writers waited for the lock (${elapsed_ms} ms)" [ "$elapsed_ms" -ge 2000 ]
expect_values "both writes are in the record, one after the other" slot_a_version=one slot_b_version=two \
	record_sequence=$((sequence_before + 2))
if [ "$LOCK_TIMEOUT_TEST" = 1 ]; then
	sudo flock -F "$P_METADATA" sleep 126 &
	holder=$!
	sleep 0.5
	start=$(date +%s%N)
	run_says 1 "a writer gives up after 120 s without the lock" "held the lock" --admin tries 5
	elapsed_ms=$((($(date +%s%N) - start) / 1000000))
	check "it waited 120 s (${elapsed_ms} ms)" [ "$elapsed_ms" -ge 120000 -a "$elapsed_ms" -le 124000 ]
	wait "$holder" || true
	holder=""
fi

section "summary"
echo "$passed passed, $failed failed"
if [ "$failed" -gt 0 ]; then
	printf 'failed: %s\n' "${failures[@]}"
	exit 1
fi
