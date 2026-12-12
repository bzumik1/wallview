#!/bin/sh

if [ -z "$WALLVIEW_BTFW_TEST_NAMESPACE" ]; then
	exec unshare -m --propagation private env WALLVIEW_BTFW_TEST_NAMESPACE=1 sh "$0" "$@"
fi

HERE=$(cd "$(dirname "$0")" && pwd)
S10=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S10wallview-bluetooth-firmware
SHELL_UNDER_TEST=${TEST_SHELL:-sh}
FAILED=0
CURRENT=
if [ -n "$TEST_BUSYBOX" ]; then
	APPLETS=$(mktemp -d)
	for applet in od dd awk head sha256sum losetup mount umount mountpoint fsync readlink timeout; do
		busybox --list | grep -qx "$applet" && ln -s "$(command -v busybox)" "$APPLETS/$applet"
	done
	PATH=$APPLETS:$PATH
fi
if ! command -v fsync > /dev/null; then
	[ -n "$APPLETS" ] || APPLETS=$(mktemp -d)
	printf '#!/bin/sh\nexec sync "$@"\n' > "$APPLETS/fsync"
	chmod +x "$APPLETS/fsync"
	PATH=$APPLETS:$PATH
fi

fail() {
	echo "FAIL [$CURRENT] $1"
	FAILED=$((FAILED + 1))
}

setup() {
	CURRENT=$1
	WORK=$(mktemp -d)
	export WALLVIEW_BTFW_FIRMWARE=$WORK/firmware
	export WALLVIEW_BTFW_STORE=$WORK/data/wallview/bluetooth
	export WALLVIEW_BTFW_VENDOR_DEVICE=$WORK/vendor.img
	export WALLVIEW_BTFW_SYS_BLOCK=$WORK/sys-block
	export WALLVIEW_BTFW_DRIVER=$WORK/driver
	export WALLVIEW_BTFW_RUN=$WORK/run
	export WALLVIEW_BTFW_KMSG=$WORK/kmsg
	export WALLVIEW_BTFW_BACKGROUND=no
	mkdir -p "$WORK/firmware" "$WORK/data/wallview" "$WORK/run" "$WORK/driver/serial0-0" "$WORK/vendor/etc/firmware" "$WORK/sys-block"
	: > "$WORK/driver/unbind"
	: > "$WORK/driver/bind"
	touch "$WORK/run/storage-ready"
}

teardown() {
	mountpoint -q "$WORK/run/vendor" 2>/dev/null && { fail "vendor still mounted"; umount "$WORK/run/vendor"; }
	polls=0
	while losetup -a 2>/dev/null | grep -q "$WORK/vendor.img" && [ "$polls" -lt 20 ]; do
		sleep 0.1
		polls=$((polls + 1))
	done
	if losetup -a 2>/dev/null | grep -q "$WORK/vendor.img"; then
		fail "loop device left attached"
		losetup -a | grep "$WORK/vendor.img" | cut -d: -f1 | while read -r loop; do losetup -d "$loop"; done
	fi
	rm -rf "$WORK"
}

patch_file() {
	{
		printf 'Realtech'
		head -c 85 /dev/zero
		printf '\011\001\000\121\004\375\167'
	} > "$1"
}

config_file() {
	{
		printf '\125\253\043\207\023\000\014\000\020\002\200\222\004'
		head -c 12 /dev/zero | tr '\0' '\001'
	} > "$1"
}

vendor_files() {
	patch_file "$WORK/vendor/etc/firmware/rtl8723ds_fw"
	config_file "$WORK/vendor/etc/firmware/rtl8723ds_config"
}

vendor_image() {
	rm -f "$WORK/vendor.img"
	mke2fs -q -F -t ext4 -b 4096 -d "$WORK/vendor" "$WORK/vendor.img" 16M
}

vendor_hash() {
	sha256sum "$WORK/vendor.img" | cut -d' ' -f1
}

start() {
	$SHELL_UNDER_TEST "$S10" start > "$WORK/out" 2>&1
	CODE=$?
	[ "$CODE" = 0 ] || fail "exit code $CODE"
}

