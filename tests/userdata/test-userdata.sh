#!/bin/sh

if [ -z "$WALLVIEW_USERDATA_TEST_NAMESPACE" ]; then
	exec unshare -p -f --mount-proc env WALLVIEW_USERDATA_TEST_NAMESPACE=1 sh "$0" "$@"
fi

HERE=$(cd "$(dirname "$0")" && pwd)
export WALLVIEW_STORAGE_LIB=$HERE/../../buildroot/board/wallview/rootfs-overlay/usr/lib/wallview/storage
S08=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/init.d/S08wallview-userdata
E2FSCK_CONF=$HERE/../../buildroot/board/wallview/rootfs-overlay/etc/e2fsck.conf
FAILED=0
CURRENT=
SHELL_UNDER_TEST=${TEST_SHELL:-sh}
if [ -n "$TEST_BUSYBOX" ]; then
	APPLETS=$(mktemp -d)
	for applet in setsid od dd sleep tr wc stat; do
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
	export WALLVIEW_USERDATA_DEVICE=$WORK/userdata.img
	export WALLVIEW_USERDATA_MOUNT=$WORK/mnt
	export WALLVIEW_USERDATA_RUN=$WORK/run
	export WALLVIEW_USERDATA_KMSG=$WORK/kmsg
	export WALLVIEW_USERDATA_FLAG=$WORK/data/userdata-formatted
	export WALLVIEW_USERDATA_FSCK_SECONDS=60
	export WALLVIEW_USERDATA_FORMAT_SECONDS=60
	export WALLVIEW_USERDATA_BACKGROUND=no
	export WALLVIEW_USERDATA_BOOT_COMPLETE=$WORK/run/boot-complete
	export E2FSCK_CONFIG=$E2FSCK_CONF
	unset WALLVIEW_USERDATA_SYS_BLOCK
	mkdir -p "$WORK/run" "$WORK/data" "$WORK/bin" "$WORK/mnt"
	touch "$WORK/run/storage-ready" "$WORK/run/boot-complete"
	PATH=$ORIGINAL_PATH
}

teardown() {
	PATH=$ORIGINAL_PATH
	$SHELL_UNDER_TEST "$S08" stop > /dev/null 2>&1
	rm -rf "$WORK"
}

start() {
	$SHELL_UNDER_TEST "$S08" start > "$WORK/out" 2>&1
}

stop() {
	$SHELL_UNDER_TEST "$S08" stop > /dev/null 2>&1
}

flag() {
	echo device=test > "$WALLVIEW_USERDATA_FLAG"
}

blank() {
	truncate -s 256M "$WORK/userdata.img"
}

ext4_labelled() {
	blank
	mke2fs -q -F -t ext4 -b 4096 -L "$1" "$WORK/userdata.img"
}

ours() {
	ext4_labelled wallview-user
	mkdir -p "$WORK/fill"
	mount -o loop "$WORK/userdata.img" "$WORK/fill"
	mkdir -p "$WORK/fill/browser"
	echo profile > "$WORK/fill/browser/kept"
	umount "$WORK/fill"
}

zero_primary() {
	dd if=/dev/zero of="$WORK/userdata.img" bs=1024 seek=1 count=1 conv=notrunc 2>/dev/null
}

garbage() {
	head -c 268435456 /dev/urandom > "$WORK/userdata.img"
}

image_hash() {
	sha256sum "$WORK/userdata.img" | cut -d' ' -f1
}

label() {
	dumpe2fs -h "$WORK/userdata.img" 2>/dev/null | sed -n 's/^Filesystem volume name: *//p'
}

ready() {
	[ -e "$WORK/run/userdata-ready" ] && [ ! -e "$WORK/run/userdata-failed" ] && mountpoint -q "$WORK/mnt"
}

failed_with() {
	[ "$(cat "$WORK/run/userdata-failed" 2>/dev/null)" = "$1" ] && [ ! -e "$WORK/run/userdata-ready" ]
}

kept() {
	[ "$(cat "$WORK/mnt/browser/kept" 2>/dev/null)" = profile ]
}

formatted() {
	grep -q "formatting userdata" "$WORK/kmsg" 2>/dev/null
}

mounted_options() {
	grep " $WORK/mnt ext4 " /proc/mounts | cut -d' ' -f4
}

