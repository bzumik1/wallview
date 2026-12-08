#!/bin/sh

if [ -z "$WALLVIEW_DATA_TEST_NAMESPACE" ]; then
	exec unshare -p -f --mount-proc env WALLVIEW_DATA_TEST_NAMESPACE=1 sh "$0" "$@"
fi

HERE=$(cd "$(dirname "$0")" && pwd)
S05=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S05wallview-data
S99=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S99wallview-kiosk
FAILED=0
CURRENT=
ORIGINAL_PATH=$PATH

fail() {
	echo "FAIL [$CURRENT] $1"
	FAILED=$((FAILED + 1))
}

setup() {
	CURRENT=$1
	WORK=$(mktemp -d)
	export WALLVIEW_DATA_DEVICE=$WORK/area.img
	export WALLVIEW_DATA_OFFSET=0
	export WALLVIEW_DATA_MOUNT=$WORK/mnt
	export WALLVIEW_DATA_RUN=$WORK/run
	export WALLVIEW_DATA_KMSG=$WORK/kmsg
	export WALLVIEW_DATA_RETRY_SECONDS=0
	export WALLVIEW_DATA_SECOND_TRY_SECONDS=0
	export WALLVIEW_DATA_FSCK_SECONDS=60
	mkdir -p "$WORK/mnt" "$WORK/run" "$WORK/bin"
	PATH=$ORIGINAL_PATH
}

teardown() {
	PATH=$ORIGINAL_PATH
	sh "$S05" stop > /dev/null 2>&1
	for loop in $(loops); do losetup -d "$loop" 2>/dev/null; done
	rm -rf "$WORK"
}

loops() {
	for dir in /sys/block/loop*; do
		[ "$(cat "$dir/loop/backing_file" 2>/dev/null)" = "$WORK/area.img" ] && echo "/dev/${dir##*/}"
	done
}

start() {
	sh "$S05" start > "$WORK/out" 2>&1
}

stop() {
	sh "$S05" stop > /dev/null 2>&1
}

random_area() {
	head -c 67108864 /dev/urandom > "$WORK/area.img"
}

new_layout() {
	truncate -s 64M "$WORK/area.img"
	sh "$S05" format --yes-erase-data > /dev/null 2>&1
	stop
	: > "$WORK/kmsg"
}

one_group_layout() {
	truncate -s 64M "$WORK/area.img"
	mke2fs -q -F -t ext4 -b 4096 -L wallview-data "$WORK/area.img"
}

legacy_layout() {
	truncate -s 64M "$WORK/area.img"
	mke2fs -q -F -t ext4 -b 1024 -L wallview-data "$WORK/area.img"
	: > "$WORK/kmsg"
}

fill() {
	start || fail "could not mount to fill"
	mkdir -p "$WORK/mnt/wallview"
	echo key > "$WORK/mnt/wallview/api.key"
	head -c 3000000 /dev/urandom > "$WORK/mnt/wallview/blob"
	sha256sum "$WORK/mnt/wallview/blob" | cut -d' ' -f1 > "$WORK/blob.sha"
	sync
	stop
	: > "$WORK/kmsg"
}

intact() {
	[ "$(cat "$WORK/mnt/wallview/api.key" 2>/dev/null)" = key ] || { fail "api.key lost"; return; }
	[ "$(sha256sum "$WORK/mnt/wallview/blob" | cut -d' ' -f1)" = "$(cat "$WORK/blob.sha")" ] || fail "blob changed"
}

ready() {
	[ -e "$WORK/run/storage-ready" ] && [ ! -e "$WORK/run/storage-failed" ] && mountpoint -q "$WORK/mnt"
}

failed_with() {
	[ "$(cat "$WORK/run/storage-failed" 2>/dev/null)" = "$1" ] && [ ! -e "$WORK/run/storage-ready" ] && ! mountpoint -q "$WORK/mnt"
}

zero_bytes() {
	dd if=/dev/zero of="$WORK/area.img" bs=1 seek="$1" count="$2" conv=notrunc 2>/dev/null
}

garbage_bytes() {
	head -c "$2" /dev/urandom | dd of="$WORK/area.img" bs=1 seek="$1" conv=notrunc 2>/dev/null
}

image_hash() {
	sha256sum "$WORK/area.img" | cut -d' ' -f1
}

stub() {
	printf '#!/bin/sh\n%s\n' "$2" > "$WORK/bin/$1"
	chmod +x "$WORK/bin/$1"
	PATH=$WORK/bin:$ORIGINAL_PATH
}