state() {
	cat "$WORK/run/bluetooth-firmware" 2>/dev/null
}

same() {
	[ "$(sha256sum < "$1")" = "$(sha256sum < "$2")" ]
}

installed_from_vendor() {
	same "$WORK/firmware/rtl_bt/rtl8723ds_fw.bin" "$WORK/vendor/etc/firmware/rtl8723ds_fw" &&
		same "$WORK/firmware/rtl_bt/rtl8723ds_config.bin" "$WORK/vendor/etc/firmware/rtl8723ds_config"
}

stored() {
	same "$WALLVIEW_BTFW_STORE/rtl8723ds_fw.bin" "$WORK/vendor/etc/firmware/rtl8723ds_fw" &&
		same "$WALLVIEW_BTFW_STORE/rtl8723ds_config.bin" "$WORK/vendor/etc/firmware/rtl8723ds_config" &&
		(cd "$WALLVIEW_BTFW_STORE" && sha256sum -c SHA256SUMS > /dev/null 2>&1)
}

reprobed() {
	[ "$(cat "$WORK/driver/unbind")" = serial0-0 ] && [ "$(cat "$WORK/driver/bind")" = serial0-0 ]
}

not_reprobed() {
	[ ! -s "$WORK/driver/unbind" ] && [ ! -s "$WORK/driver/bind" ]
}

nothing_installed() {
	[ ! -e "$WORK/firmware/rtl_bt/rtl8723ds_fw.bin" ] && [ ! -e "$WORK/firmware/rtl_bt/rtl8723ds_config.bin" ]
}

logged() {
	grep -q "$1" "$WORK/kmsg" 2>/dev/null
}

partition() {
	mkdir -p "$WORK/sys-block/$1"
	printf 'DEVNAME=%s\nPARTNAME=%s\n' "$1" "$2" > "$WORK/sys-block/$1/uevent"
}

with_command() {
	mkdir -p "$WORK/bin"
	printf '#!/bin/sh\n: > "%s.used"\n%s\n' "$WORK/bin/$1" "$2" > "$WORK/bin/$1"
	chmod +x "$WORK/bin/$1"
}

used() {
	[ -e "$WORK/bin/$1.used" ] && return 0
	if [ -n "$TEST_BUSYBOX" ]; then
		echo "SKIP [$CURRENT] $SHELL_UNDER_TEST runs its own $1, not the test's"
	else
		fail "the test's $1 was not used"
	fi
	return 1
}

uptime_ms() {
	awk '{ printf "%d\n", $1 * 1000 }' /proc/uptime
}

start_with_commands() {
	saved_path=$PATH
	PATH=$WORK/bin:$PATH
	start
	PATH=$saved_path
}

setup "first boot copies from vendor, keeps a copy in /data and probes again"
vendor_files
vendor_image
before=$(vendor_hash)
start
installed_from_vendor || fail "firmware not installed"
stored || fail "no valid copy in /data"
reprobed || fail "not probed again"
[ "$(state)" = "$WALLVIEW_BTFW_STORE" ] || fail "state $(state)"
[ "$(vendor_hash)" = "$before" ] || fail "vendor image changed"
logged "copied from the vendor partition" || fail "copy not logged"
logged "not seen before" || fail "hash not logged"
logged "fw_version 0x00000000" || fail "fw_version not logged"
[ -e "$WORK/run/bluetooth-firmware.stage" ] && fail "stage left behind"
teardown

setup "a second start in the same boot does nothing"
vendor_files
vendor_image
start
: > "$WORK/driver/unbind"
: > "$WORK/driver/bind"
rm -rf "$WORK/firmware/rtl_bt"
start
not_reprobed || fail "probed again"
nothing_installed || fail "installed again"
teardown

setup "later boot uses the copy in /data without the vendor partition"
vendor_files
vendor_image
start
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WORK/vendor.img"
: > "$WORK/driver/unbind"
: > "$WORK/driver/bind"
start
installed_from_vendor || fail "firmware not installed from /data"
reprobed || fail "not probed again"
[ "$(state)" = "$WALLVIEW_BTFW_STORE" ] || fail "state $(state)"
teardown

