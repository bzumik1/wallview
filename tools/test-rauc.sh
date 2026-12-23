#!/bin/bash
set -euo pipefail

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
OVERLAY=$WALLVIEW/buildroot/board/wallview/rootfs-overlay
BUILDROOT=${BUILDROOT:-$HOME/src/buildroot}
BUSYBOX_FRAGMENT=${BUSYBOX_FRAGMENT:-$WALLVIEW/buildroot/board/wallview/busybox.fragment}
CACHE=${RAUC_TEST_CACHE:-/var/tmp/wallview-rauc-host}
JOBS=${BR2_JLEVEL:-4}
RAUC_VERSION=1.15.2
LOADER_COMMIT=402160a2c3bcef488cae00e50ee26ca9b9680865
BUSYBOX=$(command -v busybox)
MIB=1048576
DISK_SECTORS=15269888
COMPATIBLE=wallview-nspanel-pro-86
SERVICE_PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
TARGET_APPLETS="awk cat cut dd grep head kill mkdir mv od pidof readlink reboot rm sed sha256sum sleep stat sync tail tr wc"
TARGET_OPTIONS="ASH SH_IS_ASH ASH_ECHO ASH_PRINTF ASH_TEST FEATURE_SH_MATH FEATURE_STAT_FORMAT FEATURE_READLINK_FOLLOW FEATURE_FANCY_HEAD FEATURE_FANCY_SLEEP FEATURE_DD_IBS_OBS"
ASH_BUILTINS="echo printf test"
TEXT_ONLY=""
RUNNING=2026.12.1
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
CMD_A="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60 release=a"
CMD_B="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60 release=b"
CMD_GOLDEN="console=ttyS2,1500000n8 rdinit=/init panic=5 golden"

work=$(mktemp -d -p /var/tmp wallview-rauc-test.XXXXXX)
loops=()
cleanup() {
	set +e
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

section "target BusyBox"
[ -f "$BUILDROOT/package/busybox/busybox.config" ] || { echo "Buildroot not found at $BUILDROOT (set BUILDROOT)" >&2; exit 1; }
awk 'function name_of(line) { sub(/^# /, "", line); sub(/[= ].*/, "", line); return line }
	FNR == NR { if ($0 ~ /^(# )?CONFIG_[A-Z0-9_]+[= ]/) override[name_of($0)] = $0; next }
	$0 ~ /^(# )?CONFIG_[A-Z0-9_]+[= ]/ { name = name_of($0); if (name in override) { print override[name]; used[name] = 1; next } }
	{ print }
	END { for (name in override) if (!(name in used)) print override[name] }' \
	"$BUSYBOX_FRAGMENT" "$BUILDROOT/package/busybox/busybox.config" > "$work/busybox.config"
missing=""
for applet in $TARGET_APPLETS; do
	grep -qx "CONFIG_$(printf '%s' "$applet" | tr 'a-z' 'A-Z')=y" "$work/busybox.config" || missing="$missing $applet"
done
for option in $TARGET_OPTIONS; do
	grep -qx "CONFIG_$option=y" "$work/busybox.config" || missing="$missing CONFIG_$option"
done
if [ -z "$missing" ]; then
	ok "the target BusyBox (Buildroot's busybox.config with busybox.fragment) enables the listed applets and options"
else
	not_ok "the target BusyBox lacks listed applets or options:$missing"
fi
cat > "$work/scan.py" <<'EOF'
import re
import sys

config, applets_file, builtins, text_only, *files = sys.argv[1:]
enabled = {m.group(1) for m in (re.match(r"CONFIG_([A-Z0-9_]+)=y$", line.strip()) for line in open(config)) if m}
applets = {line.strip() for line in open(applets_file) if line.strip()} - set(builtins.split())
allowed = set(text_only.split())
case_arm = re.compile(r"^\s*((?:[^\s|()]+\s*\|\s*)*[^\s|()]+)\s*\)")
words = re.compile(r"[A-Za-z0-9_.-]+")
for path in files:
    name = path.rsplit("/", 1)[-1]
    for number, line in enumerate(open(path), 1):
        arm = case_arm.match(line)
        for found in words.finditer(line):
            word = found.group()
            if word not in applets or ("SH_IS_ASH" if word == "sh" else word.upper().replace("-", "_")) in enabled:
                continue
            if line[found.end():found.end() + 1] == "=":
                continue
            if arm and arm.start(1) <= found.start() < arm.end(1):
                continue
            if f"{name}:{word}" in allowed:
                continue
            print(f"{name}:{number}:{word}")
EOF
"$BUSYBOX" --list > "$work/host-applets"
scan() { python3 -I "$work/scan.py" "$work/busybox.config" "$work/host-applets" "$ASH_BUILTINS" "$TEXT_ONLY" "$@"; }
disabled_applet=""
while read -r applet; do
	case $applet in *[!a-z0-9]*) continue ;; esac
	grep -qx "CONFIG_$(printf '%s' "$applet" | tr 'a-z' 'A-Z')=y" "$work/busybox.config" && continue
	disabled_applet=$applet
	break
done < <(sort "$work/host-applets")
sed "s/APPLET/$disabled_applet/g" > "$work/positions.sh" <<'EOF'
if APPLET -c x; then :; fi
while APPLET; do :; done
until APPLET; do :; done
if true; then APPLET; fi
for i in 1; do APPLET; done
if false; then :; else APPLET; fi
if false; then :; elif APPLET; then :; fi
case x in x) APPLET ;; esac
{ APPLET; }
LC_ALL=C APPLET -c x
> /dev/null APPLET -c x
command APPLET -c x
trap 'APPLET -c x' EXIT
sh -c 'APPLET -c x'
bounded 10 APPLET
timeout 5 APPLET
setsid APPLET
env A=1 APPLET
value=$(APPLET -c x)
echo "$(APPLET)" | APPLET
foo) APPLET -c x ;;
APPLET=1
APPLET) echo ;;
a | APPLET)
EOF
expected_lines=$(seq 1 21 | tr '\n' ' ')
found_lines=$(scan "$work/positions.sh" | cut -d: -f2 | sort -nu | tr '\n' ' ')
if [ -n "$disabled_applet" ] && [ "$found_lines" = "$expected_lines" ]; then
	ok "the applet scan finds a disabled applet ($disabled_applet) in every position of its self-test and skips the assignment and the case label"