appears() {
	local tries=0
	until [ -e "$1" ]; do
		[ "$tries" -ge 50 ] && return 1
		sleep 0.1
		tries=$((tries + 1))
	done
}

alive() {
	[ -e "/proc/$1/status" ] && ! grep -qs '^State:[[:space:]]*Z' "/proc/$1/status"
}

clean() {
	! dumpe2fs -h "$WORK/area.img" 2>/dev/null | grep -q needs_recovery &&
		dumpe2fs -h "$WORK/area.img" 2>/dev/null | grep -q '^Filesystem state: *clean$'
}

timed_stop() {
	local began
	began=$(date +%s)
	stop
	TOOK=$(($(date +%s) - began))
}

reap() {
	kill -9 "$@" 2>/dev/null
	wait "$@" 2>/dev/null
}

fake() {
	cp "$(command -v sleep)" "$WORK/bin/$1"
	PATH=$WORK/bin:$ORIGINAL_PATH
}

setup "blank random area is formatted with backup superblocks"
random_area
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
[ "$(dumpe2fs -h "$(loops)" 2>/dev/null | sed -n 's/^Filesystem volume name: *//p')" = wallview-data ] || fail "label missing"
dumpe2fs "$(loops)" 2>/dev/null | grep -q "Backup superblock at 4096" || fail "no backup superblock at 4096"
dumpe2fs "$(loops)" 2>/dev/null | grep -q "Backup superblock at 12288" || fail "no backup superblock at 12288"
[ -e "$WORK/mnt/wallview/storage-reset" ] && fail "a fresh area is not a reset"
[ "$(stat -c %a "$WORK/mnt/wallview")" = 700 ] || fail "wallview is open to other users"
teardown

setup "an existing wallview directory is closed to other users"
new_layout
fill
start || fail "start failed"
chmod 0755 "$WORK/mnt/wallview" || fail "cannot open wallview"
stop
start || fail "start failed"
[ "$(stat -c %a "$WORK/mnt/wallview")" = 700 ] || fail "wallview is open to other users"
intact
teardown

setup "good file system is mounted unchanged"
new_layout
fill
start || fail "start failed"
ready || fail "not ready"
intact
grep -q "formatting\|creating" "$WORK/kmsg" && fail "formatted a good file system: $(cat "$WORK/kmsg")"
[ -e "$WORK/run/storage-repaired" ] && fail "repaired a good file system"
teardown

setup "recorded errors are checked and the data kept"
new_layout
fill
debugfs -w -R "ssv state 3" "$WORK/area.img" > /dev/null 2>&1
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
grep -q "errors recorded" "$WORK/kmsg" || fail "errors not noticed"
teardown

setup "zeroed primary superblock is repaired from a backup"
new_layout
fill
zero_bytes 1024 1024
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
grep -q "backup superblock" "$WORK/run/storage-repaired" 2>/dev/null || fail "repair not recorded"
grep -q "e2fsck -p -b 4096" "$WORK/mnt/wallview/fsck.log" 2>/dev/null || fail "fsck.log missing"
teardown

setup "garbage group descriptors are repaired from a backup, files kept"
new_layout
fill
garbage_bytes 4096 4096
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
grep -q "e2fsck -p with the backup superblock" "$WORK/run/storage-repaired" 2>/dev/null || fail "backup route not recorded"
grep -q "e2fsck -y" "$WORK/kmsg" && fail "e2fsck -y ran"
teardown

setup "legacy 1 KiB layout: zeroed primary is repaired from its backup"
legacy_layout
fill
zero_bytes 1024 1024
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
grep -q "8193:1024" "$WORK/run/storage-repaired" 2>/dev/null || fail "legacy backup not used"
teardown

setup "legacy 1 KiB layout: garbage group descriptors repaired from a backup, files kept"
legacy_layout
fill
garbage_bytes 2048 1024
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
grep -q "e2fsck -y" "$WORK/kmsg" && fail "e2fsck -y ran"
teardown

setup "unreplayed journal with a garbage primary is repaired from a backup"
new_layout
start || fail "could not mount"
mkdir -p "$WORK/mnt/wallview"
echo key > "$WORK/mnt/wallview/api.key"
head -c 3000000 /dev/urandom > "$WORK/mnt/wallview/blob"
sha256sum "$WORK/mnt/wallview/blob" | cut -d' ' -f1 > "$WORK/blob.sha"
sync
cp "$WORK/area.img" "$WORK/crashed.img"
stop
mv "$WORK/crashed.img" "$WORK/area.img"
dumpe2fs -h "$WORK/area.img" 2>/dev/null | grep -q needs_recovery || fail "no journal to replay in the copy"
garbage_bytes 1024 1024
: > "$WORK/kmsg"
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
teardown