stub() {
	cat > "$WORK/bin/$1"
	chmod +x "$WORK/bin/$1"
	PATH=$WORK/bin:$ORIGINAL_PATH
}

alive() {
	kill -0 "$1" 2>/dev/null && [ "$(cut -d' ' -f3 "/proc/$1/stat" 2>/dev/null)" != Z ]
}

untouched() {
	[ "$(image_hash)" = "$before" ] || fail "image changed"
	formatted && fail "formatted"
	mountpoint -q "$WORK/mnt" && fail "mounted"
	[ -e "$WALLVIEW_USERDATA_FLAG" ] && [ "$flag_before" = no ] && fail "flag written"
}

for flagged in no yes; do
	for kind in foreign garbage blank; do
		setup "$kind partition, flag $flagged: left untouched, nothing is formatted"
		case $kind in
		foreign) ext4_labelled wallview-browser ;;
		garbage) garbage ;;
		blank) blank ;;
		esac
		flag_before=no
		[ "$flagged" = yes ] && { flag; flag_before=yes; }
		before=$(image_hash)
		start
		failed_with foreign || fail "expected foreign, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
		untouched
		teardown
	done
done

setup "foreign file system while /data is not ready is left untouched"
ext4_labelled wallview-browser
rm -f "$WORK/run/storage-ready"
before=$(image_hash)
flag_before=no
start
failed_with foreign || fail "expected foreign, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
untouched
teardown

setup "our label on a file system larger than the partition is not ours"
ours
truncate -s 128M "$WORK/userdata.img"
before=$(image_hash)
flag_before=no
start
failed_with foreign || fail "expected foreign, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
untouched
teardown

setup "our label with another block size is not ours"
blank
mke2fs -q -F -t ext4 -b 1024 -L wallview-user "$WORK/userdata.img"
before=$(image_hash)
flag_before=no
start
failed_with foreign || fail "expected foreign, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
untouched
teardown

setup "format needs the explicit argument and /data"
garbage
before=$(image_hash)
$SHELL_UNDER_TEST "$S08" format > /dev/null 2>&1 && fail "format ran without the argument"
rm -f "$WORK/run/storage-ready"
$SHELL_UNDER_TEST "$S08" format --yes-erase-data > /dev/null 2>&1 && fail "format ran while /data is not ready"
[ "$(image_hash)" = "$before" ] || fail "image changed"
teardown

setup "format on request makes our file system and writes the flag"
garbage
$SHELL_UNDER_TEST "$S08" format --yes-erase-data > "$WORK/out" 2>&1 || fail "format failed: $(cat "$WORK/out")"
formatted || fail "no format reported"
[ "$(label)" = wallview-user ] || fail "label is $(label)"
grep -q "^device=$WORK/userdata.img$" "$WALLVIEW_USERDATA_FLAG" 2>/dev/null || fail "flag not written"
[ "$(stat -c %a "$WORK/mnt")" = 755 ] || fail "mount root mode $(stat -c %a "$WORK/mnt")"
for option in nosuid nodev noexec noatime; do
	mounted_options | tr ',' '\n' | grep -qx "$option" || fail "mounted without $option"
done
echo profile > "$WORK/mnt/kept"
stop
: > "$WORK/kmsg"
start
ready || fail "not ready on the next start"
formatted && fail "formatted again"
[ "$(cat "$WORK/mnt/kept" 2>/dev/null)" = profile ] || fail "data lost on the next start"
teardown

setup "format refuses while mounted"
ours
start
ready || fail "not ready"
$SHELL_UNDER_TEST "$S08" format --yes-erase-data > /dev/null 2>&1 && fail "format ran while mounted"
kept || fail "profile lost"
teardown

setup "our file system without the flag is checked and mounted"
ours
start
ready || fail "not ready"
kept || fail "profile lost"
formatted && fail "formatted"
[ -e "$WALLVIEW_USERDATA_FLAG" ] && fail "flag written"
teardown

setup "our file system mounts while /data is not ready"
ours
rm -f "$WORK/run/storage-ready"
flag
start
ready || fail "not ready"
kept || fail "profile lost"
teardown

setup "our file system without the flag that needs more than e2fsck -p is not repaired"
ours
stub e2fsck <<'EOF'
#!/bin/sh
exit 4
EOF
start
failed_with fsck || fail "expected fsck, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
formatted && fail "formatted"
grep -q -- "e2fsck -y" "$WORK/kmsg" && fail "ran e2fsck -y"
teardown

