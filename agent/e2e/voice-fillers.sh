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

cat > "$WORK/pcm.c" <<'EOF'
#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *redirected(const char *path, char *buffer, size_t size)
{
	static const char prefix[] = "/proc/asound/Pro/";
	const char *directory = getenv("FAKE_PCM");
	if (!directory || strncmp(path, prefix, sizeof(prefix) - 1))
		return path;
	snprintf(buffer, size, "%s/%s", directory, path + sizeof(prefix) - 1);
	return buffer;
}

#define REDIRECTED_OPEN(name) \
int name(const char *path, int flags, ...) \
{ \
	static int (*real)(const char *, int, ...); \
	char buffer[4096]; \
	va_list arguments; \
	va_start(arguments, flags); \
	mode_t mode = va_arg(arguments, mode_t); \
	va_end(arguments); \
	if (!real) \
		real = (int (*)(const char *, int, ...))dlsym(RTLD_NEXT, #name); \
	return real(redirected(path, buffer, sizeof(buffer)), flags, mode); \
}

REDIRECTED_OPEN(open)
REDIRECTED_OPEN(open64)

DIR *opendir(const char *path)
{
	static DIR *(*real)(const char *);
	char buffer[4096];
	if (!real)
		real = (DIR *(*)(const char *))dlsym(RTLD_NEXT, "opendir");
	return real(redirected(path, buffer, sizeof(buffer)));
}
EOF
cc -shared -fPIC -o "$WORK/pcm.so" "$WORK/pcm.c" -ldl

mkdir -p "$WORK/bin" "$WORK/played" "$WORK/pcm/pcm0p/sub0"
printf 'state: RUNNING\nowner_pid   : 0\ndelay       : 0\n' > "$WORK/pcm/pcm0p/sub0/status"
printf 'rate: 16000 (16000/1)\n' > "$WORK/pcm/pcm0p/sub0/hw_params"
cat > "$WORK/bin/arecord" <<'EOF'
#!/usr/bin/env python3
import math, struct, sys, time
for _ in range(100):
    print("overrun!!! (at least 1.0 ms long)", file=sys.stderr, flush=True)
out = sys.stdout.buffer
n = 0
begin = time.monotonic()
while True:
    frames = bytearray()
    for _ in range(512):
        sample = int(2075 + 300 * math.sin(2 * math.pi * 440 * n / 16000)) << 16
        frames += struct.pack("<4i", 0, 0, sample, sample)
        n += 1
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
print("underrun!!! (at least 1.0 ms long)", file=sys.stderr, flush=True)
rate = int(sys.argv[sys.argv.index("-r") + 1])
name = f"{os.environ['STUBS']}/played/{time.time_ns()}"
offset = 0
due = time.monotonic()
with open(f"{name}.raw", "wb") as played, open(f"{name}.times", "w") as times:
    while chunk := os.read(0, 320):
        times.write(f"{time.monotonic_ns()} {offset}\n")
        times.flush()
        played.write(chunk)
        played.flush()
        offset += len(chunk)
        due = max(due, time.monotonic() - 0.5) + len(chunk) / (2 * rate)
        time.sleep(max(0, due - time.monotonic()))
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
cp /etc/passwd '$WORK/passwd'
echo 'wallview-ui:x:64990:64990::/nonexistent:/bin/false' >> '$WORK/passwd'
mount --bind '$WORK/passwd' /etc/passwd
cp /etc/group '$WORK/group'
echo 'wallview-ui:x:64990:' >> '$WORK/group'
mount --bind '$WORK/group' /etc/group
mkdir -p /data/wallview /run/wallview/voice-test /sys/class/backlight/backlight
printf '833\n' > /sys/class/backlight/backlight/brightness
printf '1666\n' > /sys/class/backlight/backlight/max_brightness
printf '0\n' > /sys/class/backlight/backlight/bl_power
printf 'linear\n' > /sys/class/backlight/backlight/scale
touch /run/wallview/storage-ready
printf 'version=2\nmode=button\ngain=0\nwake-sound=off\nspeaker-tuning=off\nfollow-up=on\n' > /data/wallview/voice
'$PYTHON' -c 'import base64, os; print(base64.b64encode(os.urandom(32)).decode())' > /data/wallview/api.key
chmod 600 /data/wallview/api.key
export STUBS='$WORK'
export MEASURE='${MEASURE:-}'
status=0
for phase in ${PHASES:-pushed restarted events gate wake stop conversation sleep_return unkeyed}; do
	case \$phase in conversation | sleep_return) printf 'version=2\nmode=button\ngain=0\nwake-sound=off\nspeaker-tuning=off\nfollow-up=on\n' > /data/wallview/voice ;; esac
	[ \$phase != unkeyed ] || rm /data/wallview/api.key
	PATH='$WORK/bin':\$PATH FAKE_PCM='$WORK/pcm' LD_PRELOAD='$WORK/pcm.so' '$AGENT' >> '$WORK/agent.log' 2>&1 &
	agent=\$!
	for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
	'$PYTHON' '$HERE/voice_fillers.py' \$phase || status=\$?
	[ \$phase != sleep_return ] || rm -f /data/wallview/screensaver
	kill \$agent 2>/dev/null || true
	wait \$agent 2>/dev/null || true
	[ \$status -eq 0 ] || break
done
[ \$status -eq 0 ] || tail -60 '$WORK/agent.log' >&2
exit \$status
"
