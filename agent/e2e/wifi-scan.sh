#!/bin/sh
set -eu

if [ $# -ne 2 ]; then
	echo "usage: sudo $0 AGENT_BINARY PYTHON" >&2
	exit 2
fi
HERE=$(cd "$(dirname "$0")" && pwd)
AGENT=$(realpath "$1")
PYTHON=$2
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin" "$WORK/fake"
cat > "$WORK/bin/iw" <<SCRIPT
#!/bin/sh
echo "\$(date +%s.%N) iw \$*" >> '$WORK/fake/calls'
case "\$*" in
"dev wlan0 link")
	if [ -e '$WORK/fake/connected' ]; then
		printf 'Connected to 00:00:5e:00:53:02 (on wlan0)\n\tSSID: HomeNet\n\tsignal: -48 dBm\n'
	else
		echo 'Not connected.'
	fi
	;;
"dev wlan0 scan dump") cat '$WORK/fake/dump' ;;
esac
SCRIPT
cat > "$WORK/bin/ip" <<SCRIPT
#!/bin/sh
echo "\$(date +%s.%N) ip \$*" >> '$WORK/fake/calls'
case "\$*" in
"-4 -o addr show wlan0") [ ! -e '$WORK/fake/connected' ] || echo '3: wlan0    inet 192.0.2.41/24 brd 192.0.2.255 scope global wlan0' ;;
esac
SCRIPT
chmod 755 "$WORK/bin/iw" "$WORK/bin/ip"
: > "$WORK/fake/calls"
dd if=/dev/zero of="$WORK/data.img" bs=1M count=16 status=none
mkfs.ext4 -q -F "$WORK/data.img"
mkdir -p "$WORK/data"
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
PATH='$WORK/bin':\$PATH '$AGENT' > '$WORK/agent.log' 2>&1 &
agent=\$!
for i in \$(seq 1 50); do sleep 0.2; [ -S /run/wallview/ui.sock ] && break; done
status=0
FAKE='$WORK/fake' '$PYTHON' '$HERE/wifi_scan.py' || status=\$?
kill \$agent 2>/dev/null || true
wait \$agent 2>/dev/null || true
exit \$status
"
