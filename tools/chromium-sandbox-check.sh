#!/bin/bash
set -euo pipefail

ROOT=$(realpath "${1:?usage: chromium-sandbox-check.sh <chromium tree>}")
KIOSK_ID=1100
TIMEOUT=90

[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
BUSYBOX=$(command -v busybox) || { echo "needs a static busybox on the host (busybox-static)" >&2; exit 2; }
file -L "$BUSYBOX" | grep -q "statically linked" || { echo "$BUSYBOX is not statically linked" >&2; exit 2; }

log=$(mktemp)
ns_pid=
cleanup() {
	if [ -n "$ns_pid" ]; then
		kill -KILL "$ns_pid" 2>/dev/null || true
		wait "$ns_pid" 2>/dev/null || true
	fi
	rm -f "$log"
}
trap cleanup EXIT

unshare --mount --pid --fork --kill-child bash -s "$ROOT" "$KIOSK_ID" "$BUSYBOX" <<'EOF' > "$log" 2>&1 &
set -euo pipefail
root=$1
uid=$2
busybox=$3
mount --make-rprivate /
mount --bind "$root" "$root"
mount -t proc proc "$root/proc"
mount -t tmpfs -o mode=0755,size=1m dev "$root/dev"
for node in null zero random urandom; do
	touch "$root/dev/$node"
	mount --bind "/dev/$node" "$root/dev/$node"
done
ln -s /proc/self/fd "$root/dev/fd"
mkdir -m 1777 "$root/dev/shm"
mount -t tmpfs -o mode=1777,size=512m shm "$root/dev/shm"
mount --bind /sys "$root/sys"
mount -o remount,bind,ro "$root/sys"
mount -t tmpfs -o mode=1777,size=256m tmp "$root/tmp"
mkdir -m 0700 "$root/tmp/.check"
cp "$busybox" "$root/tmp/.check/busybox"
cd "$root"
pivot_root . mnt
exec chroot . /bin/sh -c "/tmp/.check/busybox umount -l /mnt && rm -rf /tmp/.check && setpriv --reuid=$uid --regid=$uid --clear-groups --bounding-set=-all --no-new-privs \
	env -i HOME=/tmp PATH=/usr/bin:/bin DBUS_SESSION_BUS_ADDRESS=disabled: \
	/usr/lib/chromium/chromium --headless --no-first-run --disable-gpu --disable-breakpad --user-data-dir=/tmp/profile \
	'data:text/html,<title>sandbox check</title>' & wait"
EOF
ns_pid=$!

descendants() {
	ps -e -o pid=,ppid= | awk -v root="$1" '
		{ parent[$1] = $2 }
		END {
			for (pid in parent) {
				p = pid
				while (p in parent && p != root && p > 1) p = parent[p]
				if (p == root && pid != root) print pid
			}
		}'
}

cmdline() {
	tr '\0' ' ' < "/proc/$1/cmdline" 2>/dev/null || true
}

field() {
	awk -v key="$2:" '$1 == key { print $2 }' "/proc/$1/status" 2>/dev/null || true
}

parent() {
	awk '{ print $4 }' "/proc/$1/stat" 2>/dev/null || true
}

browser=
renderer=
for _ in $(seq "$TIMEOUT"); do
	sleep 1
	kill -0 "$ns_pid" 2>/dev/null || break
	browser=
	renderer=
	for pid in $(descendants "$ns_pid"); do
		case "$(cmdline "$pid")" in
		/usr/lib/chromium/chromium*--type=renderer*)
			[ "$(field "$pid" Seccomp)" = 2 ] && renderer=$pid
			;;
		/usr/lib/chromium/chromium*--type=*) ;;
		/usr/lib/chromium/chromium*)
			case "$(cmdline "$(parent "$pid")")" in
			/usr/lib/chromium/chromium*) ;;
			*) browser=$pid ;;
			esac
			;;
		esac
	done
	[ -n "$browser" ] && [ -n "$renderer" ] && break
done

failures=()
check() {
	if [ "$2" = "$3" ]; then
		echo "ok   $1: $2"
	else
		echo "FAIL $1: $2 (expected $3)"
		failures+=("$1")
	fi
}

if [ -z "$browser" ] || [ -z "$renderer" ]; then
	tail -n 40 "$log"
	for pid in $(descendants "$ns_pid"); do
		echo "process $pid seccomp=$(field "$pid" Seccomp) uid=$(field "$pid" Uid): $(cmdline "$pid" | cut -c1-160)"
	done
	echo "sandbox check failed: no browser, or no renderer with seccomp mode 2, within $TIMEOUT s" >&2
	exit 1
fi
check "browser uid" "$(field "$browser" Uid)" "$KIOSK_ID"
check "browser no_new_privs" "$(field "$browser" NoNewPrivs)" 1
check "browser effective capabilities" "$(field "$browser" CapEff)" 0000000000000000
check "renderer seccomp" "$(field "$renderer" Seccomp)" 2
check "renderer no_new_privs" "$(field "$renderer" NoNewPrivs)" 1
check "renderer effective capabilities" "$(field "$renderer" CapEff)" 0000000000000000
for ns in user pid net; do
	theirs=$(readlink "/proc/$renderer/ns/$ns" 2>/dev/null || true)
	ours=$(readlink "/proc/$browser/ns/$ns" 2>/dev/null || true)
	[ -n "$theirs" ] && [ -n "$ours" ] && [ "$theirs" != "$ours" ] && separate=yes || separate=no
	check "renderer in its own $ns namespace" "$separate" yes
done
root_link=$(readlink "/proc/$renderer/root" 2>/dev/null || true)
[ -n "$root_link" ] && [ "$root_link" != / ] && confined=yes || confined=no
check "renderer root directory is not /" "$confined" yes

if [ ${#failures[@]} -gt 0 ]; then
	tail -n 40 "$log"
	echo "sandbox check failed" >&2
	exit 1
fi
echo "sandbox: on"