setup "no vendor partition and no copy: Bluetooth off, boot goes on"
start
nothing_installed || fail "something installed"
not_reprobed || fail "probed again"
[ "$(state)" = none ] || fail "state $(state)"
logged "Bluetooth stays off" || fail "not logged"
[ -e "$WALLVIEW_BTFW_STORE" ] && fail "store created"
teardown

setup "no vendor device set: the partition is found by its name"
unset WALLVIEW_BTFW_VENDOR_DEVICE
partition mmcblk9p11 cache
partition mmcblk9p12 vendor
start
logged "/dev/mmcblk9p12 cannot be read" || fail "the missing device was not reported"
[ "$(state)" = none ] || fail "state $(state)"
teardown

setup "two vendor partitions are refused"
unset WALLVIEW_BTFW_VENDOR_DEVICE
partition mmcblk9p11 cache
partition mmcblk9p12 vendor
partition mmcblk9p13 vendor
start
logged "no single vendor partition found on mmcblk9" || fail "not refused"
teardown

setup "a vendor partition on another disk than cache is ignored"
unset WALLVIEW_BTFW_VENDOR_DEVICE
partition mmcblk9p11 cache
partition mmcblk8p1 vendor
partition mmcblk9p12 vendor
start
logged "/dev/mmcblk9p12 cannot be read" || fail "the vendor partition next to cache was not chosen"
logged "mmcblk8p1" && fail "the vendor partition on the other disk was used"
teardown

setup "only a vendor partition on another disk than cache: Bluetooth off"
unset WALLVIEW_BTFW_VENDOR_DEVICE
partition mmcblk9p11 cache
partition mmcblk8p1 vendor
start
logged "no single vendor partition found on mmcblk9" || fail "not refused"
[ "$(state)" = none ] || fail "state $(state)"
teardown

setup "without a single cache partition vendor is not searched"
unset WALLVIEW_BTFW_VENDOR_DEVICE
partition mmcblk9p12 vendor
start
logged "no single cache partition" || fail "not refused without cache"
partition mmcblk8p1 cache
partition mmcblk9p11 cache
rm -f "$WORK/run/bluetooth-firmware" "$WORK/kmsg"
start
logged "no single cache partition" || fail "not refused with two cache partitions"
[ "$(state)" = none ] || fail "state $(state)"
teardown

setup "a wiped /data is filled again from the vendor partition"
vendor_files
vendor_image
start
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WALLVIEW_BTFW_STORE"
start
stored || fail "no copy in /data"
installed_from_vendor || fail "not installed"
teardown

setup "a damaged copy is replaced from the vendor partition"
vendor_files
vendor_image
start
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware"
printf 'X' | dd of="$WALLVIEW_BTFW_STORE/rtl8723ds_fw.bin" bs=1 seek=20 conv=notrunc 2>/dev/null
start
logged "damaged or incomplete" || fail "damage not logged"
stored || fail "copy not replaced"
installed_from_vendor || fail "not installed"
teardown

setup "a damaged copy without the vendor partition: Bluetooth off, copy kept"
vendor_files
vendor_image
start
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WORK/vendor.img"
printf 'X' | dd of="$WALLVIEW_BTFW_STORE/rtl8723ds_fw.bin" bs=1 seek=20 conv=notrunc 2>/dev/null
start
nothing_installed || fail "damaged copy installed"
[ "$(state)" = none ] || fail "state $(state)"
[ -e "$WALLVIEW_BTFW_STORE/rtl8723ds_fw.bin" ] || fail "damaged copy removed"
teardown

