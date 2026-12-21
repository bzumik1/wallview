#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
agent=${1:-$here/../../agent/target/debug/wallview-agent}
python=${PYTHON:-python3}
SIM_OUT=$(mktemp -d)
export SIM_OUT here agent python
trap 'rm -f "$SIM_OUT/data.img"' EXIT
truncate -s 16M "$SIM_OUT/data.img"
mkfs.ext4 -q -F "$SIM_OUT/data.img"
unshare -mn sh -eu <<'SIMULATION'
ip link set lo up
mount --make-rprivate /
mount -o loop "$SIM_OUT/data.img" /data
mount -t tmpfs tmpfs /run
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
export PYTHONPATH="$here/../../agent/e2e"
printf 'version=2\nmode=wake-word\ngain=0\n' > /data/wallview/voice
PATH="$here/fake-bin:$PATH" "$agent" > "$SIM_OUT/agent.log" 2>&1 &
agent_pid=$!
trap 'kill "$agent_pid" 2>/dev/null || true' EXIT
sleep 2
"$python" "$here/simulate-home-assistant.py"
"$python" "$here/simulate-media-player.py"
SIMULATION
