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

cat > "$WORK/shift.c" <<'EOF'
#define _GNU_SOURCE
#include <dlfcn.h>
#include <time.h>

int clock_gettime(clockid_t clock, struct timespec *time)
{
	static int (*real)(clockid_t, struct timespec *);
	if (!real)
		real = (int (*)(clockid_t, struct timespec *))dlsym(RTLD_NEXT, "clock_gettime");
	int result = real(clock, time);
	if (result == 0 && (clock == CLOCK_REALTIME || clock == CLOCK_REALTIME_COARSE))
		time->tv_sec -= 10L * 365 * 86400;
	return result;
}
EOF
cc -shared -fPIC -o "$WORK/shift.so" "$WORK/shift.c" -ldl

dd if=/dev/zero of="$WORK/data.img" bs=1M count=16 status=none
mkfs.ext4 -q -F "$WORK/data.img"
mkdir -p "$WORK/data"
unshare -m -n sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mkdir -p /data/wallview/log /run/wallview/events /run/wallview/log
touch /run/wallview/storage-ready
start_agent() {
	LD_PRELOAD='$WORK/shift.so' '$AGENT' >> '$WORK/agent.log' 2>&1 &
	agent=\$!
	'$PYTHON' '$HERE/pairing.py'
	for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
}
stop_agent() {
	kill \$agent 2>/dev/null || true
	wait \$agent 2>/dev/null || true
}
status=0
'$PYTHON' '$HERE/logging_actions.py' prepare
start_agent
'$PYTHON' '$HERE/logging_actions.py' keyed || status=\$?
stop_agent
'$PYTHON' '$HERE/logging_actions.py' unkey
start_agent
'$PYTHON' '$HERE/logging_actions.py' unkeyed || status=\$?
stop_agent
exit \$status
"