setup "the image's own firmware is kept and nothing is probed again"
vendor_files
vendor_image
mkdir -p "$WORK/firmware/rtl_bt"
echo image > "$WORK/firmware/rtl_bt/rtl8723ds_fw.bin"
echo image > "$WORK/firmware/rtl_bt/rtl8723ds_config.bin"
start
[ "$(cat "$WORK/firmware/rtl_bt/rtl8723ds_fw.bin")" = image ] || fail "image firmware replaced"
not_reprobed || fail "probed again"
[ "$(state)" = image ] || fail "state $(state)"
stored || fail "no copy kept in /data"
teardown

setup "/data not ready: installed from the vendor partition without a copy"
vendor_files
vendor_image
rm -f "$WORK/run/storage-ready"
start
installed_from_vendor || fail "not installed"
reprobed || fail "not probed again"
[ -e "$WALLVIEW_BTFW_STORE" ] && fail "copy written without /data"
logged "/data is not available" || fail "not logged"
teardown

setup "a patch with the wrong trailer is refused"
vendor_files
printf '\011\001\000\121\004\375\166' | dd of="$WORK/vendor/etc/firmware/rtl8723ds_fw" bs=1 seek=93 conv=notrunc 2>/dev/null
vendor_image
start
nothing_installed || fail "installed"
[ -e "$WALLVIEW_BTFW_STORE" ] && fail "stored"
logged "fail the header checks" || fail "not logged"
teardown

setup "a patch without the Realtech signature is refused"
vendor_files
printf 'Realtecx' | dd of="$WORK/vendor/etc/firmware/rtl8723ds_fw" bs=1 conv=notrunc 2>/dev/null
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a patch above the size limit is refused"
vendor_files
{
	printf 'Realtech'
	head -c 262200 /dev/zero
	printf '\011\001\000\121\004\375\167'
} > "$WORK/vendor/etc/firmware/rtl8723ds_fw"
mke2fs -q -F -t ext4 -b 4096 -d "$WORK/vendor" "$WORK/vendor.img" 16M
start
nothing_installed || fail "installed"
teardown

setup "a config without the UART entry is refused"
vendor_files
{
	printf '\125\253\043\207\023\000\074\000\020'
	head -c 16 /dev/zero
} > "$WORK/vendor/etc/firmware/rtl8723ds_config"
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a config whose length field disagrees is refused"
vendor_files
printf '\024' | dd of="$WORK/vendor/etc/firmware/rtl8723ds_config" bs=1 seek=4 conv=notrunc 2>/dev/null
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a config with an entry past its end is refused"
vendor_files
printf '\021' | dd of="$WORK/vendor/etc/firmware/rtl8723ds_config" bs=1 seek=8 conv=notrunc 2>/dev/null
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a config with two entries including the UART entry is accepted"
vendor_files
{
	printf '\125\253\043\207\034\000\074\000\006'
	head -c 6 /dev/zero
	printf '\014\000\020\001\120\000\000'
	head -c 12 /dev/zero | tr '\0' '\002'
} > "$WORK/vendor/etc/firmware/rtl8723ds_config"
vendor_image
start
installed_from_vendor || fail "not installed"
teardown

setup "a config with an unknown baud rate code is refused"
vendor_files
printf '\001\001\001\001' | dd of="$WORK/vendor/etc/firmware/rtl8723ds_config" bs=1 seek=9 conv=notrunc 2>/dev/null
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a config above the size limit is refused"
vendor_files
{
	printf '\125\253\043\207\033\004\014\000\020\002\200\222\004'
	head -c 12 /dev/zero
	for entry in 1 2 3 4; do
		printf '\074\000\377'
		head -c 255 /dev/zero
	done
} > "$WORK/vendor/etc/firmware/rtl8723ds_config"
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a vendor partition with a journal to replay is read without writing it"
vendor_files
vendor_image
debugfs -w -R "feature needs_recovery" "$WORK/vendor.img" > /dev/null 2>&1
dumpe2fs -h "$WORK/vendor.img" 2>/dev/null | grep -q needs_recovery || fail "needs_recovery not set"
before=$(vendor_hash)
start
installed_from_vendor || fail "not installed"
[ "$(vendor_hash)" = "$before" ] || fail "vendor image changed"
teardown

