#!/bin/bash
set -euo pipefail

if [ $# -ne 2 ]; then
	echo "usage: $0 PYTHON_WITH_AIOESPHOMEAPI PYTHON_WITH_REQUIREMENTS_TEST" >&2
	exit 2
fi
API_PYTHON=$(command -v "$1")
TEST_PYTHON=$(command -v "$2")
WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
OVERLAY=$WALLVIEW/buildroot/board/wallview/rootfs-overlay
BUILDROOT=${BUILDROOT:-$HOME/src/buildroot}
CACHE=${RAUC_TEST_CACHE:-/var/tmp/wallview-rauc-host}
JOBS=${BR2_JLEVEL:-3}
RAUC_VERSION=1.15.2
LOADER_COMMIT=402160a2c3bcef488cae00e50ee26ca9b9680865
BUSYBOX=$(command -v busybox)
MIB=1048576
DISK_SECTORS=15269888
COMPATIBLE=wallview-nspanel-pro-86
VERSIONS="2026.12.1 2026.12.2 2026.12.3 2026.12.4 2026.12.5"
FIXTURE=$WALLVIEW/tests/fixtures/update-results-e2e.json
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
CMDLINE="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60"
CMD_GOLDEN="console=ttyS2,1500000n8 rdinit=/init panic=5 golden"

for name in misc backup cache system metadata stback; do
	if grep -qsx "PARTNAME=$name" /sys/class/block/*/uevent; then
		echo "a block device with PARTNAME=$name already exists in this VM, the test needs the names to itself" >&2
		exit 1
	fi
done
if ! sudo dmsetup targets 2>/dev/null | grep -q '^verity'; then
	if [ "${RAUC_TEST_LOAD_DM_VERITY:-0}" != 1 ]; then
		echo "the test needs dm-verity: the agent installs with the manifest hash, which only verity bundles have (RAUC_TEST_LOAD_DM_VERITY=1 loads the module)" >&2
		exit 1
	fi
	sudo modprobe dm-verity
fi

work=$(mktemp -d -p /var/tmp wallview-ota-e2e.XXXXXX)
disk=""
cleanup() {
	set +e
	[ -z "$disk" ] || sudo losetup -d "$disk"
	if [ "${OTA_E2E_KEEP:-0}" = 1 ]; then
		echo "kept $work"
	else
		sudo rm -rf "$work"
	fi
}
trap cleanup EXIT

echo "== build"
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
SERVICE=$CACHE/rauc-service
if ! "$SERVICE/build/rauc" --version 2>/dev/null | grep -qx "rauc $RAUC_VERSION"; then
	pkg-config --exists dbus-1 || { echo "the RAUC service build needs the D-Bus development files (libdbus-1-dev)" >&2; exit 1; }
	rm -rf "$SERVICE"
	mkdir -p "$SERVICE"
	tar -xf "$BR2_DL_DIR/rauc/rauc-$RAUC_VERSION.tar.xz" -C "$SERVICE"
	if ! (
		cd "$SERVICE/rauc-$RAUC_VERSION"
		export PATH=$CACHE/host/bin:$PATH PKG_CONFIG=$CACHE/host/bin/pkgconf LDFLAGS="-Wl,-rpath,$CACHE/host/lib"
		export PKG_CONFIG_LIBDIR=$CACHE/host/lib/pkgconfig:$CACHE/host/share/pkgconfig:/usr/lib/$(gcc -dumpmachine)/pkgconfig:/usr/share/pkgconfig
		meson setup "$SERVICE/build" -Dservice=true -Djson=enabled -Dnetwork=false -Dstreaming=false -Dtests=false \
			-Dgpt=disabled -Dsystemdunitdir="$SERVICE/unused"
		ninja -C "$SERVICE/build" -j "$JOBS"
	) > "$SERVICE/build.log" 2>&1; then
		tail -40 "$SERVICE/build.log"
		exit 1
	fi
fi
CARGO=${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$CACHE/agent-target}
"$CARGO" clean -q -p wallview-agent --manifest-path "$WALLVIEW/agent/Cargo.toml"
"$CARGO" build -q -j "$JOBS" --manifest-path "$WALLVIEW/agent/Cargo.toml"
mkdir "$work/bin" "$work/busybox" "$work/slots" "$work/data" "$work/www" "$work/www/channels" "$work/lib-upper" "$work/lib-upper/wallview" "$work/lib-work"
cc -O2 -s -static -Wall -Wextra -Werror -o "$work/wallview-state" "$WALLVIEW/initramfs/state/wallview-state.c"
cat > "$work/unreadable-copy.c" <<EOF
#include "$WALLVIEW/initramfs/state/wallview-state.c"

ssize_t __real_pread(int fd, void *buffer, size_t count, off_t offset);

ssize_t __wrap_pread(int fd, void *buffer, size_t count, off_t offset)
{
	const char *copy = getenv("UNREADABLE_RECORD_COPY");

	if (copy && fd == partitions[METADATA].read_fd && offset == (off_t)atoi(copy) * RECORD_COPY_DISTANCE) {
		errno = EIO;
		return -1;
	}
	return __real_pread(fd, buffer, count, offset);
}
EOF
cc -O2 -static -Wall -Wextra -Werror -Wl,--wrap=pread -o "$work/wallview-state-unreadable" "$work/unreadable-copy.c"
ln -s "$SERVICE/build/rauc" "$work/rauc"
cp "$CARGO_TARGET_DIR/debug/wallview-agent" "$work/bin/wallview-agent"
agent_source=$(cd "$WALLVIEW/agent" && pwd -P)
grep -qazxF -- "$agent_source" "$work/bin/wallview-agent" || { echo "the built agent was not compiled from $agent_source" >&2; exit 1; }
cat > "$work/bin/wallview-state" <<EOF
#!$BUSYBOX sh
echo "\$*" >> "$work/calls"
if [ -s "$work/unreadable-copy" ]; then
	export UNREADABLE_RECORD_COPY="\$(cat "$work/unreadable-copy")"
	exec "$work/wallview-state-unreadable" "\$@"
fi
exec "$work/wallview-state" "\$@"
EOF
cat > "$work/bin/wallview-boot" <<EOF
#!$BUSYBOX sh
echo "boot \$*" >> "$work/calls"
exec "$BUSYBOX" sh "$WALLVIEW/initramfs/wallview-boot" "\$@"
EOF
printf '#!%s sh\necho "log $*" >> "%s/calls"\n' "$BUSYBOX" "$work" > "$work/bin/wallview-log"
printf '#!%s sh\necho reboot >> "%s/calls"\n: > "%s/reboot-requested"\n' "$BUSYBOX" "$work" "$work" > "$work/bin/reboot"
for handler in wallview-ab rauc-pre-install; do
	printf '#!%s sh\nexec "%s" sh "%s" "$@"\n' "$BUSYBOX" "$BUSYBOX" "$OVERLAY/usr/lib/wallview/$handler" > "$work/lib-upper/wallview/$handler"
done
sed -i '1a sleep 1' "$work/lib-upper/wallview/rauc-pre-install"
chmod 0755 "$work/bin/wallview-state" "$work/bin/wallview-boot" "$work/bin/wallview-log" "$work/bin/reboot" "$work/lib-upper/wallview/"*
"$BUSYBOX" --install -s "$work/busybox"
echo "rauc $("$work/rauc" --version), agent from $agent_source, wallview-state ready"

echo "== keys, images and bundles"
mkdir "$work/keys"
(
	cd "$work/keys"
	openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout ca.key -out ca.crt -days 30 \
		-subj "/CN=WallView test root" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2> /dev/null
	openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout signing.key -out signing.csr -subj "/CN=WallView test signing" 2> /dev/null
	printf 'basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature\n' > signing.ext
	openssl x509 -req -in signing.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 30 -extfile signing.ext -out signing.crt 2> /dev/null
)
make_boot() {
	local dir=$work/img-$1
	mkdir -p "$dir/ramdisk/boot"
	head -c 3000 /dev/urandom > "$dir/ramdisk/boot/wallview.dtb"
	(cd "$dir/ramdisk" && find . | cpio -o -H newc --owner=0:0 --quiet | gzip -9) > "$dir/initrd"
	head -c "$3" /dev/urandom > "$dir/kernel"
	head -c 2000 /dev/urandom > "$dir/vendor.dtb"
	python3 -I "$WALLVIEW/tools/mkbootimg.py" --kernel "$dir/kernel" --ramdisk "$dir/initrd" --dtb "$dir/vendor.dtb" \
		--cmdline "$2" --output "$work/$1.img" > /dev/null
}
make_slot() {
	local slot=$work/slots/$1.slot
	truncate -s $((64 * MIB)) "$slot"
	dd if="$work/$1.img" of="$slot" conv=notrunc status=none
	printf 'NAME="WallView OS"\nID=wallview\nVERSION_ID=%s\nWALLVIEW_VARIANT=dev\n' "$1" > "$work/os-release-$1"
	truncate -s 4096 "$work/os-release-$1"
	cat "$work/os-release-$1" >> "$slot"
	head -c $((512 * 1024)) /dev/urandom >> "$slot"
}
make_bundle() {
	local dir=$work/bundle-$1
	mkdir -p "$dir"
	cp "$work/slots/$1.slot" "$dir/slot.img"
	printf '[update]\ncompatible=%s\nversion=%s\n\n[bundle]\nformat=verity\n\n[image.system]\nfilename=slot.img\n%s' \
		"$COMPATIBLE" "$1" "${2:-}" > "$dir/manifest.raucm"
	PATH="$CACHE/host/bin:$PATH" "$RAUC" bundle --cert="$work/keys/signing.crt" --key="$work/keys/signing.key" \
		--mksquashfs-args="-comp gzip" "$dir" "$work/www/channels/wallview-$1.raucb" > "$work/bundle-$1.log" 2>&1
}
size=2000000
for version in $VERSIONS; do
	size=$((size + 111111))
	make_boot "$version" "$CMDLINE release=$version" "$size"
	make_slot "$version"
done
make_boot golden "$CMD_GOLDEN" 1800000
for version in 2026.12.2 2026.12.3 2026.12.4; do
	make_bundle "$version"
done
make_bundle 2026.12.5 "
[meta.wallview]
min-version=2026.12.9
"
echo "slot images $VERSIONS, golden, verity bundles 2026.12.2 to 2026.12.5 (2026.12.5 needs at least 2026.12.9)"

echo "== test disk"
truncate -s $((DISK_SECTORS * 512)) "$work/disk.img"
{
	echo "label: gpt"
	while read -r name start size; do
		echo "start=$start, size=$size, name=$name"
	done <<< "$LAYOUT"
} | sfdisk --quiet "$work/disk.img"
disk=$(sudo losetup -f --show -P "$work/disk.img")
for _ in $(seq 1 100); do
	[ -b "${disk}p20" ] && break
	sleep 0.1
done
udevadm settle -t 10 2>/dev/null || true
echo "$disk" > "$work/disk"
sudo dd if="$work/slots/2026.12.1.slot" of="${disk}p19" bs=1M conv=notrunc,fsync status=none
sudo dd if="$work/golden.img" of="${disk}p8" bs=1M conv=notrunc,fsync status=none
sed -e "s|^path=/etc/rauc/keyring.pem|path=$work/keys/ca.crt|" \
	-e "s|^device=/dev/disk/by-partlabel/stback|device=${disk}p19|" \
	-e "s|^device=/dev/disk/by-partlabel/system|device=${disk}p11|" \
	"$OVERLAY/etc/rauc/system.conf" > "$work/system.conf"
dd if=/dev/zero of="$work/data.img" bs=1M count=64 status=none
mkfs.ext4 -q -F "$work/data.img"
echo "disk $disk with the panel's partition table, 2026.12.1 in A (stback), golden in backup"

echo "== frozen loader $LOADER_COMMIT and the init's A/B code"
git -C "$WALLVIEW" show "$LOADER_COMMIT:initramfs/init" > "$work/loader-init"
{
	echo "stage=loader"
	sed -n '/^find_partition() {/,/^start_watchdog() {/p' "$work/loader-init" | sed '$d'
	sed -n '/^partition_u32() {/,/^configure_devices() {/p' "$work/loader-init" | sed '$d'
} > "$work/loader.sh"
for marker in '^start_watchdog() {' '^configure_devices() {'; do
	grep -q "$marker" "$work/loader-init" || { echo "the end marker $marker was not found in $LOADER_COMMIT:initramfs/init" >&2; exit 1; }
done
grep -q '^if \[ "$stage" = loader \]; then' "$work/loader.sh" || { echo "the loader block was not found in $LOADER_COMMIT:initramfs/init" >&2; exit 1; }
cat > "$work/loader-run.sh" <<EOF
kexec() {
	if [ "\$1" = -e ]; then
		echo "\$candidate" > "$work/loader.slot"
		exit 0
	fi
	for argument in "\$@"; do
		case \$argument in
		--command-line=*) printf '%s\n' "\${argument#--command-line=}" > "$work/loader.cmdline" ;;
		esac
	done
}
save_log() {
	:
}
reboot() {
	echo none > "$work/loader.slot"
	exit 0
}
mount -t tmpfs tmpfs /tmp || exit 2
. "$work/loader.sh"
EOF
cat > "$work/init-run.sh" <<EOF
. "$WALLVIEW/initramfs/ab.sh"
AB_STATE="$work/bin/wallview-state"
ab_read_cmdline
ab_reconcile
EOF
cat > "$work/golden-run.sh" <<EOF
. "$WALLVIEW/initramfs/ab.sh"
AB_STATE="$work/bin/wallview-state"
AB_TTY="$work/tty"
AB_SYSRQ="$work/sysrq"
reboot() {
	echo reboot > "$work/golden.end"
	exit 0
}
save_log() {
	:
}
dmesg() {
	:
}
ab_read_cmdline
ab_golden
echo rescue > "$work/golden.end"
EOF
printf 'NAME="WallView OS"\n' > "$work/os-release"
: > "$work/cmdline"
: > "$work/kmsg"
: > "$work/boot_id"
cat > "$work/bus.conf" <<EOF
<busconfig>
  <type>system</type>
  <listen>unix:path=$work/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
    <allow send_type="method_call"/>
    <allow send_type="signal"/>
    <allow send_type="method_return"/>
    <allow send_type="error"/>
    <allow receive_type="method_call"/>
    <allow receive_type="signal"/>
    <allow receive_type="method_return"/>
    <allow receive_type="error"/>
  </policy>
</busconfig>
EOF
cat > "$work/namespace.sh" <<EOF
ip link set lo up
mount --make-rprivate /
mount -o loop "$work/data.img" "$work/data"
mount --bind "$work/data" /data
mount -t tmpfs tmpfs /run
mount --bind "$work/cmdline" /proc/cmdline
mount --bind "$work/kmsg" /dev/kmsg
mount --bind "$work/boot_id" /proc/sys/kernel/random/boot_id
mount -t overlay overlay -o "lowerdir=/usr/lib,upperdir=$work/lib-upper,workdir=$work/lib-work" /usr/lib
mount --bind "$work/os-release" /etc/os-release
mkdir -p /data/wallview /data/rauc
printf 'channel=stable\nsource=http://127.0.0.1:8765/channels\nautomatic=0\n' > /data/wallview/update
export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$work/bus"
bus=""
server=""
runner=""
stop() {
	started=\$(cat "$work/agent.pid" "$work/rauc.pid" 2>/dev/null) || true
	kill \$runner \$started \$server \$bus 2>/dev/null || true
	wait \$runner \$server \$bus 2>/dev/null || true
	for pid in \$started; do
		for i in \$(seq 1 50); do [ -e /proc/\$pid ] || break; sleep 0.1; done
	done
}
trap stop EXIT
trap 'exit 130' INT TERM
dbus-daemon --config-file="$work/bus.conf" --nofork > "$work/bus.log" 2>&1 &
bus=\$!
for i in \$(seq 1 50); do [ -S "$work/bus" ] && break; sleep 0.1; done
"$API_PYTHON" -m http.server --bind 127.0.0.1 --directory "$work/www" 8765 > "$work/http.log" 2>&1 &
server=\$!
for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 8765 2>/dev/null && break; done
status=0
PATH="$work/bin:\$PATH" "$API_PYTHON" "$WALLVIEW/tools/test_ota_e2e.py" run "$work" &
runner=\$!
wait \$runner || status=\$?
runner=""
exit \$status
EOF

echo "== the A/B path"
status=0
sudo unshare -mn /bin/bash -eu "$work/namespace.sh" || status=$?
if [ $status -ne 0 ]; then
	echo "-- agent.log (tail)"
	sudo tail -30 "$work/agent.log" 2>/dev/null || true
	echo "-- rauc.log (tail)"
	sudo tail -30 "$work/rauc.log" 2>/dev/null || true
	exit $status
fi

echo "== Home Assistant integration"
if ! (cd "$WALLVIEW" && WALLVIEW_E2E_RESULTS="$work/results.json" "$TEST_PYTHON" -m pytest -q -p no:cacheprovider tests/test_update_replay.py) > "$work/pytest.log" 2>&1; then
	tail -40 "$work/pytest.log"
	echo "FAIL the integration does not take the recorded results as expected"
	exit 1
fi
echo "ok   the integration raises and clears the repair issue at every step of the recorded results"
if [ "${OTA_E2E_RECORD:-0}" = 1 ]; then
	cp "$work/results.json" "$FIXTURE"
	echo "recorded $FIXTURE"
elif ! "$API_PYTHON" "$WALLVIEW/tools/test_ota_e2e.py" compare "$work/results.json" "$FIXTURE"; then
	echo "FAIL the results differ from $FIXTURE (OTA_E2E_RECORD=1 rewrites it)"
	exit 1
fi
echo "PASS"