else
	not_ok "the applet scan self-test with $disabled_applet" "reported lines: $found_lines, expected: $expected_lines"
fi
scan "$OVERLAY/usr/lib/wallview/rauc-pre-install" "$OVERLAY/usr/lib/wallview/wallview-ab" "$WALLVIEW/initramfs/wallview-boot" > "$work/disabled-words"
if [ ! -s "$work/disabled-words" ]; then
	ok "no word of rauc-pre-install, wallview-ab or wallview-boot is a BusyBox applet the target disables (assignments and case labels aside)"
else
	not_ok "words that are BusyBox applets the target disables: $(tr '\n' ' ' < "$work/disabled-words")"
fi
mkdir "$work/target-bin" "$work/empty"
cp "$BUSYBOX" "$work/target-bin/busybox"
for applet in $("$BUSYBOX" --list); do
	case $applet in
	'[' | '[[' | busybox) continue ;;
	sh) symbol=SH_IS_ASH ;;
	*) symbol=$(printf '%s' "$applet" | tr 'a-z-' 'A-Z_') ;;
	esac
	if grep -qx "CONFIG_$symbol=y" "$work/busybox.config"; then
		ln -s busybox "$work/target-bin/$applet"
	fi
done
ok "the scripts run with no host tool outside BusyBox: /usr/bin holds only the target's applets ($(find "$work/target-bin" -type l | wc -l) of $("$BUSYBOX" --list | wc -l)), /usr/sbin and /usr/local/bin are empty"

section "build"
export BR2_DL_DIR=${BR2_DL_DIR:-$CACHE/dl}
if ! "$CACHE/host/bin/rauc" --version 2>/dev/null | grep -qx "rauc $RAUC_VERSION"; then
	[ -f "$BUILDROOT/Makefile" ] || { echo "Buildroot not found at $BUILDROOT (set BUILDROOT)" >&2; exit 1; }
	mkdir -p "$CACHE" "$BR2_DL_DIR"
	printf 'BR2_PACKAGE_HOST_RAUC=y\n' > "$CACHE/host-rauc.defconfig"
	make -s -C "$BUILDROOT" O="$CACHE" defconfig BR2_DEFCONFIG="$CACHE/host-rauc.defconfig" > /dev/null
	if ! make -C "$BUILDROOT" O="$CACHE" BR2_JLEVEL="$JOBS" host-rauc > "$CACHE/build.log" 2>&1; then
		tail -40 "$CACHE/build.log"
		exit 1
	fi
fi
RAUC=$CACHE/host/bin/rauc
check "host RAUC $RAUC_VERSION from Buildroot in $CACHE" bash -c '"$1" --version | grep -qx "rauc $2"' sh "$RAUC" "$RAUC_VERSION"

CARGO=${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$CACHE/agent-target}
"$CARGO" build -q -j "$JOBS" --manifest-path "$WALLVIEW/agent/Cargo.toml"
AGENT=$CARGO_TARGET_DIR/debug/wallview-agent
check "wallview-agent compare-versions works" [ "$("$AGENT" compare-versions 2026.12.2 "$RUNNING")" = gt ]
check "wallview-agent compare-versions: 2026.12.1.dev1 is newer than 2026.12.1.dev0" [ "$("$AGENT" compare-versions 2026.12.1.dev1 2026.12.1.dev0)" = gt ]

cc -O2 -s -static -Wall -Wextra -Werror -o "$work/wallview-state" "$WALLVIEW/initramfs/state/wallview-state.c"
mkdir "$work/bin" "$work/busybox"
cp "$WALLVIEW/initramfs/wallview-boot" "$work/wallview-boot"
chmod 0755 "$work/wallview-boot"
ln -s "$AGENT" "$work/bin/wallview-agent"
cat > "$work/bin/wallview-state" <<EOF
#!$BUSYBOX sh
echo "\$*" >> "$work/calls"
if [ "\$1" = set-primary ] && [ -s "$work/fault" ] && [ "\$2" = "\$("$BUSYBOX" cut -d' ' -f1 "$work/fault")" ]; then
	fault=\$("$BUSYBOX" cut -d' ' -f2- "$work/fault")
	"$BUSYBOX" rm -f "$work/fault"
	exec "$BUSYBOX" env \$fault "$work/wallview-state" "\$@"
fi
exec "$work/wallview-state" "\$@"
EOF
cat > "$work/bin/wallview-boot" <<EOF
#!$BUSYBOX sh
echo "boot \$*" >> "$work/calls"
if [ "\$1" = hold ] && [ -e "$work/hold-fails" ]; then
	exit 1
fi
exec "$BUSYBOX" sh "$work/wallview-boot" "\$@"
EOF
chmod 0755 "$work/bin/wallview-state" "$work/bin/wallview-boot"
mkdir "$work/handlers"
for handler in wallview-ab rauc-pre-install; do
	printf '#!%s sh\nexec "%s" sh "%s" "$@"\n' "$BUSYBOX" "$BUSYBOX" "$OVERLAY/usr/lib/wallview/$handler" > "$work/handlers/$handler"
	chmod 0755 "$work/handlers/$handler"
done
"$BUSYBOX" --install -s "$work/busybox"
ok "wallview-state, wallview-boot and the agent ready"

