#!/bin/sh

if [ -z "$WALLVIEW_DATA_TEST_NAMESPACE" ]; then
	exec unshare -p -f --mount-proc env WALLVIEW_DATA_TEST_NAMESPACE=1 sh "$0" "$@"
fi

HERE=$(cd "$(dirname "$0")" && pwd)
export WALLVIEW_STORAGE_LIB=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/lib/wallview/storage
S05=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S05wallview-data
S99=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S99wallview-kiosk
TEST_SHELL=${TEST_SHELL:-sh}
FAILED=0
CURRENT=
if [ -n "$TEST_BUSYBOX" ]; then
	APPLETS=$(mktemp -d)
	for applet in od tr wc dd; do
		ln -s "$(command -v busybox)" "$APPLETS/$applet"
	done
	PATH=$APPLETS:$PATH
fi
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
	export WALLVIEW_DATA_FSCK_SECONDS=60
	mkdir -p "$WORK/mnt" "$WORK/run" "$WORK/bin"
	PATH=$ORIGINAL_PATH
	if ! command -v fsync > /dev/null; then
		stub fsync 'exec sync "$1"'
	fi
}

teardown() {
	PATH=$ORIGINAL_PATH
	$TEST_SHELL "$S05" stop > /dev/null 2>&1
	for loop in $(loops); do losetup -d "$loop" 2>/dev/null; done
	rm -rf "$WORK"
}

loops() {
	for dir in /sys/block/loop*; do
		[ "$(cat "$dir/loop/backing_file" 2>/dev/null)" = "$WORK/area.img" ] && echo "/dev/${dir##*/}"
	done
}

start() {
	$TEST_SHELL "$S05" start > "$WORK/out" 2>&1
}

stop() {
	$TEST_SHELL "$S05" stop > /dev/null 2>&1
}

SUPERBLOCK_OFFSETS="1024 8389632 16777216 25166848 50331648"

junk_area() {
	local offset
	head -c 67108864 /dev/urandom > "$WORK/area.img"
	for offset in $SUPERBLOCK_OFFSETS; do
		zero_bytes $((offset + 56)) 2
	done
}

empty_area() {
	truncate -s 64M "$WORK/area.img"
}

untouched() {
	[ "$(image_hash)" = "$before" ] || fail "image written"
	grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
	[ -e "$WORK/mnt/wallview/storage-reset" ] && fail "reset recorded"
	mountpoint -q "$WORK/mnt" && fail "mounted"
}

