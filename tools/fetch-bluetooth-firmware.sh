#!/bin/sh
set -eu

REVISION=80ed75771dee4ab747a5c3a6aaa2352bdccc32a1
KERNEL_ORG=https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain
GITLAB=https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$REVISION

PATCH_PATH=rtl_bt/rtl8723ds_fw.bin
CONFIG_PATH=rtl_bt/rtl8723ds_config.bin
LICENCE_PATH=LICENSES/LICENCE.rtlwifi-firmware.txt
PATCH_SHA256=455f2616f050a377c6410f5d1b2c83737819b4d2a667288913a1fd7a6102f2ed
CONFIG_SHA256=d327455f8bea779c461aab361eaa73fced3e488a6379a01d080fc883e8810213
LICENCE_SHA256=a61351665b4f264f6c631364f85b907d8f8f41f8b369533ef4021765f9f3b62e

root=$(cd "$(dirname "$0")/.." && pwd)
dir=${1:-$root/out/bluetooth-firmware}

fail() {
	echo "fetch-bluetooth-firmware: $*" >&2
	exit 1
}

if command -v sha256sum >/dev/null 2>&1; then
	digest() { sha256sum "$1" | cut -d ' ' -f 1; }
else
	digest() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
fi

fetch() {
	local path=$1 expected=$2 target=$3 url
	if [ -f "$target" ] && [ "$(digest "$target")" = "$expected" ]; then
		return 0
	fi
	for url in "$KERNEL_ORG/$path?id=$REVISION" "$GITLAB/$path"; do
		rm -f "$target.part"
		if curl -sSfL --retry 3 --connect-timeout 20 --max-time 120 -o "$target.part" "$url" && [ "$(digest "$target.part")" = "$expected" ]; then
			mv "$target.part" "$target"
			return 0
		fi
		echo "fetch-bluetooth-firmware: $url is unavailable or has another SHA-256 than $expected" >&2
	done
	rm -f "$target.part"
	fail "cannot fetch $path at $REVISION"
}

mkdir -p "$dir/download"
dir=$(cd "$dir" && pwd)

fetch "$PATCH_PATH" "$PATCH_SHA256" "$dir/download/rtl8723ds_fw.bin"
fetch "$CONFIG_PATH" "$CONFIG_SHA256" "$dir/download/rtl8723ds_config.bin"
fetch "$LICENCE_PATH" "$LICENCE_SHA256" "$dir/download/LICENCE.rtlwifi-firmware.txt"

rm -rf "$dir/firmware"
mkdir -p "$dir/firmware/rtl_bt"
cp "$dir/download/rtl8723ds_fw.bin" "$dir/firmware/rtl_bt/rtl8723ds_fw.bin"
cp "$dir/download/rtl8723ds_config.bin" "$dir/firmware/rtl_bt/rtl8723ds_config.bin"
cp "$dir/download/LICENCE.rtlwifi-firmware.txt" "$dir/firmware/LICENCE.rtlwifi-firmware.txt"
chmod 0644 "$dir/firmware/rtl_bt/rtl8723ds_fw.bin" "$dir/firmware/rtl_bt/rtl8723ds_config.bin" "$dir/firmware/LICENCE.rtlwifi-firmware.txt"

[ "$(digest "$dir/firmware/rtl_bt/rtl8723ds_fw.bin")" = "$PATCH_SHA256" ] || fail "the patch changed while it was copied"
[ "$(digest "$dir/firmware/rtl_bt/rtl8723ds_config.bin")" = "$CONFIG_SHA256" ] || fail "the config changed while it was copied"
[ "$(digest "$dir/firmware/LICENCE.rtlwifi-firmware.txt")" = "$LICENCE_SHA256" ] || fail "the licence changed while it was copied"

echo "$dir/firmware"