setup "half-finished mke2fs (primary zapped, backups intact) takes the backup path"
new_layout
fill
zero_bytes 0 65536
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
intact
teardown

setup "all three superblocks zeroed counts as blank"
new_layout
zero_bytes 1024 1024
zero_bytes 16777216 1024
zero_bytes 50331648 1024
start || fail "start failed"
ready || fail "not ready"
grep -q "no file system found" "$WORK/kmsg" || fail "not treated as blank"
teardown

setup "one-group layout with a broken superblock checksum is reset after two attempts"
one_group_layout
mkdir -p "$WORK/mnt"
mount -o loop "$WORK/area.img" "$WORK/mnt" && echo key > "$WORK/mnt/old" && umount "$WORK/mnt"
garbage_bytes 1068 4
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
grep -q "unrecoverable twice" "$WORK/kmsg" || fail "no second attempt before the reset"
grep -q "^reason=unrecoverable" "$WORK/mnt/wallview/storage-reset" 2>/dev/null || fail "storage-reset missing"
grep -q "^boot_id=" "$WORK/mnt/wallview/storage-reset" 2>/dev/null || fail "boot id missing"
teardown

setup "short device (read error) fails without writing"
new_layout
fill
truncate -s 32M "$WORK/area.img"
before=$(image_hash)
start && fail "start succeeded on a short device"
failed_with read || fail "expected storage-failed read, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
teardown

setup "e2fsck timeout fails without formatting"
new_layout
fill
zero_bytes 1024 1024
before=$(image_hash)
stub e2fsck "sleep 30"
export WALLVIEW_DATA_FSCK_SECONDS=1
start && fail "start succeeded with a hanging e2fsck"
failed_with fsck || fail "expected storage-failed fsck, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
teardown

setup "mount failing even after a backup repair fails without formatting"
new_layout
fill
before=$(image_hash)
stub mount "exit 32"
start && fail "start succeeded without a mount"
failed_with mount || fail "expected storage-failed mount, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
teardown

setup "second start does not attach or check again"
new_layout
fill
start || fail "first start failed"
: > "$WORK/kmsg"
start || fail "second start failed"
grep -q "e2fsck" "$WORK/kmsg" && fail "checked again"
[ "$(loops | wc -l)" = 1 ] || fail "more than one loop device"
ready || fail "not ready"
intact
teardown

setup "format refuses while mounted"
new_layout
fill
start || fail "start failed"
sh "$S05" format --yes-erase-data > /dev/null 2>&1 && fail "format ran while mounted"
intact
teardown

setup "stop with no users unmounts clean and signals nothing"
new_layout
fill
start || fail "start failed"
stop
mountpoint -q "$WORK/mnt" && fail "still mounted"
clean || fail "file system not clean"
grep -q "stopped\|killed\|busy" "$WORK/kmsg" && fail "signalled without users: $(cat "$WORK/kmsg")"
teardown

setup "stop ends a writer that still holds /data, the file system is clean"
new_layout
start || fail "start failed"
sh -c 'exec 3>> "$1"; echo x >&3; exec sleep 60' writer "$WORK/mnt/held" &
writer=$!
appears "$WORK/mnt/held" || fail "writer did not open its file"
timed_stop
mountpoint -q "$WORK/mnt" && fail "still mounted"
alive "$writer" && fail "writer still runs"
clean || fail "file system not clean"
grep -q "stopped the processes" "$WORK/kmsg" || fail "SIGTERM not logged"
grep -q "killed the processes" "$WORK/kmsg" && fail "SIGKILL used for a writer that ends on SIGTERM"
[ "$TOOK" -le 2 ] || fail "stop took $TOOK s"
reap "$writer"
teardown

setup "a writer that ignores SIGTERM is killed within the bound"
new_layout
start || fail "start failed"
sh -c 'trap "" TERM; exec 3>> "$1"; exec sleep 60' writer "$WORK/mnt/held" &
writer=$!
appears "$WORK/mnt/held" || fail "writer did not open its file"
timed_stop
mountpoint -q "$WORK/mnt" && fail "still mounted"
alive "$writer" && fail "writer still runs"
clean || fail "file system not clean"
grep -q "killed the processes" "$WORK/kmsg" || fail "SIGKILL not logged"
[ "$TOOK" -le 4 ] || fail "stop took $TOOK s"
reap "$writer"
teardown

