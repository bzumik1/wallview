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
unshare -m sh -eu -c "
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
setpriv --inh-caps=-sys_time --bounding-set=-sys_time '$AGENT' > '$WORK/agent.log' 2>&1 &
agent=\$!
for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
effective=\$(sed -n 's/^CapEff:[[:space:]]*//p' /proc/\$agent/status)
if [ \$(( 0x\$effective >> 25 & 1 )) -ne 0 ]; then
	echo 'the agent can still set the clock; not testing a skewed time' >&2
	kill \$agent
	exit 1
fi
status=0
AGENT_PID=\$agent AGENT_LOG='$WORK/agent.log' '$PYTHON' '$HERE/time_sync.py' || status=\$?
kill \$agent 2>/dev/null || true
wait \$agent 2>/dev/null || true
exit \$status
"