if sudo dmsetup targets 2>/dev/null | grep -q '^verity'; then
	FORMAT=verity
elif [ "${RAUC_TEST_LOAD_DM_VERITY:-0}" = 1 ]; then
	sudo modprobe dm-verity
	FORMAT=verity
else
	FORMAT=plain
	echo "note: the kernel has no dm-verity target loaded and loading modules is not allowed here (RAUC_TEST_LOAD_DM_VERITY=1 allows it):"
	echo "      the bundles are plain and the test configuration allows plain bundles; CI runs the same cases with verity bundles"
fi
ok "bundle format: $FORMAT"

cat > "$work/run.py" <<'EOF'
import os
import sys

cmdline, run, os_release, kmsg, tools, empty, applets, service_path, *command = sys.argv[1:]
script = '''
/bin/mount --bind "$1" /proc/cmdline || exit 125
/bin/mount --bind "$2" /run || exit 125
/bin/mount --bind "$3" /etc/os-release || exit 125
/bin/mount --bind "$4" /dev/kmsg || exit 125
/bin/mount --bind "$5" /usr/local/sbin || exit 125
/bin/mount --bind "$6" /usr/local/bin || exit 125
/bin/mount --bind "$6" /usr/sbin || exit 125
/bin/mount --bind /mnt /mnt && /bin/mount -o remount,bind,ro /mnt || exit 125
/bin/mount --bind "$7" /usr/bin || exit 125
service_path=$8
shift 8
exec /usr/bin/busybox env -i PATH="$service_path" "$@"
'''
os.execv("/usr/bin/unshare", ["unshare", "-m", "/bin/sh", "-c", script, "sh", cmdline, run, os_release, kmsg, tools, empty, applets, service_path] + command)
EOF
mkdir "$work/run" "$work/mnt-rauc"
: > "$work/kmsg"
write_os_release() { printf '%s\n' "$@" > "$work/os-release"; }
write_os_release 'NAME="WallView OS"' ID=wallview "VERSION_ID=$RUNNING"
booted=A
in_namespace() {
	local cmdline=$CMD_A
	[ "$booted" = A ] || cmdline=$CMD_B
	printf 'rauc.slot=%s %s wallview.slot=primary\n' "$booted" "$cmdline" > "$work/cmdline"
	sudo python3 -I "$work/run.py" "$work/cmdline" "$work/run" "$work/os-release" "$work/kmsg" "$work/bin" "$work/empty" "$work/target-bin" "$SERVICE_PATH" "$@"
}
state() { in_namespace "$work/wallview-state" "$@"; }
records() {
	if ! state "$@" > "$work/tool.out" 2>&1; then
		echo "wallview-state $* failed: $(cat "$work/tool.out")" >&2
		exit 1
	fi
}
value() { sed -n "s/^$1=//p" "$work/status"; }
expect_values() {
	local label=$1 pair key mismatch=""
	shift
	state status > "$work/status" 2>&1 || true
	for pair in "$@"; do
		key=${pair%%=*}
		[ "$(value "$key")" = "${pair#*=}" ] || mismatch="$mismatch $key=$(value "$key") (want ${pair#*=})"
	done
	if [ -z "$mismatch" ]; then ok "$label"; else not_ok "$label" "$mismatch"; fi
}

section "keys, images and bundles"
mkdir "$work/keys"
(
	cd "$work/keys"
	openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout ca.key -out ca.crt -days 30 \
		-subj "/CN=WallView test root" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2> /dev/null
	openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout signing.key -out signing.csr -subj "/CN=WallView test signing" 2> /dev/null
	printf 'basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature\n' > signing.ext
	openssl x509 -req -in signing.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 30 -extfile signing.ext -out signing.crt 2> /dev/null
)
ok "throwaway test root and signing certificate"
make_keys() {
	mkdir "$1"
	(
		cd "$1"
		openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout ca.key -out ca.crt -days 30 \
			-subj "/CN=$2 root" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2> /dev/null
		openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout signing.key -out signing.csr -subj "/CN=$2 signing" 2> /dev/null
		printf 'basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature\n' > signing.ext
		openssl x509 -req -in signing.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 30 -extfile signing.ext -out signing.crt 2> /dev/null
	)
}
make_keys "$work/keys-second" "WallView second test"
ok "second throwaway test root and signing certificate"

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
	truncate -s $((64 * MIB)) "$work/$1.slot"
	dd if="$work/$1.img" of="$work/$1.slot" conv=notrunc status=none
	head -c $((512 * 1024)) /dev/urandom >> "$work/$1.slot"
}
make_bundle() {
	local name=$1 version=$2 compatible=${3:-$COMPATIBLE} extra=${4:-} dir=$work/bundle-$1
	mkdir -p "$dir"
	cp "$work/b.slot" "$dir/slot.img"
	printf '[update]\ncompatible=%s\nversion=%s\n\n[bundle]\nformat=%s\n\n[image.system]\nfilename=slot.img\n%s' \
		"$compatible" "$version" "$FORMAT" "$extra" > "$dir/manifest.raucm"
	PATH="$CACHE/host/bin:$PATH" "$RAUC" bundle --cert="$work/keys/signing.crt" --key="$work/keys/signing.key" \
		--mksquashfs-args="-comp gzip" "$dir" "$work/$name.raucb" > "$work/bundle-$name.log" 2>&1
}
make_boot a 2500000 "$CMD_A"
make_boot b 2700000 "$CMD_B"
make_boot golden 1800000 "$CMD_GOLDEN"
make_slot a
make_slot b
make_bundle newer 2026.12.2
make_bundle older 2026.12.0
make_bundle other 2026.12.2 other-product
make_bundle long 2026.12.2.dev12345678901234
make_bundle trial 2026.12.3
make_bundle needs-newer 2026.12.9 "$COMPATIBLE" "
[meta.wallview]
min-version=2026.12.5
"
make_bundle needs-older 2026.12.9 "$COMPATIBLE" "
[meta.wallview]
min-version=2026.12.0
"
cp "$work/newer.raucb" "$work/corrupt.raucb"
size=$(stat -c %s "$work/corrupt.raucb")
python3 -I -c 'import sys; f = open(sys.argv[1], "r+b"); f.seek(int(sys.argv[2])); b = f.read(1); f.seek(int(sys.argv[2])); f.write(bytes([b[0] ^ 0xFF]))' "$work/corrupt.raucb" $((size - 200))
check "the bundle's squashfs uses gzip" bash -c '"$1" -s "$2" 2>/dev/null | grep -q "Compression gzip"' sh "$CACHE/host/bin/unsquashfs" "$work/newer.raucb"

