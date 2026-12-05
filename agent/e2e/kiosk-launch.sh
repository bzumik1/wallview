#!/bin/sh
set -eu

if [ $# -ne 2 ]; then
	echo "usage: sudo $0 KIOSK_BINARY CHROMIUM_TREE" >&2
	exit 2
fi
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
KIOSK=$(realpath "$1")
TREE=$(realpath "$2")
POLICIES=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/share/wallview/chromium/policies.json
WORK=$(mktemp -d)
RESTRICTION=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
restricted=
if [ -f "$RESTRICTION" ]; then
	restricted=$(cat "$RESTRICTION")
	echo 0 > "$RESTRICTION"
fi
trap 'rm -rf "$WORK"; [ -z "$restricted" ] || echo "$restricted" > "$RESTRICTION"' EXIT

install -d -m 0755 "$WORK/userdata/browser"
install -d -m 0700 -o 1100 -g 1100 "$WORK/userdata/browser/chromium"
install -d -m 0755 "$WORK/outside"
printf canary > "$WORK/outside/canary"
printf secret > "$WORK/outside/secret"
chmod 0600 "$WORK/outside/secret"

python3 "$HERE/kiosk_launch.py" "$KIOSK" "$TREE" "$POLICIES" "$WORK"