setup "a process whose working directory is in /data is stopped"
new_layout
start || fail "start failed"
(cd "$WORK/mnt" && exec sleep 60) &
inside=$!
sleep 0.2
stop
mountpoint -q "$WORK/mnt" && fail "still mounted"
alive "$inside" && fail "process inside /data still runs"
clean || fail "file system not clean"
reap "$inside"
teardown

setup "stop without a mounted /data signals nobody"
new_layout
(cd "$WORK" && exec sleep 60) &
outside=$!
sleep 0.2
stop
alive "$outside" || fail "a process outside /data was signalled"
reap "$outside"
teardown

setup "an unmount that keeps failing leaves /data read only"
new_layout
start || fail "start failed"
stub umount "exit 1"
timed_stop
PATH=$ORIGINAL_PATH
mountpoint -q "$WORK/mnt" || fail "not mounted any more"
grep " $WORK/mnt " /proc/mounts | grep -q " ro[, ]" || fail "not read only: $(grep " $WORK/mnt " /proc/mounts)"
grep -q "remounted read only" "$WORK/kmsg" || fail "remount not logged"
[ "$TOOK" -le 4 ] || fail "stop took $TOOK s"
teardown

setup "kiosk stop ends the loop and the browser, then /data unmounts without signals"
new_layout
start || fail "start failed"
sed 's|^\. /usr/lib/wallview/log-pipe$|:|' "$S99" > "$WORK/S99wallview-kiosk"
export WALLVIEW_KIOSK_PIDFILE=$WORK/run/kiosk.pid
export WALLVIEW_KIOSK_RUN=$WORK/run/wallview
fake cog
fake WPEWebProcess
sh -c 'while :; do cog 60 3>> "$2" & echo $! > "$3"; wait $!; sleep 0.2; done' S99wallview-kiosk start "$WORK/mnt/cookies" "$WORK/run/cog.pid" &
loop=$!
echo "$loop" > "$WALLVIEW_KIOSK_PIDFILE"
WPEWebProcess 60 3>> "$WORK/mnt/network.db" &
web=$!
sleep 60 &
other=$!
appears "$WORK/mnt/cookies" || fail "fake browser did not open its file"
appears "$WORK/run/cog.pid" || fail "fake loop did not record the browser"
began=$(date +%s)
sh "$WORK/S99wallview-kiosk" stop || fail "kiosk stop needed SIGKILL"
took=$(($(date +%s) - began))
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "loop pidfile left"
alive "$loop" && fail "loop still runs"
alive "$web" && fail "web process still runs"
alive "$(cat "$WORK/run/cog.pid")" && fail "browser still runs"
alive "$other" || fail "an unrelated process was stopped"
[ "$took" -le 2 ] || fail "kiosk stop took $took s"
reap "$loop" "$(cat "$WORK/run/cog.pid")" "$web"
stop
mountpoint -q "$WORK/mnt" && fail "still mounted"
clean || fail "file system not clean"
grep -q "stopped\|killed\|busy" "$WORK/kmsg" && fail "data stop had to signal: $(cat "$WORK/kmsg")"
reap "$other"
unset WALLVIEW_KIOSK_PIDFILE WALLVIEW_KIOSK_RUN
teardown

setup "kiosk stop leaves a process whose pidfile names something else"
new_layout
sed 's|^\. /usr/lib/wallview/log-pipe$|:|' "$S99" > "$WORK/S99wallview-kiosk"
export WALLVIEW_KIOSK_PIDFILE=$WORK/run/kiosk.pid
export WALLVIEW_KIOSK_RUN=$WORK/run/wallview
sleep 60 &
other=$!
echo "$other" > "$WALLVIEW_KIOSK_PIDFILE"
sh "$WORK/S99wallview-kiosk" stop
alive "$other" || fail "a process that is not the loop was stopped"
[ -e "$WALLVIEW_KIOSK_PIDFILE" ] && fail "pidfile left"
reap "$other"
unset WALLVIEW_KIOSK_PIDFILE WALLVIEW_KIOSK_RUN
teardown

if [ "$FAILED" -eq 0 ]; then
	echo "all data tests passed"
else
	echo "$FAILED data test checks failed"
	exit 1
fi