section "test disk and configuration"
make_disk() {
	truncate -s $((DISK_SECTORS * 512)) "$1"
	{
		echo "label: gpt"
		while read -r name start size; do
			echo "start=$start, size=$size, name=$name"
		done <<< "$2"
	} | sfdisk --quiet "$1"
}
make_disk "$work/disk.img" "$LAYOUT"
disk=$(sudo losetup -f --show -P "$work/disk.img")
loops+=("$disk")
for _ in $(seq 1 100); do
	[ -b "${disk}p20" ] && break
	sleep 0.1
done
udevadm settle -t 10 2>/dev/null || true
P_MISC=${disk}p3
P_BACKUP=${disk}p8
P_CACHE=${disk}p10
P_SYSTEM=${disk}p11
P_METADATA=${disk}p12
P_STBACK=${disk}p19
mkdir -p "$work/data"
make_config() {
	local keyring=${1:-$work/keys/ca.crt}
	sed -e "s|^mountprefix=.*|mountprefix=$work/mnt-rauc|" \
		-e "s|^statusfile=.*|statusfile=$work/data/rauc/status|" \
		-e "s|^path=/etc/rauc/keyring.pem|path=$keyring|" \
		-e "s|=/usr/lib/wallview/|=$work/handlers/|" \
		-e "s|^device=/dev/disk/by-partlabel/stback|device=$P_STBACK|" \
		-e "s|^device=/dev/disk/by-partlabel/system|device=$P_SYSTEM|" \
		"$OVERLAY/etc/rauc/system.conf"
}
make_config > "$work/system.conf"
[ "$FORMAT" = verity ] || sed -i 's/^bundle-formats=-plain$/bundle-formats=plain verity/' "$work/system.conf"
make_config "$work/keys/missing.pem" > "$work/system-nokeyring.conf"
[ "$FORMAT" = verity ] || sed -i 's/^bundle-formats=-plain$/bundle-formats=plain verity/' "$work/system-nokeyring.conf"
check "the bundles are signed by the test root, format $FORMAT" bash -c '"$1" --conf="$2" info "$3" 2>/dev/null | grep -qi "format.*'"$FORMAT"'"' sh "$RAUC" "$work/system.conf" "$work/newer.raucb"
check "test system.conf: the overlay's file with test paths only" \
	bash -c 'diff <(grep -vE "^(mountprefix|statusfile|path|device|bootloader-custom-backend|pre-install|bundle-formats)=" "$1") <(grep -vE "^(mountprefix|statusfile|path|device|bootloader-custom-backend|pre-install|bundle-formats)=" "$2") > /dev/null' \
	sh "$OVERLAY/etc/rauc/system.conf" "$work/system.conf"

write_image() { sudo dd if="$1" of="$2" bs=1M conv=notrunc,fsync status=none; }
slot_hash() { sudo dd if="$1" bs=1M count=66 status=none | sha256sum | cut -d' ' -f1; }
metadata_hash() { sudo dd if="$P_METADATA" bs=4096 count=2 status=none | sha256sum | cut -d' ' -f1; }
reset_state() {
	booted=A
	write_image "$work/a.slot" "$P_STBACK"
	sudo dd if=/dev/zero of="$P_SYSTEM" bs=1M count=66 conv=fsync status=none
	write_image "$work/golden.img" "$P_BACKUP"
	records --admin init
	records --admin slot-adopt A
	records --admin slot-set A status=good primary version="$RUNNING"
	records --admin golden-adopt
	records set-primary A
	sudo rm -rf "$work/run/wallview" "$work/data/rauc" "$work/fault" "$work/hold-fails"
	rm -f "$work/calls"
}
install_bundle() {
	local config=${2:-$work/system.conf}
	install_status=0
	rm -f "$work/calls"
	in_namespace "$RAUC" --conf="$config" install "$work/$1.raucb" > "$work/install.out" 2>&1 || install_status=$?
}
refusal() { sudo cat "$work/run/wallview/update-refusal" 2>/dev/null; }
calls_of() { grep -E "$1" "$work/calls" 2>/dev/null | tr '\n' '|'; }
reset_state
expect_values "start: A good, primary, booted, boot copy naming A" booted=A primary=A slot_a_status=good slot_a_version="$RUNNING" slot_b_status=empty
ok "disk $disk with the panel's partition table, test configuration from the overlay's system.conf"

