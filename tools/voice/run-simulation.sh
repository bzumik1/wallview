#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
agent=${1:-$here/../../agent/target/debug/wallview-agent}
python=${PYTHON:-python3}
SIM_OUT=$(mktemp -d)
export SIM_OUT
mkdir -p /data/wallview
printf 'version=2\nmode=wake-word\ngain=0\n' > /data/wallview/voice
cc -shared -fPIC -o "$SIM_OUT/pcm.so" "$here/../../agent/e2e/fake-pcm.c" -ldl
PATH="$here/fake-bin:$PATH" FAKE_PCM="$SIM_OUT" LD_PRELOAD="$SIM_OUT/pcm.so" "$agent" > "$SIM_OUT/agent.log" 2>&1 &
agent_pid=$!
trap 'kill "$agent_pid" 2>/dev/null || true' EXIT
sleep 2
"$python" "$here/simulate-home-assistant.py"
"$python" "$here/simulate-media-player.py"