setup "our file system with the flag and errors recorded is repaired by e2fsck -p"
ours
flag
tune2fs -E force_fsck "$WORK/userdata.img" > /dev/null 2>&1
start
ready || fail "not ready: $(cat "$WORK/kmsg")"
kept || fail "profile lost"
formatted && fail "formatted"
teardown

setup "stale backup and flag do not authorize repair"
ours
flag
zero_primary
before=$(image_hash)
flag_before=yes
start
failed_with foreign || fail "expected foreign"
untouched
teardown

setup "preen failure stops after the primary"
ours
flag
before=$(image_hash)
stub e2fsck <<'EOF'
#!/bin/sh
echo "$*" >> "${WALLVIEW_USERDATA_RUN}/e2fsck-calls"
exit 4
EOF
start
failed_with fsck || fail "expected fsck, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
calls=$(cut -d' ' -f1-3 "$WORK/run/e2fsck-calls" | tr '\n' '|')
[ "$calls" = "-p $WORK/userdata.img|" ] || fail "e2fsck calls: $calls"
[ "$(image_hash)" = "$before" ] || fail "image changed"
formatted && fail "formatted"
teardown

setup "an e2fsck timeout or I/O error never formats"
ours
flag
before=$(image_hash)
stub e2fsck <<'EOF'
#!/bin/sh
echo "Error reading block 12 (Input/output error)"
exit 8
EOF
start
failed_with fsck || fail "expected fsck, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
formatted && fail "formatted"
[ "$(image_hash)" = "$before" ] || fail "image changed"
stub e2fsck <<'EOF'
#!/bin/sh
exit 124
EOF
start
failed_with fsck || fail "exit 124: expected fsck"
formatted && fail "formatted after exit 124"
teardown

for status in 4 5 6 7 8 12 16 32 124 128 137 255; do
	setup "e2fsck exit $status on our file system leaves it untouched"
	ours
	flag
	before=$(image_hash)
	stub e2fsck <<EOF
#!/bin/sh
exit $status
EOF
	start
	failed_with fsck || fail "expected fsck, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
	formatted && fail "formatted"
	[ "$(image_hash)" = "$before" ] || fail "image changed"
	teardown
done

for status in 0 1; do
	setup "e2fsck status $status on an identified volume permits mounting"
	ours
	flag
	stub e2fsck <<EOF
#!/bin/sh
$(command -v e2fsck) "\$@"
exit $status
EOF
	start
	ready || fail "not ready: $(cat "$WORK/kmsg")"
	kept || fail "profile lost"
	teardown
done

for status in 2 3; do
	setup "e2fsck status $status needs a restart: not used, not repaired again in the same boot"
	ours
	flag
	stub e2fsck <<EOF
#!/bin/sh
echo "\$*" >> "\${WALLVIEW_USERDATA_RUN}/e2fsck-calls"
$(command -v e2fsck) "\$@"
exit $status
EOF
	start
	failed_with restart || fail "expected restart, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
	mountpoint -q "$WORK/mnt" && fail "mounted before the restart"
	[ "$(wc -l < "$WORK/run/e2fsck-calls")" = 1 ] || fail "e2fsck ran more than once"
	formatted && fail "formatted"
	PATH=$ORIGINAL_PATH
	stop
	start
	failed_with restart || fail "service restart bypassed restart requirement"
	rmdir "$WORK/run/userdata-restart"
	start
	ready || fail "not ready after the restart: $(cat "$WORK/kmsg")"
	kept || fail "profile lost"
	teardown
done

for broken in "exit 1" "exit 127" "printf 53" "echo zz zz" "exit 0"; do
	setup "a failing od ($broken) never makes a populated file system look foreign or blank"
	ours
	flag
	before=$(image_hash)
	stub od <<EOF
#!/bin/sh
$broken
EOF
	start
	failed_with read || fail "expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
	formatted && fail "formatted"
	[ "$(image_hash)" = "$before" ] || fail "image changed"
	teardown

	setup "a failing od ($broken) never makes a flagged blank partition formattable"
	blank
	flag
	before=$(image_hash)
	stub od <<EOF
#!/bin/sh
$broken
EOF
	start
	failed_with read || fail "expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
	formatted && fail "formatted"
	[ "$(image_hash)" = "$before" ] || fail "image changed"
	teardown