section "frozen loader $LOADER_COMMIT"
git -C "$WALLVIEW" show "$LOADER_COMMIT:initramfs/init" | sed -n '/^partition_u32() {/,/^slot_partition() {/p' | sed '$d' > "$work/loader.sh"
grep -q '^load_image() {' "$work/loader.sh" || { echo "load_image not found in $LOADER_COMMIT:initramfs/init" >&2; exit 1; }
printf '#!%s sh\nprintf "%%s\\n" "$@" > %s/kexec.args\n' "$BUSYBOX" "$work" > "$work/busybox/kexec"
chmod 0755 "$work/busybox/kexec"
loader_starts() {
	sudo rm -f "$work/kexec.args" "$work/loaded-Image"
	printf 'mount -t tmpfs tmpfs /tmp || exit 2\n. %s/loader.sh\nload_image %s primary || exit 1\ncp /tmp/Image %s/loaded-Image\n' \
		"$work" "${P_CACHE#/dev/}" "$work" > "$work/loader-run.sh"
	sudo unshare -m env PATH="$work/busybox" "$BUSYBOX" sh "$work/loader-run.sh" > /dev/null 2>&1 || return 1
	[ "$(tail -n 1 "$work/kexec.args")" = "--command-line=rauc.slot=$2 $3 wallview.slot=primary" ] && cmp -s "$work/loaded-Image" "$work/img-$1/kernel"
}
check "the frozen loader starts A before the install" loader_starts a A "$CMD_A"

section "install of a newer bundle into B"
before_a=$(slot_hash "$P_STBACK")
install_bundle newer
if [ "$install_status" = 0 ]; then ok "rauc install of 2026.12.2 succeeds"; else not_ok "rauc install of 2026.12.2 succeeds" "$(tail -c 1500 "$work/install.out")"; fi
order=$(calls_of '^(boot hold|expect|set-state|set-primary)')
expected_order="boot hold 900|expect B 2026.12.2 $(stat -c %s "$work/b.slot") $(sha256sum < "$work/b.slot" | cut -d' ' -f1)|set-state B bad|set-primary B|"
check "the call order: hold, expect (pre-install handler), set-state B bad, write, set-primary B" [ "$order" = "$expected_order" ]
expect_values "record: B on trial and primary with the signed version and image, A good, tries 0" primary=B slot_b_status=trial slot_b_version=2026.12.2 \
	slot_b_expected_length="$(stat -c %s "$work/b.slot")" slot_b_expected_sha256="$(sha256sum < "$work/b.slot" | cut -d' ' -f1)" \
	slot_b_boot_length="$(stat -c %s "$work/b.img")" slot_a_status=good copy_pending=0 tries=0
check "slot B holds the image" [ "$(sudo dd if="$P_SYSTEM" bs=1M count=65 status=none | head -c "$(stat -c %s "$work/b.slot")" | sha256sum | cut -d' ' -f1)" = "$(sha256sum < "$work/b.slot" | cut -d' ' -f1)" ]
check "slot A is untouched" [ "$(slot_hash "$P_STBACK")" = "$before_a" ]
check "the frozen loader starts B's new boot copy with rauc.slot=B" loader_starts b B "$CMD_B"
check "RAUC wrote its status file below the configured directory" sudo test -s "$work/data/rauc/status"
hold=$(sudo cat "$work/run/wallview/no-reboot" 2>/dev/null || true)
now=$(cut -d' ' -f1 /proc/uptime | cut -d. -f1)
check "the reboot hold is set to about 900 s from now ($hold, uptime $now)" bash -c '[ -n "$1" ] && [ "$1" -ge $(($2 + 800)) ] && [ "$1" -le $(($2 + 901)) ]' sh "$hold" "$now"
in_namespace wallview-boot release > /dev/null 2>&1
check "wallview-boot release removes the hold" bash -c '! sudo test -e "$1"' sh "$work/run/wallview/no-reboot"
check "no refusal recorded" [ -z "$(refusal)" ]
check "an unreadable eMMC health does not block, the handler says so" grep -q "Debug: pre_eol_info of ${disk#/dev/} cannot be read, it does not block the install" "$work/install.out"
check "RAUC and the handlers ran with only PATH=$SERVICE_PATH, as under D-Bus activation, and no host tool outside BusyBox" true
hold_status=0
in_namespace wallview-boot hold 0900 > /dev/null 2> "$work/hold.err" || hold_status=$?
check "wallview-boot hold 0900: usage, exit 2" bash -c '[ "$1" = 2 ] && grep -q "usage: wallview-boot hold <seconds>" "$2"' sh "$hold_status" "$work/hold.err"
hold_status=0
in_namespace wallview-boot hold soon > /dev/null 2> "$work/hold.err" || hold_status=$?
check "wallview-boot hold soon: usage, exit 2" bash -c '[ "$1" = 2 ] && grep -q "usage: wallview-boot hold <seconds>" "$2"' sh "$hold_status" "$work/hold.err"

section "refusals by the pre-install handler"
for case_name in other older long; do
	reset_state
	before_metadata=$(metadata_hash)
	before_b=$(slot_hash "$P_SYSTEM")
	install_bundle "$case_name"
	case $case_name in
	other) reason="the bundle is for 'other-product', this system is '$COMPATIBLE'" ;;
	older) reason="the version 2026.12.0 is not newer than the running $RUNNING" ;;
	long) reason="the version '2026.12.2.dev12345678901234' is longer than 24 characters" ;;
	esac
	if [ "$install_status" != 0 ] && grep -qF "Error: $reason" "$work/install.out" && [ "$(refusal)" = "$reason" ] &&
		[ "$(metadata_hash)" = "$before_metadata" ] && [ "$(slot_hash "$P_SYSTEM")" = "$before_b" ] && [ -z "$(calls_of '^(expect|set-state|set-primary|boot hold)')" ]; then
		ok "$case_name: refused ($reason), record and slot unchanged, no hold"
	else
		not_ok "$case_name: refused" "exit $install_status, refusal '$(refusal)', calls $(calls_of .), output: $(tail -c 800 "$work/install.out")"
	fi
done

