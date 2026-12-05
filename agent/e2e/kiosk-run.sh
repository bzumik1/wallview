#!/bin/sh
set -eu

if [ $# -ne 2 ]; then
	echo "usage: sudo $0 KIOSK_BINARY CHROMIUM_TREE" >&2
	exit 2
fi
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
command -v cage >/dev/null || { echo "needs cage (WLR_BACKENDS=headless)" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
KIOSK=$(realpath "$1")
TREE=$(realpath "$2")
POLICIES=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/share/wallview/chromium/policies.json
WORK=$(mktemp -d)
chmod 0755 "$WORK"
RESTRICTION=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
restricted=
if [ -f "$RESTRICTION" ]; then
	restricted=$(cat "$RESTRICTION")
	echo 0 > "$RESTRICTION"
fi
trap 'rm -rf "$WORK"; [ -z "$restricted" ] || echo "$restricted" > "$RESTRICTION"' EXIT

cat > "$WORK/cage" <<EOF
#!/bin/sh
exec $(command -v cage) -- /bin/sh -c 'while kill -0 \$PPID 2>/dev/null; do sleep 1; done'
EOF
chmod 0755 "$WORK/cage"
cc -O2 -shared -fPIC -Wall -Wextra -Werror -o "$WORK/kiosk-preload.so" "$HERE/../../buildroot/board/wallview/kiosk/wallview-kiosk-preload.c"

python3 "$HERE/kiosk_run.py" "$KIOSK" "$TREE" "$POLICIES" "$WORK"