done

setup "a failing tr or wc in the probe is a read failure"
ours
flag
before=$(image_hash)
stub tr <<'EOF'
#!/bin/sh
exit 1
EOF
start
failed_with read || fail "tr: expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
rm -f "$WORK/run/userdata-failed"
rm -f "$WORK/bin/tr"
stub wc <<'EOF'
#!/bin/sh
exit 1
EOF
start
failed_with read || fail "wc: expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
formatted && fail "formatted"
[ "$(image_hash)" = "$before" ] || fail "image changed"
teardown

setup "a dd that writes nothing or too little is a read failure"
ours
flag
before=$(image_hash)
stub dd <<'EOF'
#!/bin/sh
exit 0
EOF
start
failed_with read || fail "empty copy: expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
rm -f "$WORK/run/userdata-failed"
stub dd <<EOF
#!/bin/sh
/bin/dd "\$@"
: > "\${WALLVIEW_USERDATA_RUN}/wallview-user-superblock"
EOF
start
failed_with read || fail "short copy: expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
formatted && fail "formatted"
[ "$(image_hash)" = "$before" ] || fail "image changed"
teardown

setup "the label constant is the label in hex"
[ "$(printf '%s' wallview-user | od -An -tx1 | tr -d ' \n')" = "$(sed -n 's/^LABEL_HEX=//p' "$S08")" ] || fail "LABEL_HEX does not match the label"
teardown

setup "an unreadable device never formats"
flag
start
failed_with read || fail "expected read, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
[ -e "$WORK/userdata.img" ] && fail "device created"
teardown

setup "a failed mke2fs on request is reported and keeps the flag"
garbage
stub mke2fs <<'EOF'
#!/bin/sh
exit 1
EOF
$SHELL_UNDER_TEST "$S08" format --yes-erase-data > "$WORK/out" 2>&1 && fail "format succeeded"
grep -q "format failed (format)" "$WORK/out" || fail "reason not reported: $(cat "$WORK/out")"
[ -e "$WALLVIEW_USERDATA_FLAG" ] || fail "flag missing after a started format"
teardown

setup "partition lookup"
unset WALLVIEW_USERDATA_DEVICE
export WALLVIEW_USERDATA_SYS_BLOCK=$WORK/sys
mkdir -p "$WORK/sys/sda1" "$WORK/sys/mmcblk9p7" "$WORK/sys/mmcblk9/device"
mkdir -p "$WORK/sys/mmcblk9p6"
touch "$WORK/sys/mmcblk9p6/partition"
printf 'DEVNAME=mmcblk9p6\nPARTNAME=cache\n' > "$WORK/sys/mmcblk9p6/uevent"
echo 573440 > "$WORK/sys/mmcblk9p6/start"
echo 786432 > "$WORK/sys/mmcblk9p6/size"
touch "$WORK/sys/mmcblk9p7/partition"
echo MMC > "$WORK/sys/mmcblk9/device/type"
echo 7981056 > "$WORK/sys/mmcblk9p7/start"
echo 7288799 > "$WORK/sys/mmcblk9p7/size"
printf 'DEVNAME=sda1\nPARTNAME=userdata\n' > "$WORK/sys/sda1/uevent"
printf 'DEVNAME=mmcblk9p7\nPARTNAME=userdata\n' > "$WORK/sys/mmcblk9p7/uevent"
start
failed_with read || fail "the eMMC partition was not picked: $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
mkdir -p "$WORK/sys/mmcblk8p7"
touch "$WORK/sys/mmcblk8p7/partition"
printf 'DEVNAME=mmcblk8p7\nPARTNAME=userdata\n' > "$WORK/sys/mmcblk8p7/uevent"
start
failed_with partition || fail "two userdata partitions accepted"
rm -rf "$WORK/sys/mmcblk8p7" "$WORK/sys/mmcblk9p7"
start
failed_with partition || fail "a non-eMMC partition accepted"
teardown

setup "a missing mount point is reported and nothing is written"
ext4_labelled wallview-browser
rmdir "$WORK/mnt"
before=$(image_hash)
start
failed_with mountpoint || fail "expected mountpoint, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
[ "$(image_hash)" = "$before" ] || fail "image changed"
[ -e "$WALLVIEW_USERDATA_FLAG" ] && fail "flag written"
teardown

