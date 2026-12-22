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

cat > "$WORK/fault.c" <<'EOF'
#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

int fsync(int fd) {
    const char *pending = "/data/wallview/update-pending";
    struct stat dir;
    if (fstat(fd, &dir) == 0 && S_ISDIR(dir.st_mode) && access(pending, F_OK) == 0
        && unlink("/run/wallview/fail-pending") == 0
        && rename(pending, "/data/wallview/hidden-pending") == 0 && mkdir(pending, 0700) == 0) {
        errno = EIO;
        return -1;
    }
    return syscall(SYS_fsync, fd);
}
EOF
cc -shared -fPIC -o "$WORK/fault.so" "$WORK/fault.c"

dd if=/dev/zero of="$WORK/data.img" bs=1M count=16 status=none
mkfs.ext4 -q -F "$WORK/data.img"
mkdir -p "$WORK/data" "$WORK/www/channels" "$WORK/state" "$WORK/bin" "$WORK/lib-upper/wallview" "$WORK/lib-work"
printf 'NAME="WallView OS"\nID=wallview\nVERSION_ID=2026.12.0\nWALLVIEW_VARIANT=dev\n' > "$WORK/os-release"
cat > "$WORK/bin/wallview-state" <<EOF
#!/bin/sh
echo "\$*" >> '$WORK/state/state.log'
[ "\$1" = status ] && cat '$WORK/state/status'
EOF
for tool in wallview-boot wallview-log reboot; do
	printf '#!/bin/sh\necho "%s $*" >> %s\n' "$tool" "$WORK/state/calls.log" > "$WORK/bin/$tool"
done
printf '[ ! -e %s ]\n' "$WORK/state/reboot-fails" >> "$WORK/bin/reboot"
printf '#!/bin/sh\necho "wallview-ab $*" >> %s\n[ ! -e %s ]\n' "$WORK/state/calls.log" "$WORK/state/ab-fails" > "$WORK/lib-upper/wallview/wallview-ab"
chmod +x "$WORK/bin/"* "$WORK/lib-upper/wallview/wallview-ab"
cat > "$WORK/bus.conf" <<EOF
<busconfig>
  <type>system</type>
  <listen>unix:path=$WORK/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
    <allow send_type="method_call"/>
    <allow send_type="signal"/>
    <allow send_type="method_return"/>
    <allow send_type="error"/>
    <allow receive_type="method_call"/>
    <allow receive_type="signal"/>
    <allow receive_type="method_return"/>
    <allow receive_type="error"/>
  </policy>
</busconfig>
EOF
unshare -mn sh -eu -c "
ip link set lo up
mount --make-rprivate /
mount -o loop '$WORK/data.img' '$WORK/data'
mount --bind '$WORK/data' /data
mount -t tmpfs tmpfs /run
mount --bind '$WORK/os-release' /etc/os-release
cat /proc/sys/kernel/random/boot_id > '$WORK/boot-id'
mount --bind '$WORK/boot-id' /proc/sys/kernel/random/boot_id
mount -t overlay overlay -o 'lowerdir=/usr/lib,upperdir=$WORK/lib-upper,workdir=$WORK/lib-work' /usr/lib
mkdir -p /data/wallview /run/wallview
touch /run/wallview/storage-ready
printf 'channel=stable\nsource=http://127.0.0.1:8765/channels\nautomatic=0\n' > /data/wallview/update
export DBUS_SYSTEM_BUS_ADDRESS='unix:path=$WORK/bus'
dbus-daemon --config-file='$WORK/bus.conf' --nofork > '$WORK/bus.log' 2>&1 &
bus=\$!
for i in \$(seq 1 50); do [ -S '$WORK/bus' ] && break; sleep 0.1; done
/usr/bin/python3 '$HERE/rauc_stub.py' '$WORK/state' > '$WORK/rauc.log' 2>&1 &
rauc=\$!
'$PYTHON' -m http.server --bind 127.0.0.1 --directory '$WORK/www' 8765 > '$WORK/http.log' 2>&1 &
server=\$!
for i in \$(seq 1 50); do sleep 0.2; nc -z 127.0.0.1 8765 2>/dev/null && break; done
status=0
PATH='$WORK/bin':\$PATH '$PYTHON' '$HERE/update_install.py' '$AGENT' '$WORK' || status=\$?
kill \$server \$rauc \$bus 2>/dev/null || true
wait \$server \$rauc \$bus 2>/dev/null || true
[ \$status -eq 0 ] || cat '$WORK/agent.log' '$WORK/rauc.log' >&2
exit \$status
"
