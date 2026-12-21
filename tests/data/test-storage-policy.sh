#!/bin/sh

overlay=$(cd "$(dirname "$0")/../../buildroot/board/wallview/rootfs-overlay" && pwd)
export WALLVIEW_STORAGE_LIB=$overlay/usr/lib/wallview/storage
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export WALLVIEW_DATA_RUN=$work WALLVIEW_USERDATA_RUN=$work WALLVIEW_DATA_KMSG=$work/log WALLVIEW_USERDATA_KMSG=$work/log
for script in "$overlay"/etc/init.d/S05wallview-data "$overlay"/etc/init.d/S08wallview-userdata; do
	(
		. "$script"
		status=0
		while [ "$status" -le 255 ]; do
			preen_status "$status"
			result=$?
			case $status in
			0 | 1) expected=0 ;;
			2 | 3) expected=1 ;;
			*) expected=2 ;;
			esac
			[ "$result" = "$expected" ] || { echo "$script: status $status gave $result"; exit 1; }
			status=$((status + 1))
		done
	) || exit 1
done

. "$WALLVIEW_STORAGE_LIB"
SYS_CLASS=$work/sys
part=$SYS_CLASS/mmcblk0p5
mkdir -p "$part" "$SYS_CLASS/mmcblk0/device"
touch "$part/partition"
printf 'DEVNAME=mmcblk0p5\nPARTNAME=cache\n' > "$part/uevent"
echo 573440 > "$part/start"
echo 786432 > "$part/size"
echo MMC > "$SYS_CLASS/mmcblk0/device/type"
[ "$(partition_device cache 573440 786432)" = /dev/mmcblk0p5 ] || exit 1
partition_device cache 573441 786432 && exit 1
partition_device cache 573440 786433 && exit 1
echo SD > "$SYS_CLASS/mmcblk0/device/type"
partition_device cache 573440 786432 && exit 1
echo MMC > "$SYS_CLASS/mmcblk0/device/type"
for bad in mmcblk0p4 mmcblk0p6; do
	mkdir "$SYS_CLASS/$bad"
	touch "$SYS_CLASS/$bad/partition"
	mkdir "$SYS_CLASS/$bad/uevent"
	partition_device cache 573440 786432 2>/dev/null && exit 1
	rm -rf "$SYS_CLASS/$bad"
done
cp -R "$part" "$SYS_CLASS/mmcblk0p6"
partition_device cache 573440 786432 && exit 1

RUN=$work
timeout() { shift; "$@"; }
for LABEL in wallview-data wallview-user; do
	LABEL_HEX=$(printf '%s' "$LABEL" | od -An -tx1 | tr -d ' \n')
	image=$work/$LABEL.img
	env mke2fs -q -F -t ext4 -b 4096 -L "$LABEL" "$image" 16384 || exit 1
	identify_volume "$image" 67108864 || exit 1
	identify_volume "$image" 134217728 && exit 1
	(od() { printf 53; }; identify_volume "$image" 67108864; [ "$?" = 2 ]) || exit 1
	(od() { return 1; }; identify_volume "$image" 67108864; [ "$?" = 2 ]) || exit 1
	dd if=/dev/zero of="$image" bs=1024 seek=1 count=1 conv=notrunc 2>/dev/null || exit 1
	identify_volume "$image" 67108864 && exit 1
	for status in 8 4 124; do
		(
			case $LABEL in
			wallview-data) script=$overlay/etc/init.d/S05wallview-data ;;
			wallview-user) script=$overlay/etc/init.d/S08wallview-userdata ;;
			esac
			. "$script"
			attach() { LOOP=$image; }
			area_extent_ok() { return 0; }
			device_bytes() { echo 67108864; }
			mountpoint() { return 1; }
			unmounted() { return 0; }
			DEVICE=$image
			MOUNT=$work
			timeout() {
				shift
				case $1 in
				dd) "$@" ;;
				*) echo "$*" >> "$work/unsafe"; return "$status" ;;
				esac
			}
			bounded() { echo "$*" >> "$work/unsafe"; return "$status"; }
			case $LABEL in
			wallview-data) start_once ;;
			wallview-user) check_userdata ;;
			esac && exit 1
			[ ! -e "$work/unsafe" ]
		) || exit 1
	done
done
echo "Storage policy passed"