setup "a symbolic link to the firmware directory on the vendor partition is refused"
mkdir -p "$WORK/vendor/etc/real"
patch_file "$WORK/vendor/etc/real/rtl8723ds_fw"
config_file "$WORK/vendor/etc/real/rtl8723ds_config"
rmdir "$WORK/vendor/etc/firmware"
ln -s real "$WORK/vendor/etc/firmware"
vendor_image
start
nothing_installed || fail "installed"
teardown

setup "a copy that cannot be kept in /data is still installed"
vendor_files
vendor_image
rm -rf "$WORK/data/wallview"
echo file > "$WORK/data/wallview"
start
installed_from_vendor || fail "not installed"
reprobed || fail "not probed again"
logged "cannot keep a copy" || fail "not logged"
[ "$(state)" = "$WORK/run/bluetooth-firmware.stage" ] || fail "state $(state)"
teardown

setup "an interrupted copy in /data is completed without the vendor partition"
vendor_files
vendor_image
start
mv "$WALLVIEW_BTFW_STORE" "$WALLVIEW_BTFW_STORE.new"
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WORK/vendor.img"
start
logged "completed the interrupted copy" || fail "not logged"
stored || fail "copy not completed"
[ -e "$WALLVIEW_BTFW_STORE.new" ] && fail "partial copy left"
installed_from_vendor || fail "not installed"
teardown

setup "an interrupted copy whose directory cannot be written out is still used"
vendor_files
vendor_image
start
mv "$WALLVIEW_BTFW_STORE" "$WALLVIEW_BTFW_STORE.new"
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WORK/vendor.img"
: > "$WORK/driver/unbind"
: > "$WORK/driver/bind"
with_command fsync 'exit 1'
start_with_commands
if used fsync; then
	logged "could not be written out" || fail "not logged"
	installed_from_vendor || fail "not installed"
	reprobed || fail "not probed again"
	[ "$(state)" = "$WALLVIEW_BTFW_STORE" ] || fail "state $(state)"
fi
teardown

setup "an interrupted copy that cannot be renamed is used where it is"
vendor_files
vendor_image
start
mv "$WALLVIEW_BTFW_STORE" "$WALLVIEW_BTFW_STORE.new"
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WORK/vendor.img"
: > "$WORK/driver/unbind"
: > "$WORK/driver/bind"
mount --bind "$WORK/data/wallview" "$WORK/data/wallview"
mount -o remount,bind,ro "$WORK/data/wallview"
start
umount "$WORK/data/wallview"
logged "using $WALLVIEW_BTFW_STORE.new" || fail "not logged"
installed_from_vendor || fail "not installed"
reprobed || fail "not probed again"
[ "$(state)" = "$WALLVIEW_BTFW_STORE.new" ] || fail "state $(state)"
teardown

