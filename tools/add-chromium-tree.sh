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

command -v getcap > /dev/null || fail "getcap not found (libcap2-bin)"

privileged() {
	(cd "$1" && sudo find . -path "./$mount_point" -prune -o \( -perm /6000 -o -type b -o -type c \) -printf '%M %U %G %p\n' | sort)
	(cd "$1" && sudo getcap -r . | { grep -v "^\./$mount_point/" || true; } | sort)
}

listing() {
	(cd "$1" && sudo find . -path "./$mount_point" -prune -o -type d -printf '%y %m %U %G - %T@ %p\n' -o -printf '%y %m %U %G %s %T@ %p %l\n' | sort)
	(cd "$1" && sudo find . -path "./$mount_point" -prune -o -type f -print0 | sort -z | sudo xargs -0 -r sha256sum)
}

compare() {
	"$1" "$base" > "$work/base.$1"
	"$1" "$check" > "$work/check.$1"
	if ! diff "$work/base.$1" "$work/check.$1" > "$work/$1.diff"; then
		head -10 "$work/$1.diff" >&2
		grep '^>' "$work/$1.diff" | head -10 >&2
		fail "$2 of the root file system differ in the slot image"
	fi
}

sudo mount -t erofs -o loop,ro "$out" "$check" || fail "cannot mount $out"
compare privileged "the setuid, setgid, device and capability entries"
[ -s "$work/base.privileged" ] || fail "the root file system has no setuid file, device node or capability at all; the check would prove nothing"
compare listing "the types, modes, owners, sizes, mtimes, link targets and contents"
if [ -n "$(sudo find "$check/$mount_point" -type f -perm /6000 -print -quit)" ]; then
	fail "the tree in the slot image still has setuid or setgid files"
fi

echo "rootfs $(($(wc -c < "$rootfs") / 1048576)) MiB + Chromium tree = $(($(wc -c < "$out") / 1048576)) MiB; privileged entries kept: $(wc -l < "$work/base.privileged")"