new_layout() {
	truncate -s 64M "$WORK/area.img"
	$TEST_SHELL "$S05" format --yes-erase-data > /dev/null 2>&1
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

setup "only explicit provisioning initializes a completely empty area"
empty_area
before=$(image_hash)
start && fail "boot took over empty media"
untouched
$TEST_SHELL "$S05" provision || fail "provision failed"
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
[ "$(dumpe2fs -h "$(loops)" 2>/dev/null | sed -n 's/^Filesystem volume name: *//p')" = wallview-data ] || fail "label missing"
dumpe2fs "$(loops)" 2>/dev/null | grep -q "Backup superblock at 4096" || fail "no backup superblock at 4096"
dumpe2fs "$(loops)" 2>/dev/null | grep -q "Backup superblock at 12288" || fail "no backup superblock at 12288"
[ -e "$WORK/mnt/wallview/storage-reset" ] && fail "a fresh area is not a reset"
[ "$(stat -c %a "$WORK/mnt/wallview")" = 700 ] || fail "wallview is open to other users"
teardown

setup "an area with data but no file system is left untouched"
junk_area
before=$(image_hash)
start && fail "start succeeded"
failed_with unrecognised || fail "expected storage-failed unrecognised, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
untouched
teardown

setup "an area empty except for one byte at its start or its end is left untouched"
for position in 0 512 67108863; do
	empty_area
	printf 'x' | dd of="$WORK/area.img" bs=1 seek="$position" conv=notrunc 2>/dev/null
	before=$(image_hash)
	start && fail "start succeeded with a byte at $position"
	failed_with unrecognised || fail "byte at $position: expected unrecognised, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
	untouched
	$TEST_SHELL "$S05" provision && fail "provisioned nonzero area"
	stop
done
teardown

for broken in "exit 1" "exit 127" "printf 53" "echo zz zz" "exit 0"; do
	setup "decoder failure $broken preserves populated settings"
	new_layout
	fill
	before=$(image_hash)
	stub od "$broken"
	start && fail "accepted broken probe"
	failed_with read || fail "expected read"
	untouched
	teardown
done

setup "a failed full read never authorizes provisioning"
empty_area
before=$(image_hash)
stub sha256sum "exit 1"
$TEST_SHELL "$S05" provision && fail "accepted failed read"
PATH=$ORIGINAL_PATH
untouched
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
grep -q "e2fsck -p" "$WORK/kmsg" || fail "errors not noticed"
teardown

for layout in new_layout legacy_layout; do
	for first in 8 4; do
		setup "$layout missing primary with mixed backup results ($first first)"
		$layout
		fill
		zero_bytes 1024 1024
		before=$(image_hash)
		stub e2fsck "if [ -e '$WORK/called' ]; then exit $((12 - first)); fi; touch '$WORK/called'; exit $first"
		start && fail "mounted from stale backup"
		[ ! -e "$WORK/called" ] || fail "attempted backup recovery"
		untouched
		teardown
	done
done

setup "all superblocks zeroed on populated media"
new_layout
fill
for offset in $SUPERBLOCK_OFFSETS; do zero_bytes "$offset" 1024; done
before=$(image_hash)
start && fail "mounted unidentified area"
$TEST_SHELL "$S05" provision && fail "provisioned damaged media"
untouched
teardown

for status in 2 3; do
	setup "status $status requires a system restart"
	new_layout
	fill
	before=$(image_hash)
	stub e2fsck "exit $status"
	start && fail "mounted before restart"
	failed_with restart || fail "missing restart reason"
	PATH=$ORIGINAL_PATH
	stop
	start && fail "service restart bypassed restart requirement"
	untouched
	teardown
done

setup "one-group layout with a broken superblock checksum that e2fsck cannot open is left untouched"
one_group_layout
garbage_bytes 1068 4
before=$(image_hash)
start && fail "start succeeded"
failed_with fsck || fail "expected storage-failed fsck, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
[ -e "$WORK/mnt/wallview/storage-reset" ] && fail "reset recorded"
teardown

for status in 4 5 6 7 8 12 16 32 64 124 128 137; do
	setup "e2fsck exit $status on a file system without backups formats and zeroes nothing"
	one_group_layout
	garbage_bytes 1068 4
	before=$(image_hash)
	stub e2fsck "exit $status"
	start && fail "start succeeded after e2fsck exit $status"
	failed_with fsck || fail "expected storage-failed fsck, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
	[ "$(image_hash)" = "$before" ] || fail "image written"
	grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
	teardown

	setup "e2fsck exit $status on a mountable file system with errors recorded keeps the data"
	new_layout
	fill
	debugfs -w -R "ssv state 3" "$WORK/area.img" > /dev/null 2>&1
	stub e2fsck "exit $status"
	start && fail "start succeeded after e2fsck exit $status"
	failed_with fsck || fail "expected storage-failed fsck, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
	grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
	rm -f "$WORK/bin/e2fsck"
	if [ "$status" -ge 128 ]; then
		start && fail "reused interrupted volume"
		rmdir "$WORK/run/storage-restart" || fail "interlock missing"
	fi
	start || fail "start with the real e2fsck failed: $(cat "$WORK/out")"
	ready || fail "not ready"
	intact
	teardown
done

setup "a file system with another label is left untouched"
truncate -s 64M "$WORK/area.img"
mke2fs -q -F -t ext4 -b 4096 -L other "$WORK/area.img"
before=$(image_hash)
start && fail "start succeeded"
failed_with foreign || fail "expected storage-failed foreign, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
teardown

setup "superblocks with a destroyed label everywhere are left untouched"
new_layout
fill
for offset in 1024 16777216 50331648; do
	zero_bytes $((offset + 120)) 16
done
before=$(image_hash)
start && fail "start succeeded"
failed_with foreign || fail "expected storage-failed foreign, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
teardown

setup "an empty area that cannot be read to its end is not formatted"
truncate -s 32M "$WORK/area.img"
before=$(image_hash)
start && fail "start succeeded on a short device"
failed_with geometry || fail "expected storage-failed geometry, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
grep -q "creating\|formatting" "$WORK/kmsg" && fail "formatted: $(cat "$WORK/kmsg")"
teardown

setup "the format command still resets a damaged file system on request"
one_group_layout
garbage_bytes 1068 4
$TEST_SHELL "$S05" format --yes-erase-data > /dev/null 2>&1 || fail "format failed"
stop
start || fail "start failed: $(cat "$WORK/out")"
ready || fail "not ready"
teardown

setup "short device (read error) fails without writing"
new_layout
fill
truncate -s 32M "$WORK/area.img"
before=$(image_hash)
start && fail "start succeeded on a short device"
failed_with geometry || fail "expected storage-failed geometry, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
teardown

setup "e2fsck timeout fails without formatting"
new_layout
fill
before=$(image_hash)
stub e2fsck "sleep 30"
export WALLVIEW_DATA_FSCK_SECONDS=1
start && fail "start succeeded with a hanging e2fsck"
failed_with fsck || fail "expected storage-failed fsck, got '$(cat "$WORK/run/storage-failed" 2>/dev/null)'"
[ "$(image_hash)" = "$before" ] || fail "image written"
teardown

setup "mount failing after preen fails without formatting"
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
$TEST_SHELL "$S05" format --yes-erase-data > /dev/null 2>&1 && fail "format ran while mounted"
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
