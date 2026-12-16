#!/bin/sh
set -eu

if [ $# -ne 2 ]; then
	echo "usage: sudo $0 AGENT_BINARY PYTHON_WITH_AIOESPHOMEAPI" >&2
	exit 2
fi
HERE=$(cd "$(dirname "$0")" && pwd)
AGENT=$(realpath "$1")
PYTHON=$2
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

dd if=/dev/zero of="$WORK/data.img" bs=1M count=16 status=none
mkfs.ext4 -q -F "$WORK/data.img"
mkdir -p "$WORK/data" "$WORK/www"
printf 'NAME="WallView OS"\nID=wallview\nVERSION_ID=2026.12.0\nWALLVIEW_VARIANT=dev\n' > "$WORK/os-release"
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mount --bind '$WORK/os-release' /etc/os-release
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
printf 'channel=stable\nsource=http://127.0.0.1:8765/channels\nautomatic=0\n' > /data/wallview/update
mkdir -p '$WORK/www/channels'
'$PYTHON' -m http.server --bind 127.0.0.1 --directory '$WORK/www' 8765 > '$WORK/http.log' 2>&1 &
server=\$!
'$AGENT' > '$WORK/agent.log' 2>&1 &
agent=\$!
'$PYTHON' '$HERE/pairing.py'
for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && nc -z 127.0.0.1 8765 2>/dev/null && break; done
status=0
'$PYTHON' '$HERE/update_check.py' '$WORK/www/channels' || status=\$?
kill \$agent \$server 2>/dev/null || true
wait \$agent \$server 2>/dev/null || true
[ \$status -eq 0 ] || cat '$WORK/agent.log' >&2
exit \$status
"
