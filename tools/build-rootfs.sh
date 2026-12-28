#!/bin/bash
set -euo pipefail
unset CDPATH

usage() {
	echo "usage: build-rootfs.sh [--without-radio-firmware] BUILDROOT NEW_OUTPUT" >&2
	echo "Build images/rootfs.erofs on arm64 Linux. Use a new output directory for each build." >&2
	echo "The default needs the two radio images from tools/fetch-radio-firmware.sh." >&2
	echo "Use --without-radio-firmware for a local build without either image." >&2
	exit 2
}

without_radio=0
if [ "${1:-}" = --without-radio-firmware ]; then
	without_radio=1
	shift
fi
[ "$#" -eq 2 ] && [[ $1 != -* && $2 != -* ]] && [ -f "$1/Makefile" ] || usage

external=$(cd "$(dirname "$0")/../buildroot" && pwd)
mkdir -- "$2"
out=$(cd -- "$2" && pwd -P)
br=(make -C "$1" "O=$out" "BR2_EXTERNAL=$external")
if [ "$without_radio" = 0 ]; then
	"${br[@]}" wallview_defconfig
	exec "${br[@]}"
fi

symbol=BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE
config=$out/wallview-no-radio_defconfig
sed "s/^$symbol=y$/# $symbol is not set/" "$external/configs/wallview_defconfig" > "$config"
"${br[@]}" defconfig "BR2_DEFCONFIG=$config"
grep -qxF "# $symbol is not set" "$out/.config" || {
	echo "build-rootfs: the resolved configuration must disable $symbol" >&2
	exit 1
}
"${br[@]}"

work=$(mktemp -d "$out/check.XXXXXX")
trap 'rm -rf "$work"' EXIT
pins=$external/package/wallview-radio-firmware/wallview-radio-firmware.hash
awk '$1 == "sha256" { if (length($2) != 64 || $2 ~ /[^0-9a-f]/) exit 1; print $2 }' "$pins" > "$work/hashes"
[ -s "$work/hashes" ] || { echo "build-rootfs: missing radio hashes in $pins" >&2; exit 1; }

check_tree() (
	cd "$1"
	find . \( -iname '*.gbl' -o -path './usr/share/wallview/radio' \) -print > "$work/unexpected"
	find . -type f -exec sha256sum {} + |
		awk 'NR == FNR { pin[$1] = 1; next }
			{ sub(/^\\/, "", $1) }
			$1 in pin' "$work/hashes" - >> "$work/unexpected"
	if [ -s "$work/unexpected" ]; then
		echo "build-rootfs: unexpected radio firmware in $1" >&2
		cat "$work/unexpected" >&2
		exit 1
	fi
)

check_tree "$out/target"
"$out/host/bin/fsck.erofs" --extract="$work/image" "$out/images/rootfs.erofs"
chmod -R u+rwX "$work/image"
check_tree "$work/image"
