#!/bin/bash
set -euo pipefail

[ $# -eq 3 ] || { echo "usage: add-chromium-tree.sh <rootfs.erofs> <chromium-root tar.zst> <out rootfs.erofs>" >&2; exit 2; }
rootfs=$1
tarball=$2
out=$3

here=$(cd "$(dirname "$0")/.." && pwd)
mount_point=usr/lib/wallview/chromium
: "${SOURCE_DATE_EPOCH:?SOURCE_DATE_EPOCH must be set}"

fail() {
	echo "add-chromium-tree: $*" >&2
	exit 1
}

. "$here/buildroot/board/wallview/chromium/pin"
[[ "$TAR_SHA256" =~ ^[0-9a-f]{64}$ ]] || fail "the pin has no valid TAR_SHA256"

tar_sha256=$(zstd -dc "$tarball" | sha256sum | cut -d' ' -f1)
[ "$tar_sha256" = "$TAR_SHA256" ] || fail "the tarball's tar has sha256 $tar_sha256, the pin wants $TAR_SHA256"

work=$(mktemp -d "${TMPDIR:-/tmp}/add-chromium-tree.XXXXXX")
trap 'sudo rm -rf "$work"' EXIT
root=$work/root

sudo "${FSCK_EROFS:-fsck.erofs}" --extract="$root" --xattrs "$rootfs" > /dev/null
sudo test -d "$root/$mount_point" || fail "the root file system has no /$mount_point"
[ -z "$(sudo find "$root/$mount_point" -mindepth 1 -print -quit)" ] || fail "/$mount_point is not empty in the root file system"

zstd -dc "$tarball" | sudo tar -x --numeric-owner -p --xattrs --xattrs-include='security.capability' -C "$root/$mount_point"
sudo test -f "$root/$mount_point/usr/lib/chromium/chromium" || fail "the tree has no usr/lib/chromium/chromium"
sudo chown 0:0 "$root/$mount_point"
sudo chmod 0755 "$root/$mount_point"

rm -f "$out"
sudo "${MKFS_EROFS:-mkfs.erofs}" -zlz4hc,9 -T"$SOURCE_DATE_EPOCH" "$out" "$root" > /dev/null
sudo chown "$(id -u):$(id -g)" "$out"
sudo "${FSCK_EROFS:-fsck.erofs}" "$out" > /dev/null

echo "rootfs $(($(wc -c < "$rootfs") / 1048576)) MiB + Chromium tree = $(($(wc -c < "$out") / 1048576)) MiB"