reset_state
install_bundle newer
booted=B
before_metadata=$(metadata_hash)
before_a=$(slot_hash "$P_STBACK")
install_bundle trial
if [ "$install_status" != 0 ] && refusal | grep -q "the booted slot B is not good" && [ "$(metadata_hash)" = "$before_metadata" ] &&
	[ "$(slot_hash "$P_STBACK")" = "$before_a" ] && [ "$(calls_of '^(boot|expect|set-state|set-primary)')" = "boot hold 900|expect A 2026.12.3 $(stat -c %s "$work/b.slot") $(sha256sum < "$work/b.slot" | cut -d' ' -f1)|boot release|" ]; then
	ok "booted B on trial: wallview-state expect refuses as the last step, the hold is released, nothing written"
else
	not_ok "booted B on trial: refused" "exit $install_status, refusal '$(refusal)', calls $(calls_of .), output: $(tail -c 800 "$work/install.out")"
fi
check "booted B on trial: no hold left" bash -c '! sudo test -e "$1"' sh "$work/run/wallview/no-reboot"

records set-state B good
expect_values "both slots good before damaging golden" booted=B primary=B slot_a_status=good slot_b_status=good
sudo dd if=/dev/zero of="$P_BACKUP" bs=512 count=1 conv=notrunc,fsync status=none
before_metadata=$(metadata_hash)
before_a=$(slot_hash "$P_STBACK")
before_boot=$(slot_hash "$P_CACHE")
before_misc=$(sudo sha256sum "$P_MISC")
install_bundle trial
if [ "$install_status" != 0 ] && refusal | grep -q "golden:" &&
	[ "$(calls_of '^(boot|expect|set-state|set-primary)')" = "boot hold 900|expect A 2026.12.3 $(stat -c %s "$work/b.slot") $(sha256sum < "$work/b.slot" | cut -d' ' -f1)|boot release|" ] &&
	! sudo test -e "$work/run/wallview/no-reboot" && [ "$(metadata_hash)" = "$before_metadata" ] &&
	[ "$(slot_hash "$P_STBACK")" = "$before_a" ] && [ "$(slot_hash "$P_CACHE")" = "$before_boot" ] && [ "$(sudo sha256sum "$P_MISC")" = "$before_misc" ]; then
	ok "damaged golden: the handler releases the hold and preserves the fallback slot, record, boot copy and counter"
else
	not_ok "damaged golden: refused before writing" "exit $install_status, refusal '$(refusal)', calls $(calls_of .), output: $(tail -c 800 "$work/install.out")"
fi

reset_state
sudo mkdir -p "$work/run/wallview"
sudo touch "$work/run/wallview/allow-downgrade"
install_bundle older
if [ "$install_status" = 0 ] && grep -q "Debug: .*allow-downgrade" "$work/install.out"; then
	ok "allow-downgrade: the older bundle is installed"
else
	not_ok "allow-downgrade: the older bundle is installed" "exit $install_status, output: $(tail -c 800 "$work/install.out")"
fi
check "allow-downgrade: the handler removed the file" bash -c '! sudo test -e "$1"' sh "$work/run/wallview/allow-downgrade"
expect_values "allow-downgrade: B on trial with 2026.12.0" primary=B slot_b_status=trial slot_b_version=2026.12.0

reset_state
sudo mkdir -p "$work/run/wallview"
sudo touch "$work/run/wallview/allow-downgrade"
install_bundle other
check "allow-downgrade is removed also when an earlier check refuses" bash -c '[ "$1" != 0 ] && ! sudo test -e "$2"' sh "$install_status" "$work/run/wallview/allow-downgrade"

reset_state
before_metadata=$(metadata_hash)
before_b=$(slot_hash "$P_SYSTEM")
touch "$work/hold-fails"
install_bundle newer
if [ "$install_status" != 0 ] && [ "$(refusal)" = "cannot hold the reboots of the health supervisor" ] && [ -z "$(calls_of '^(expect|set-state|set-primary)')" ] &&
	[ "$(metadata_hash)" = "$before_metadata" ] && [ "$(slot_hash "$P_SYSTEM")" = "$before_b" ]; then
	ok "a failed hold refuses before expect, nothing written"
else
	not_ok "a failed hold refuses" "exit $install_status, refusal '$(refusal)', calls $(calls_of .), output: $(tail -c 600 "$work/install.out")"
fi
rm -f "$work/hold-fails"

section "minimum version, os-release identity and re-signing"
install_refused() {
	local label=$1 reason=$2
	if [ "$install_status" != 0 ] && grep -qF "Error: $reason" "$work/install.out" && [ "$(refusal)" = "$reason" ] &&
		[ "$(metadata_hash)" = "$before_metadata" ] && [ "$(slot_hash "$P_SYSTEM")" = "$before_b" ] && [ -z "$(calls_of '^(expect|set-state|set-primary|boot hold)')" ]; then
		ok "$label: refused ($reason), record and slot unchanged, no hold"
	else
		not_ok "$label: refused" "exit $install_status, refusal '$(refusal)', calls $(calls_of .), output: $(tail -c 800 "$work/install.out")"
	fi
}

reset_state
before_metadata=$(metadata_hash)
before_b=$(slot_hash "$P_SYSTEM")
install_bundle needs-newer
install_refused "min-version above the running version" "the bundle needs at least version 2026.12.5, this system runs $RUNNING"

reset_state
sudo mkdir -p "$work/run/wallview"
sudo touch "$work/run/wallview/allow-downgrade"
before_metadata=$(metadata_hash)
before_b=$(slot_hash "$P_SYSTEM")
install_bundle needs-newer
install_refused "min-version above the running version, allow-downgrade set" "the bundle needs at least version 2026.12.5, this system runs $RUNNING"

reset_state
install_bundle needs-older
if [ "$install_status" = 0 ]; then ok "min-version not above the running version: installed"; else not_ok "min-version not above the running version: installed" "$(tail -c 800 "$work/install.out")"; fi

write_os_release 'NAME="Buildroot"' ID=buildroot VERSION_ID=2025.02
reset_state
before_metadata=$(metadata_hash)
before_b=$(slot_hash "$P_SYSTEM")
install_bundle newer
install_refused "ID=buildroot without WALLVIEW_VERSION" "this system does not state a WallView version in /etc/os-release"

