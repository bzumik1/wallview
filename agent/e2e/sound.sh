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

mkdir -p "$WORK/bin"
cc -shared -fPIC -o "$WORK/pcm.so" "$HERE/fake-pcm.c" -ldl
cat > "$WORK/bin/arecord" <<'EOF'
#!/usr/bin/env python3
import math, os, struct, sys, time
work = os.environ["STUBS"]
out = sys.stdout.buffer
n = 0
begin = time.monotonic()
while True:
    try:
        level = float(open(work + "/level").read())
    except (OSError, ValueError):
        level = -75.0
    if os.path.exists(work + "/playing"):
        level = -30.0
    amplitude = 32768 * math.sqrt(2) * 10 ** (level / 20)
    frames = bytearray()
    for _ in range(512):
        sample = int((2075 + amplitude * math.sin(2 * math.pi * 1000 * n / 16000)) * 65536)
        frames += struct.pack("<4i", 0, 0, sample, sample)
        n += 1
    status = os.environ["FAKE_PCM"] + "/capture"
    with open(status + ".new", "w") as file:
        file.write(f"state: RUNNING\nowner_pid: {os.getpid()}\ntrigger_time: {begin}\nhw_ptr: {n}\n")
    os.replace(status + ".new", status)
    try:
        out.write(frames)
        out.flush()
    except BrokenPipeError:
        sys.exit(0)
    time.sleep(max(0, begin + n / 16000 - time.monotonic()))
EOF
cat > "$WORK/bin/aplay" <<'EOF'
#!/usr/bin/env python3
import os, sys, time
work = os.environ["STUBS"]
arguments = sys.argv[1:]
rate = int(arguments[arguments.index("-r") + 1])
channels = int(arguments[arguments.index("-c") + 1])
open(work + "/playing", "w").close()
begin = time.monotonic()
size = len(sys.stdin.buffer.read())
time.sleep(max(0, begin + size / (2 * rate * channels) - time.monotonic()))
with open(work + "/played", "a") as played:
    played.write(f"{size}\n")
os.unlink(work + "/playing")
EOF
printf '#!/bin/sh\nexit 0\n' > "$WORK/bin/amixer"
chmod +x "$WORK/bin/arecord" "$WORK/bin/amixer" "$WORK/bin/aplay"

dd if=/dev/zero of="$WORK/data.img" bs=1M count=16 status=none
mkfs.ext4 -q -F "$WORK/data.img"
mkdir -p "$WORK/data"
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mount -t tmpfs tmpfs /sys/class
mount -t tmpfs tmpfs /sys/bus
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
export STUBS='$WORK' AGENT_LOG='$WORK/agent.log'
status=0
for phase in run restarted; do
	PATH='$WORK/bin':\$PATH FAKE_PCM='$WORK' LD_PRELOAD='$WORK/pcm.so' '$AGENT' >> '$WORK/agent.log' 2>&1 &
	agent=\$!
	for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
	'$PYTHON' '$HERE/sound.py' \$phase || status=\$?
	kill \$agent 2>/dev/null || true
	wait \$agent 2>/dev/null || true
	[ \$status -eq 0 ] || break
done
[ \$status -eq 0 ] || tail -40 '$WORK/agent.log' >&2
exit \$status
"