setup "a loop device attached by a losetup that then fails is detached"
vendor_files
vendor_image
with_command losetup "\"$(command -v losetup)\" \"\$@\" || exit
[ \"\$1\" = -r ] && exit 1
exit 0"
start_with_commands
if used losetup; then
	logged "no read-only loop device" || fail "not logged"
	nothing_installed || fail "installed"
	[ "$(state)" = none ] || fail "state $(state)"
fi
teardown

setup "a staging directory that cannot be written is not reported as missing files"
vendor_files
vendor_image
mkdir -p "$WORK/run/bluetooth-firmware.stage"
mount -t tmpfs -o ro tmpfs "$WORK/run/bluetooth-firmware.stage"
start
umount "$WORK/run/bluetooth-firmware.stage"
logged "cannot copy the vendor partition's Bluetooth files" || fail "not logged"
logged "missing on the vendor partition" && fail "reported as missing on the vendor partition"
nothing_installed || fail "installed"
[ "$(state)" = none ] || fail "state $(state)"
teardown

setup "a valid copy is used while /data is not reported ready"
vendor_files
vendor_image
start
rm -rf "$WORK/firmware/rtl_bt" "$WORK/run/bluetooth-firmware" "$WORK/vendor.img"
rm -f "$WORK/run/storage-ready"
start
installed_from_vendor || fail "not installed"
[ "$(state)" = "$WALLVIEW_BTFW_STORE" ] || fail "state $(state)"
teardown

setup "a failed unbind leaves the device bound"
vendor_files
vendor_image
rm -f "$WORK/driver/unbind"
mkdir "$WORK/driver/unbind"
start
[ -s "$WORK/driver/bind" ] && fail "bound although the unbind failed"
logged "could not be probed again" || fail "not logged"
teardown

setup "the probe runs in the background"
vendor_files
vendor_image
export WALLVIEW_BTFW_BACKGROUND=yes
start
polls=0
until { [ "$(state)" != pending ] && logged "probed again"; } || [ "$polls" -ge 300 ]; do
	sleep 0.1
	polls=$((polls + 1))
done
reprobed || fail "not probed again"
installed_from_vendor || fail "not installed"
stored || fail "no valid copy in /data"
[ "$(state)" = "$WALLVIEW_BTFW_STORE" ] || fail "state $(state)"
teardown

setup "a slow vendor mount does not hold up the start"
vendor_files
vendor_image
export WALLVIEW_BTFW_BACKGROUND=yes
with_command mount "sleep 3
exec \"$(command -v mount)\" \"\$@\""
before=$(uptime_ms)
start_with_commands
took=$(($(uptime_ms) - before))
first=$(state)
polls=0
until { [ "$(state)" != pending ] && logged "probed again"; } || [ "$polls" -ge 300 ]; do
	sleep 0.1
	polls=$((polls + 1))
done
if used mount; then
	[ "$first" = pending ] || fail "state $first right after the start"
	[ "$took" -lt 1500 ] || fail "the start took $took ms"
	installed_from_vendor || fail "not installed"
	[ "$(state)" = "$WALLVIEW_BTFW_STORE" ] || fail "state $(state)"
fi
teardown

setup "a state file that cannot be written is logged and nothing runs"
vendor_files
vendor_image
mount -t tmpfs -o ro tmpfs "$WORK/run"
start
umount "$WORK/run"
logged "cannot write $WORK/run/bluetooth-firmware" || fail "not logged"
nothing_installed || fail "installed"
not_reprobed || fail "probed"
teardown

setup "a start in the same boot while the background job runs does nothing"
echo pending > "$WORK/run/bluetooth-firmware"
vendor_files
vendor_image
start
nothing_installed || fail "installed"
not_reprobed || fail "probed again"
[ "$(state)" = pending ] || fail "state $(state)"
teardown

setup "symbolic links on the vendor partition are refused"
patch_file "$WORK/vendor/etc/firmware/real_fw"
ln -s real_fw "$WORK/vendor/etc/firmware/rtl8723ds_fw"
config_file "$WORK/vendor/etc/firmware/rtl8723ds_config"
vendor_image
start
nothing_installed || fail "installed"
logged "missing on the vendor partition" || fail "not logged"
teardown

setup "a vendor partition that is not ext4: Bluetooth off"
head -c 16777216 /dev/zero > "$WORK/vendor.img"
start
nothing_installed || fail "installed"
logged "cannot be mounted" || fail "not logged"
teardown

setup "a firmware directory that cannot be written: Bluetooth off, boot goes on"
vendor_files
vendor_image
rm -rf "$WORK/firmware"
echo file > "$WORK/firmware"
start
[ "$(state)" = none ] || fail "state $(state)"
not_reprobed || fail "probed again"
logged "cannot install" || fail "not logged"
teardown

setup "no device bound to hci_uart_h5 yet"
vendor_files
vendor_image
rm -rf "$WORK/driver/serial0-0"
start
installed_from_vendor || fail "not installed"
not_reprobed || fail "probed without a device"
logged "no device bound" || fail "not logged"
teardown

[ -n "$APPLETS" ] && rm -rf "$APPLETS"

if [ "$FAILED" -eq 0 ]; then
	echo "all Bluetooth firmware tests passed"
else
	echo "$FAILED Bluetooth firmware test checks failed"
	exit 1
fi
