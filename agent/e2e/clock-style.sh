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
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
cp /etc/passwd '$WORK/passwd'
echo 'wallview-ui:x:64990:64990::/nonexistent:/bin/false' >> '$WORK/passwd'
mount --bind '$WORK/passwd' /etc/passwd
cp /etc/group '$WORK/group'
echo 'wallview-ui:x:64990:' >> '$WORK/group'
mount --bind '$WORK/group' /etc/group
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
export STUBS='$WORK' AGENT_LOG='$WORK/agent.log'
status=0
for phase in choose restarted fallback; do
	[ \$phase != fallback ] || printf 'mode=off\\nstyle=roman\\ndelay=45\\n' > /data/wallview/screensaver
	'$AGENT' >> '$WORK/agent.log' 2>&1 &
	agent=\$!
	'$PYTHON' '$HERE/pairing.py'
	for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
	'$PYTHON' '$HERE/clock_style.py' \$phase || status=\$?
	kill \$agent 2>/dev/null || true
	wait \$agent 2>/dev/null || true
	[ \$status -eq 0 ] || break
done
[ \$status -eq 0 ] || tail -40 '$WORK/agent.log' >&2
exit \$status
"