setup "a failed mount after a passing check never repairs further or formats"
ours
flag
stub mount <<'EOF'
#!/bin/sh
exit 32
EOF
start
failed_with mount || fail "expected mount, got $(cat "$WORK/run/userdata-failed" 2>/dev/null)"
formatted && fail "formatted"
grep -q -- "e2fsck -y" "$WORK/kmsg" && fail "ran e2fsck -y after a passing check"
PATH=$ORIGINAL_PATH
mount -o loop "$WORK/userdata.img" "$WORK/mnt"
kept || fail "profile lost"
umount "$WORK/mnt"
teardown

setup "an unverified existing mount cannot become ready"
ours
start
rm -f "$WORK/run/userdata-ready"
start
failed_with mount || fail "accepted unverified mount"
teardown

setup "background check does not block the start and reports ready"
ours
export WALLVIEW_USERDATA_BACKGROUND=yes
began=$(date +%s)
stub e2fsck <<'EOF'
#!/bin/sh
sleep 2
exit 0
EOF
start
[ $(($(date +%s) - began)) -le 1 ] || fail "start waited for the check"
for i in $(seq 10); do
	[ -s "$WORK/run/userdata.pid" ] && break
	sleep 0.1
done
[ -s "$WORK/run/userdata.pid" ] || fail "no pidfile"
for i in $(seq 50); do
	[ -e "$WORK/run/userdata-ready" ] && break
	sleep 0.1
done
ready || fail "not ready after the background check: $(cat "$WORK/kmsg")"
[ -e "$WORK/run/userdata.pid" ] && fail "pidfile left"
teardown

setup "background check waits for the kiosk start"
ours
export WALLVIEW_USERDATA_BACKGROUND=yes
rm -f "$WORK/run/boot-complete"
start
sleep 1.5
[ -e "$WORK/run/userdata-ready" ] && fail "checked before boot-complete"
mountpoint -q "$WORK/mnt" && fail "mounted before boot-complete"
[ -s "$WORK/run/userdata.pid" ] || fail "no pidfile while waiting"
touch "$WORK/run/boot-complete"
for i in $(seq 50); do
	[ -e "$WORK/run/userdata-ready" ] && break
	sleep 0.1
done
ready || fail "not ready after boot-complete"
teardown

setup "stop during a background check ends the check and its e2fsck"
ours
flag
export WALLVIEW_USERDATA_BACKGROUND=yes
stub e2fsck <<'EOF'
#!/bin/sh
echo $$ > "${WALLVIEW_USERDATA_RUN}/fake-e2fsck.pid"
sleep 60
EOF
start
for i in $(seq 50); do
	[ -s "$WORK/run/fake-e2fsck.pid" ] && break
	sleep 0.1
done
fake=$(cat "$WORK/run/fake-e2fsck.pid" 2>/dev/null)
[ -n "$fake" ] || fail "fake e2fsck did not start"
checker=$(cat "$WORK/run/userdata.pid")
began=$(date +%s)
stop
[ $(($(date +%s) - began)) -le 2 ] || fail "stop took too long"
sleep 0.5
[ -n "$fake" ] && alive "$fake" && fail "e2fsck still runs"
alive "$checker" && fail "check still runs"
formatted && fail "formatted after the stop"
[ -e "$WORK/run/userdata.pid" ] && fail "pidfile left"
teardown

setup "stop ends a process that still uses the mount"
ours
start
(trap '' TERM; cd "$WORK/mnt" && exec sleep 60) &
user=$!
sleep 0.2
began=$(date +%s)
stop
[ $(($(date +%s) - began)) -le 3 ] || fail "stop took $(($(date +%s) - began)) s"
mountpoint -q "$WORK/mnt" && fail "still mounted"
sleep 0.2
alive "$user" && fail "user still runs"
grep -q "killed the processes" "$WORK/kmsg" || fail "SIGKILL not logged"
teardown

setup "stop leaves a pidfile that names another process alone"
ours
sleep 60 &
other=$!
echo "$other" > "$WORK/run/userdata.pid"
stop
alive "$other" || fail "an unrelated process was stopped"
kill "$other"
teardown

[ -n "$APPLETS" ] && rm -rf "$APPLETS"

if [ "$FAILED" -eq 0 ]; then
	echo "all userdata tests passed"
else
	echo "$FAILED userdata test checks failed"
	exit 1
fi