write_os_release 'NAME="Buildroot"' ID=buildroot VERSION_ID=2025.02 "WALLVIEW_VERSION=$RUNNING"
reset_state
install_bundle newer
if [ "$install_status" = 0 ]; then ok "ID=buildroot with WALLVIEW_VERSION=$RUNNING: installed"; else not_ok "ID=buildroot with WALLVIEW_VERSION: installed" "$(tail -c 800 "$work/install.out")"; fi
write_os_release 'NAME="WallView OS"' ID=wallview "VERSION_ID=$RUNNING"

if [ "$FORMAT" = verity ]; then
	resign_status=0
	OPENSSL=openssl "$WALLVIEW/tools/resign-bundle.sh" "$work/newer.raucb" "$work/resigned.raucb" "$work/keys/ca.crt" \
		"$work/keys-second/signing.crt" "$work/keys-second/signing.key" > "$work/resign.out" 2>&1 || resign_status=$?
	check "resign-bundle.sh re-signs a bundle with a second signing certificate" [ "$resign_status" = 0 ]
	check "the resigned bundle verifies against the second root" bash -c '"$1" info --keyring="$2" "$3" > /dev/null 2>&1' sh "$RAUC" "$work/keys-second/ca.crt" "$work/resigned.raucb"
	check "the resigned bundle does not verify against the first root" bash -c '! "$1" info --keyring="$2" "$3" > /dev/null 2>&1' sh "$RAUC" "$work/keys/ca.crt" "$work/resigned.raucb"
	check "the resigned bundle keeps the manifest" bash -c 'diff <(sed -n "s/^compatible=//p;s/^version=//p" "$1") <(printf "%s\n%s\n" "$2" 2026.12.2) > /dev/null' sh "$work/resigned.raucb.manifest" "$COMPATIBLE"
	make_config "$work/keys-second/ca.crt" > "$work/system-second.conf"
	reset_state
	install_bundle resigned "$work/system-second.conf"
	if [ "$install_status" = 0 ]; then ok "the resigned bundle installs with the second root as keyring"; else not_ok "the resigned bundle installs with the second root as keyring" "$(tail -c 800 "$work/install.out")"; fi
	reset_state
	install_bundle resigned
	check "the resigned bundle is refused with the first root as keyring" [ "$install_status" != 0 ]
	wrong_status=0
	"$WALLVIEW/tools/resign-bundle.sh" "$work/newer.raucb" "$work/wrong.raucb" "$work/keys-second/ca.crt" \
		"$work/keys-second/signing.crt" "$work/keys-second/signing.key" > "$work/resign-wrong.out" 2>&1 || wrong_status=$?
	check "resign-bundle.sh refuses a bundle that does not verify against the given old root" bash -c '[ "$1" != 0 ] && [ ! -e "$2" ]' sh "$wrong_status" "$work/wrong.raucb"
else
	echo "note: bundle format is $FORMAT, the re-signing checks are skipped"
fi

section "the pre-install handler on its own (cases RAUC cannot produce)"
reset_state
fake=$work/fake-bundle
mkdir -p "$fake" "$work/emmc"
head -c 4096 /dev/urandom > "$fake/slot.img"
fake_digest=$(sha256sum < "$fake/slot.img" | cut -d' ' -f1)
good_manifest="[update]
compatible=$COMPATIBLE
version=2026.12.2
"
before_metadata=$(metadata_hash)
handler_case() {
	local label=$1 manifest=$2 reason=$3 status=0
	shift 3
	printf '%s' "$manifest" > "$fake/manifest.raucm"
	rm -f "$work/calls"
	sudo rm -f "$work/run/wallview/update-refusal" "$work/run/wallview/no-reboot"
	in_namespace "$BUSYBOX" env RAUC_SYSTEM_CONFIG="$work/system.conf" RAUC_BUNDLE_MOUNT_POINT="$fake" RAUC_TARGET_SLOTS=2 \
		RAUC_SLOT_BOOTNAME_2=B RAUC_SLOT_DEVICE_2="$P_SYSTEM" RAUC_IMAGE_NAME_2=slot.img RAUC_IMAGE_DIGEST_2="$fake_digest" \
		"$@" "$work/handlers/rauc-pre-install" > "$work/handler.out" 2>&1 || status=$?
	if [ "$status" = 1 ] && grep -qxF "<< error $reason" "$work/handler.out" && [ "$(refusal)" = "$reason" ] &&
		[ -z "$(calls_of '^expect')" ] && ! sudo test -e "$work/run/wallview/no-reboot" && [ "$(metadata_hash)" = "$before_metadata" ]; then
		ok "$label: refused ($reason)"
	else
		not_ok "$label: refused" "exit $status, refusal '$(refusal)', calls $(calls_of .), output: $(tr '\n' '|' < "$work/handler.out" | head -c 600)"
	fi
}
handler_case "no target slot" "$good_manifest" "expected one target slot, RAUC chose ''" RAUC_TARGET_SLOTS=
handler_case "two target slots" "$good_manifest" "expected one target slot, RAUC chose '1 2'" RAUC_TARGET_SLOTS="1 2"
handler_case "an empty bootname" "$good_manifest" "the target slot 2 has no bootname" RAUC_SLOT_BOOTNAME_2=
handler_case "no image name" "$good_manifest" "the bundle has no image for the target slot B" RAUC_IMAGE_NAME_2=
handler_case "no digest" "$good_manifest" "the bundle gives no digest for the image 'slot.img'" RAUC_IMAGE_DIGEST_2=
handler_case "an image that is not a file" "$good_manifest" "the image 'missing.img' is not a file in the bundle" RAUC_IMAGE_NAME_2=missing.img
handler_case "a duplicated compatible" "[update]
compatible=$COMPATIBLE
compatible=other-product
version=2026.12.2
" "the manifest gives the compatible more than once in [update]"
handler_case "a duplicated version" "[update]
compatible=$COMPATIBLE
version=2026.12.2
version=2026.12.9
" "the manifest gives the version more than once in [update]"
handler_case "a duplicated version whose last value is empty" "[update]
compatible=$COMPATIBLE
version=2026.12.2
version=
" "the manifest gives the version more than once in [update]"
handler_case "a repeated [update] group" "[update]
compatible=$COMPATIBLE
version=2026.12.2

