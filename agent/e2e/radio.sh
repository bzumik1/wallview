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
mkdir -p "$WORK/data"
status=0
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
'$PYTHON' '$HERE/radio.py' '$AGENT' '$WORK'
" || status=$?
if [ "$status" -ne 0 ]; then
	echo "--- agent log" >&2
	tail -60 "$WORK/agent.log" >&2 || true
fi
exit "$status"
