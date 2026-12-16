#!/bin/sh
set -eu

if [ $# -eq 2 ]; then
	echo "SKIP thread: needs OTBR_AGENT and OT_RCP_SIMULATION, run it by hand with four arguments"
	exit 0
fi
if [ $# -ne 4 ]; then
	echo "usage: sudo $0 AGENT_BINARY OTBR_AGENT OT_RCP_SIMULATION PYTHON_WITH_AIOESPHOMEAPI" >&2
	exit 2
fi
HERE=$(cd "$(dirname "$0")" && pwd)
OTBR=$(realpath "$2")
RCP=$(realpath "$3")
PYTHON=$4
SOURCE=$(cd "$HERE/.." && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

BUILD_USER=${SUDO_USER:-root}
BUILD_HOME=$(getent passwd "$BUILD_USER" | cut -d: -f6)
PINS=$("$PYTHON" "$HERE/thread.py" --pins)
sudo -u "$BUILD_USER" env HOME="$BUILD_HOME" PATH="$BUILD_HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="$SOURCE/target/thread-test-pins" \
	WALLVIEW_RADIO_EXTRA_PINS="$PINS" cargo build --locked --features radio-test-pins --bin wallview-agent --manifest-path "$SOURCE/Cargo.toml"
AGENT=$SOURCE/target/thread-test-pins/debug/wallview-agent

dd if=/dev/zero of="$WORK/data.img" bs=1M count=16 status=none
mkfs.ext4 -q -F "$WORK/data.img"
mkdir -p "$WORK/data"
status=0
unshare -mnpf sh -eu -c "
ip link set lo up
ip link add wlan0 type dummy
ip link set wlan0 up
ip addr add 192.0.2.2/24 dev wlan0
mount --make-rprivate /
mount -t sysfs sysfs /sys
mount -t proc proc /proc
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
export DBUS_SYSTEM_BUS_ADDRESS='unix:path=$WORK/operation-bus'
dbus-daemon --session --address=\$DBUS_SYSTEM_BUS_ADDRESS --nofork &
bus=\$!
trap 'kill \$bus 2>/dev/null || true' EXIT
for i in \$(seq 1 50); do [ -S '$WORK/operation-bus' ] && break; sleep 0.1; done
'$PYTHON' '$HERE/thread.py' '$AGENT' '$OTBR' '$RCP' '$WORK'
" || status=$?
if [ "$status" -ne 0 ]; then
	echo "--- agent log" >&2
	tail -80 "$WORK/agent.log" >&2 || true
fi
exit "$status"
