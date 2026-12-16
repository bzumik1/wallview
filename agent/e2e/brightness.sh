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
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
printf 'WALLVIEW_VARIANT=dev\n' > '$WORK/os-release'
mount --bind '$WORK/os-release' /etc/os-release
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mount -t tmpfs tmpfs /sys/class
mount -t tmpfs tmpfs /sys/bus
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
printf 'host=127.0.0.1\n' > /data/wallview/mqtt.conf
'$PYTHON' '$HERE/brightness.py' prepare
'$AGENT' > '$WORK/agent.log' 2>&1 &
agent=\$!
for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
status=0
'$PYTHON' '$HERE/brightness.py' run || status=\$?
kill \$agent 2>/dev/null || true
wait \$agent 2>/dev/null || true
[ \$status -eq 0 ] || tail -40 '$WORK/agent.log' >&2
exit \$status
"
