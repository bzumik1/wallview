#!/bin/bash
set -euo pipefail

ROOT=$(realpath "${1:?usage: chromium-sandbox-check.sh <chromium tree>}")
KIOSK_ID=1100

[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }

unshare --mount --pid --fork --kill-child bash -s "$ROOT" "$KIOSK_ID" <<'EOF' > /tmp/chromium-sandbox.html
set -euo pipefail
root=$1
uid=$2
mount --make-rprivate /
mount --bind "$root" "$root"
mount -t proc proc "$root/proc"
mount -t tmpfs -o mode=0755,size=1m dev "$root/dev"
for node in null zero random urandom; do
	touch "$root/dev/$node"
	mount --bind "/dev/$node" "$root/dev/$node"
done
ln -s /proc/self/fd "$root/dev/fd"
mkdir -m 1777 "$root/dev/shm"
mount -t tmpfs -o mode=1777,size=512m shm "$root/dev/shm"
mount --bind /sys "$root/sys"
mount -o remount,bind,ro "$root/sys"
mount -t tmpfs -o mode=1777,size=256m tmp "$root/tmp"
cd "$root"
pivot_root . mnt
exec chroot . /bin/sh -c "umount -l /mnt && exec setpriv --reuid=$uid --regid=$uid --clear-groups --bounding-set=-all --no-new-privs \
	env -i HOME=/tmp PATH=/usr/bin:/bin DBUS_SESSION_BUS_ADDRESS=disabled: \
	/usr/lib/chromium/chromium --headless --no-first-run --disable-gpu --disable-breakpad --user-data-dir=/tmp/profile \
	--virtual-time-budget=5000 --dump-dom chrome://sandbox"
EOF

if grep -q "adequately sandboxed" /tmp/chromium-sandbox.html; then
	echo "sandbox: adequately sandboxed"
else
	sed -e 's/<[^>]*>/ /g' /tmp/chromium-sandbox.html | tr -s ' \n' | head -c 4000
	echo
	echo "sandbox check failed" >&2
	exit 1
fi
