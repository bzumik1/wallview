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
base=$work/base
check=$work/check
root=$work/root
mkdir "$base" "$check" "$root"
cleanup() {
	sudo umount "$base" 2> /dev/null || true
	sudo umount "$check" 2> /dev/null || true
	sudo rm -rf "$work"
}
trap cleanup EXIT

sudo modprobe erofs 2> /dev/null || true
sudo mount -t erofs -o loop,ro "$rootfs" "$base" || fail "cannot mount $rootfs (the host kernel needs EROFS)"
sudo test -d "$base/$mount_point" || fail "the root file system has no /$mount_point"
[ -z "$(sudo find "$base/$mount_point" -mindepth 1 -print -quit)" ] || fail "/$mount_point is not empty in the root file system"

sudo tar -C "$base" --xattrs --xattrs-include='*' --numeric-owner -cf - . |
	sudo tar -C "$root" --xattrs --xattrs-include='*' --numeric-owner -xpf -

zstd -dc "$tarball" | sudo tar -x --numeric-owner -p --xattrs --xattrs-include='security.capability' -C "$root/$mount_point"
sudo test -f "$root/$mount_point/usr/lib/chromium/chromium" || fail "the tree has no usr/lib/chromium/chromium"
devices=$(sudo find "$root/$mount_point" \( -type b -o -type c \) -printf '%P\n')
[ -z "$devices" ] || fail "the tree has device nodes: $devices"
sudo find "$root/$mount_point" -type f -perm /6000 -printf 'cleared setuid/setgid: %P\n' -exec chmod u-s,g-s {} +
sudo chown 0:0 "$root/$mount_point"
sudo chmod 0755 "$root/$mount_point"

rm -f "$out"
sudo "${MKFS_EROFS:-mkfs.erofs}" -zlz4hc,9 -T"$SOURCE_DATE_EPOCH" --preserve-mtime "$out" "$root" > /dev/null
sudo chown "$(id -u):$(id -g)" "$out"
sudo "${FSCK_EROFS:-fsck.erofs}" "$out" > /dev/null

privileged() {
	(cd "$1" && sudo find . -path "./$mount_point" -prune -o \( -perm /6000 -o -type b -o -type c \) -printf '%M %U %G %p\n' | sort)
	(cd "$1" && sudo getcap -r . 2> /dev/null | grep -v "^\./$mount_point/" | sort)
}

sudo mount -t erofs -o loop,ro "$out" "$check" || fail "cannot mount $out"
privileged "$base" > "$work/base.list"
privileged "$check" > "$work/check.list"
diff "$work/base.list" "$work/check.list" > /dev/null || {
	diff "$work/base.list" "$work/check.list" >&2 || true
	fail "setuid, setgid, device or capability entries of the root file system changed"
}
[ -s "$work/base.list" ] || fail "the root file system has no setuid file, device node or capability at all; the check would prove nothing"
if ! sudo diff -r --no-dereference -x chromium "$base" "$check" > "$work/content.diff" 2>&1; then
	head -20 "$work/content.diff" >&2
	fail "the root file system's files differ in the slot image"
fi
if [ -n "$(sudo find "$check/$mount_point" -type f -perm /6000 -print -quit)" ]; then
	fail "the tree in the slot image still has setuid or setgid files"
fi

echo "rootfs $(($(wc -c < "$rootfs") / 1048576)) MiB + Chromium tree = $(($(wc -c < "$out") / 1048576)) MiB; privileged entries kept: $(wc -l < "$work/base.list")"
