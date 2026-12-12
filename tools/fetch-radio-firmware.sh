#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
package=$root/buildroot/package/wallview-radio-firmware
dir=${1:-$root/out/radio-firmware}

tag=$(sed -n 's/^WALLVIEW_RADIO_FIRMWARE_VERSION = //p' "$package/wallview-radio-firmware.mk")
[ -n "$tag" ] || { echo "no WALLVIEW_RADIO_FIRMWARE_VERSION in $package" >&2; exit 1; }

sums=$(awk '$1 == "sha256" { print $2 "  " $3 }' "$package/wallview-radio-firmware.hash")
[ -n "$sums" ] || { echo "no sha256 lines in $package/wallview-radio-firmware.hash" >&2; exit 1; }

if command -v sha256sum >/dev/null 2>&1; then
	check() { sha256sum -c --strict -; }
else
	check() { shasum -a 256 -c -; }
fi

mkdir -p "$dir"
dir=$(cd "$dir" && pwd)
cd "$root"
printf '%s\n' "$sums" | while read -r _ file; do
	gh release download "$tag" --repo "${GH_REPO:-bzumik1/wallview}" --pattern "$file" --dir "$dir" --clobber
done
(cd "$dir" && printf '%s\n' "$sums" | check)
