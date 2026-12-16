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
mkdir -p "$WORK/data" "$WORK/bin"
cat > "$WORK/bin/wallview-state" <<'EOF'
#!/bin/sh
[ "$1" = status ] && cat /run/ab-status
EOF
chmod 755 "$WORK/bin/wallview-state"
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mkdir -p /etc/init.d
mount -t tmpfs tmpfs /etc/init.d
printf '#!/bin/sh\necho \"\$*\" >> /run/s99-calls\nsleep \$(cat /run/s99-sleep 2>/dev/null || echo 0)\nexit \$(cat /run/s99-exit 2>/dev/null || echo 0)\n' > /etc/init.d/S99wallview-kiosk
chmod 755 /etc/init.d/S99wallview-kiosk
echo 'console=ttyS2 root=/dev/mmcblk0p5' > /run/cmdline
mount --bind /run/cmdline /proc/cmdline
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
start_agent() {
	PATH='$WORK/bin':\$PATH '$AGENT' >> '$WORK/agent.log' 2>&1 &
	agent=\$!
	'$PYTHON' '$HERE/pairing.py'
	for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 6053 2>/dev/null && break; done
}
stop_agent() {
	kill \$agent 2>/dev/null || true
	wait \$agent 2>/dev/null || true
}
status=0
start_agent
'$PYTHON' '$HERE/browser_select.py' unkeyed || status=\$?
stop_agent
'$PYTHON' '$HERE/browser_select.py' adopt
start_agent
'$PYTHON' '$HERE/browser_select.py' keyed || status=\$?
stop_agent
start_agent
'$PYTHON' '$HERE/browser_select.py' restarted || status=\$?
stop_agent
[ \$status -eq 0 ] || cat '$WORK/agent.log' >&2
exit \$status
"