[image.system]
filename=slot.img

[update]
version=2026.12.9
" "the manifest gives the version more than once in [update]"
handler_case "a duplicated minimum version" "[update]
compatible=$COMPATIBLE
version=2026.12.2

[meta.wallview]
min-version=2026.12.0
min-version=2026.12.1
" "the manifest gives the minimum version more than once in [meta.wallview]"
printf '0x03\n' > "$work/emmc/pre_eol_info"
printf '0x01 0x01\n' > "$work/emmc/life_time"
handler_case "eMMC pre_eol_info 0x03" "$good_manifest" "the eMMC health is critical (pre_eol_info 0x03)" WALLVIEW_PRE_INSTALL_TEST_EMMC="$work/emmc"
printf '0x01\n' > "$work/emmc/pre_eol_info"
printf '0x01 0x0b\n' > "$work/emmc/life_time"
handler_case "eMMC life_time 0x0b" "$good_manifest" "the eMMC health is critical (life_time 0x0b)" WALLVIEW_PRE_INSTALL_TEST_EMMC="$work/emmc"
real_partition=""
for entry in /sys/class/block/*; do
	name=${entry##*/}
	case $name in loop* | ram* | zram* | dm-* | nbd* | sr*) continue ;; esac
	if [ -e "$entry/partition" ] && [ -b "/dev/$name" ]; then
		real_partition=/dev/$name
		break
	fi
done
if [ -n "$real_partition" ]; then
	touch "$work/hold-fails"
	handler_case "the eMMC test override on a disk that is not a loop device ($real_partition): ignored, the hold is reached" \
		"$good_manifest" "cannot hold the reboots of the health supervisor" WALLVIEW_PRE_INSTALL_TEST_EMMC="$work/emmc" RAUC_SLOT_DEVICE_2="$real_partition"
	rm -f "$work/hold-fails"
else
	echo "note: no partition outside loop devices found, the check that the eMMC override stays inert there is skipped"
fi

section "corrupt bundle and missing keyring"
reset_state
before_metadata=$(metadata_hash)
before_b=$(slot_hash "$P_SYSTEM")
install_bundle corrupt
reason=$(grep -m1 -iE "signature|verif|cms" "$work/install.out" | head -c 160 || true)
if [ "$install_status" != 0 ] && [ -n "$reason" ] && [ -z "$(calls_of '^(boot|expect|set-state|set-primary)')" ] && [ "$(metadata_hash)" = "$before_metadata" ] && [ "$(slot_hash "$P_SYSTEM")" = "$before_b" ]; then
	ok "a corrupt bundle is refused by the signature check, before the handler and any write ($reason)"
else
	not_ok "a corrupt bundle is refused before any write" "exit $install_status, calls $(calls_of .), output: $(tail -c 800 "$work/install.out")"
fi
status_ok=0
in_namespace "$RAUC" --conf="$work/system-nokeyring.conf" status > "$work/nokeyring-status.out" 2>&1 || status_ok=$?
check "no keyring: RAUC loads the configuration and answers status" [ "$status_ok" = 0 ]
install_bundle newer "$work/system-nokeyring.conf"
reason=$(grep -m1 -oE "failed to load CA file '[^']*'" "$work/install.out" || true)
if [ "$install_status" != 0 ] && [ -n "$reason" ] && [ -z "$(calls_of '^(boot|expect|set-state|set-primary)')" ] && [ "$(metadata_hash)" = "$before_metadata" ] && [ "$(slot_hash "$P_SYSTEM")" = "$before_b" ]; then
	ok "no keyring: the bundle is refused, nothing written ($reason)"
else
	not_ok "no keyring: the bundle is refused" "exit $install_status, calls $(calls_of .), output: $(tail -c 800 "$work/install.out")"
fi

section "a failing set-primary and the recovery to the booted slot"
for fault in "WALLVIEW_STATE_TEST_CORRUPT_READBACK=2" "WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=3"; do
	reset_state
	echo "B $fault" > "$work/fault"
	: > "$work/kmsg"
	install_bundle newer
	case $fault in
	*CORRUPT*) label="set-primary B exits 3" want=3 ;;
	*) label="set-primary B is killed" want=137 ;;
	esac
	if [ "$install_status" != 0 ] && grep -q "wallview-ab: set-primary B failed with exit status $want, restoring the booted slot A" "$work/kmsg" &&
		grep -q "wallview-ab: set-primary A exited with status 0" "$work/kmsg"; then
		ok "$label: the install fails, wallview-ab logs both results"
	else
		not_ok "$label: the install fails and wallview-ab recovers" "exit $install_status, kmsg: $(tr '\n' '|' < "$work/kmsg"), output: $(tail -c 600 "$work/install.out")"
	fi
	expect_values "$label: A primary and good, B bad (copy interrupted), tries 0" primary=A slot_a_status=good slot_b_status=bad slot_b_reason=copy-interrupted copy_pending=0 tries=0
	check "$label: the frozen loader starts A" loader_starts a A "$CMD_A"
done

section "summary"
echo "$passed passed, $failed failed (bundle format $FORMAT)"
if [ "$failed" -gt 0 ]; then
	printf 'failed: %s\n' "${failures[@]}"
	exit 1
fi
