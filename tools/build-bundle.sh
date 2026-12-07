#!/bin/bash
set -euo pipefail

[ $# -eq 6 ] || { echo "usage: build-bundle.sh <boot image> <rootfs.erofs> <version> <variant> <commit> <out dir>" >&2; exit 2; }
boot=$1
rootfs=$2
version=$3
variant=$4
commit=$5
out=$6

: "${RAUC:?RAUC must name the rauc binary}"
: "${SIGNING_CERT:?SIGNING_CERT must name the signing certificate}"
: "${SIGNING_KEY:?SIGNING_KEY must name the signing key}"
: "${KEYRING:?KEYRING must name the certificate that verifies the bundle}"

here=$(cd "$(dirname "$0")/.." && pwd)
compatible=wallview-nspanel-pro-86
boot_area=$((64 * 1024 * 1024))
slot_limit=$((1024 * 1024 * 1024))
bundle_limit=$((768 * 1024 * 1024))
keys=$here/buildroot/board/wallview/keys

fail() {
	echo "build-bundle: $*" >&2
	exit 1
}

version_re='[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)(b[1-9][0-9]*|\.dev(0|[1-9][0-9]*))?'
printf '%s\n' "$version" | grep -Eqx "$version_re" || fail "invalid version '$version'"
case "$variant" in
dev | release) ;;
*) fail "variant must be dev or release, not '$variant'" ;;
esac

file_size() {
	wc -c < "$1" | tr -d ' '
}

[ "$(file_size "$boot")" -le "$boot_area" ] || fail "the boot image is larger than 64 MiB"
[ $((boot_area + $(file_size "$rootfs"))) -le "$slot_limit" ] || fail "the slot image would be larger than 1024 MiB"

min_version=""
if [ "$variant" = release ]; then
	min_version=$(tr -d '[:space:]' < "$here/MIN_VERSION")
	printf '%s\n' "$min_version" | grep -Eqx "$version_re" || fail "invalid MIN_VERSION '$min_version'"
fi

mkdir -p "$out"
work=$(mktemp -d "${TMPDIR:-/tmp}/build-bundle.XXXXXX")
extract=$work/rootfs
trap 'sudo rm -rf "$work"' EXIT

mkdir "$work/content"
cp "$boot" "$work/content/wallview-slot.img"
truncate -s "$boot_area" "$work/content/wallview-slot.img"
cat "$rootfs" >> "$work/content/wallview-slot.img"

{
	cat <<MANIFEST
[update]
compatible=$compatible
version=$version
description=WallView OS $version
build=$commit

[bundle]
format=verity

[image.system]
filename=wallview-slot.img

[meta.wallview]
variant=$variant
commit=$commit
MANIFEST
	[ -z "$min_version" ] || echo "min-version=$min_version"
} > "$work/content/manifest.raucm"

bundle=$out/wallview-$version.raucb
rm -f "$bundle"
"$RAUC" bundle --cert="$SIGNING_CERT" --key="$SIGNING_KEY" --mksquashfs-args="-comp gzip" "$work/content" "$bundle"

bundle_size=$(file_size "$bundle")
[ "$bundle_size" -le "$bundle_limit" ] || fail "the bundle has $((bundle_size / 1048576)) MiB, more than the agent's download limit of 768 MiB"
echo "slot image $(($(file_size "$work/content/wallview-slot.img") / 1048576)) MiB of 1024 MiB, bundle $((bundle_size / 1048576)) MiB of 768 MiB"

"$RAUC" info --keyring="$KEYRING" --output-format=json "$bundle" > "$out/rauc-info.json"
[ "$(jq -r '.version // empty' "$out/rauc-info.json")" = "$version" ] || fail "rauc info reports another version"
[ "$(jq -r '.compatible // empty' "$out/rauc-info.json")" = "$compatible" ] || fail "rauc info reports another compatible"

unsquashfs -cat "$bundle" manifest.raucm > "$out/manifest.raucm"
manifest_value() {
	sed -n "s/^$1=//p" "$out/manifest.raucm" | head -n 1
}
[ "$(manifest_value version)" = "$version" ] || fail "the manifest has another version"
[ "$(manifest_value compatible)" = "$compatible" ] || fail "the manifest has another compatible"
[ "$(manifest_value min-version)" = "$min_version" ] || fail "the manifest has another min-version"
[ "$(manifest_value variant)" = "$variant" ] || fail "the manifest has another variant"
[ "$(manifest_value commit)" = "$commit" ] || fail "the manifest has another commit"

mkdir "$extract"
sudo "${FSCK_EROFS:-fsck.erofs}" --extract="$extract" "$rootfs" > /dev/null
os_release=$extract/usr/lib/os-release
os_value() {
	sed -n "s/^$1=//p" "$os_release" | tr -d '"'
}
[ "$(os_value ID)" = wallview ] || fail "os-release ID is not wallview"
[ "$(os_value VERSION_ID)" = "$version" ] || fail "os-release VERSION_ID is not $version"
[ "$(os_value WALLVIEW_VARIANT)" = "$variant" ] || fail "os-release WALLVIEW_VARIANT is not $variant"
keyring=$extract/etc/rauc/keyring.pem
body_lines() {
	grep -v -e '^-----' "$1" | awk 'length($0) >= 60'
}
body_lines "$keys/dev-root.crt" > "$work/dev-body"
body_lines "$keys/release-root.crt" > "$work/release-body"
[ -s "$work/dev-body" ] && [ -s "$work/release-body" ] || fail "cannot read the root certificates"
grep -qxFf "$work/release-body" "$keyring" || fail "the keyring lacks the release root"
case "$variant" in
release) ! grep -qxFf "$work/dev-body" "$keyring" || fail "the release keyring contains the development root" ;;
dev) grep -qxFf "$work/dev-body" "$keyring" || fail "the development keyring lacks the development root" ;;
esac
sudo rm -rf "$extract"

(cd "$out" && sha256sum "$(basename "$bundle")" > SHA256SUMS)
echo "built $bundle"
