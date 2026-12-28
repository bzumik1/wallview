#!/bin/bash
set -euo pipefail
unset CDPATH
export LC_ALL=C

fail() { echo "collect-buildroot-sources: $*" >&2; exit 1; }

case "${1:-}" in
	initramfs) image=rootfs.tar; marker=BR2_INIT_NONE ;;
	rootfs) image=rootfs.erofs; marker=BR2_TARGET_ROOTFS_EROFS ;;
	*) image= ;;
esac
[ "$#" -eq 3 ] && [ -n "$image" ] || fail "usage: $0 initramfs|rootfs BUILDROOT OUTPUT"
repo=$(cd "$(dirname "$0")/.." && pwd -P)
br=$(cd -- "$2" && pwd -P)
out=$(cd -- "$3" && pwd -P)
record=$out/$1-sources
[[ $out =~ ^[a-zA-Z0-9_./+-]+$ ]] || fail "unsupported Buildroot output path"
[ ! -e "$record" ] && [ ! -L "$record" ] || fail "$record already exists"
[ "$(git -C "$br" rev-parse --show-toplevel)" = "$br" ] || fail "expected a Buildroot checkout"
[ -s "$out/images/$image" ] || fail "missing $out/images/$image"
grep -Fxq "$marker=y" "$out/.config" || fail "expected a $1 build"
radio=$(grep -E '^(# )?BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE[ =]' "$out/.config") ||
	fail "missing radio firmware setting"
[ "$radio" = '# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set' ] ||
	fail "expected a build without radio firmware"
busybox=("$out"/build/busybox-*/.config)
[ "${#busybox[@]}" = 1 ] && [ -s "${busybox[0]}" ] || fail "expected one BusyBox configuration"

work=$(mktemp -d "$out/.sources.XXXXXX")
trap 'rm -rf "$work"' EXIT
legal=$work/legal-info
git -C "$repo" rev-parse HEAD > "$work/wallview.commit"
git -C "$br" rev-parse HEAD > "$work/buildroot.commit"
cp "${busybox[0]}" "$work/busybox.config"
cp "$out/.config" "$work/config.before"
(cd "$out/images" && sha256sum "$image") > "$work/image.sha256"

make -j1 -C "$br" "O=$out" "BR2_EXTERNAL=$repo/buildroot" "LEGAL_INFO_DIR=$legal" legal-info
cmp "$work/config.before" "$out/.config"
cmp "$work/config.before" "$legal/buildroot.config"
cmp "$work/busybox.config" "${busybox[0]}"
rm "$work/config.before"
(cd "$out/images" && sha256sum -c "$work/image.sha256")

(
	cd "$legal"
	find . \( ! -type f ! -type d \) -o -iname '*.gbl' > "$work/unexpected"
	[ ! -s "$work/unexpected" ] || fail "unexpected file in legal-info"
	[ -s README ] || fail "missing Buildroot report"
	for prefix in '' host-; do
		manifest=${prefix}manifest.csv
		[ "$(wc -l < "$manifest")" -gt 1 ] || fail "empty $manifest"
		for dir in "${prefix}sources" "${prefix}licenses"; do
			find "$dir" -type f -size +0c -print -quit | grep -q . || fail "empty $dir"
		done
	done
	find . -type f ! -path ./legal-info.sha256 -exec sha256sum {} + |
		sed 's|  \./|  |' | sort -k2 > "$work/actual"
	cmp legal-info.sha256 "$work/actual"
	pins=$repo/buildroot/package/wallview-radio-firmware/wallview-radio-firmware.hash
	awk 'NR == FNR { if ($1 == "sha256") pin[$2] = 1; next }
		$1 in pin { found = 1 }
		END { exit (!length(pin) || found) }' "$pins" "$work/actual" ||
		fail "unexpected radio firmware or missing pins"
)
rm "$work/actual" "$work/unexpected"
(cd "$work" && sha256sum ./*.commit busybox.config image.sha256 legal-info/legal-info.sha256 > SHA256SUMS)
mv "$work" "$record"
echo "Collected $record for review. Resolve the warnings in legal-info/README before distribution."
