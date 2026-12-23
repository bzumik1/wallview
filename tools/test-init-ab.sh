#!/bin/bash
set -euo pipefail

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
INIT=$WALLVIEW/initramfs/init
AB=$WALLVIEW/initramfs/ab.sh
BUSYBOX=$(command -v busybox)
MIB=1048576
DISK_SECTORS=15269888
MAGIC_OFFSET=$((64 * MIB + 1024))
LAYOUT="uboot 16384 8192
trust 24576 8192
misc 32768 8192
resource 40960 32768
kernel 73728 65536
boot 139264 65536
recovery 204800 131072
backup 335872 229376
security 565248 8192
cache 573440 786432
system 1359872 3145728
metadata 4505600 32768
vendor 4538368 786432
oem 5324800 524288
frp 5849088 1024
smatek 5850112 32768
keypart 5882880 512
STSN 5883392 512
stback 5883904 2097152
userdata 7981056 7288799"
CMD="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60 dw_wdt.start_at_boot=1"
CMDLINE_LEGACY="$CMD wallview.slot=primary"
CMDLINE_A="rauc.slot=A $CMD wallview.slot=primary"
CMDLINE_B="rauc.slot=B $CMD wallview.slot=primary"
CMDLINE_GOLDEN="$CMD wallview.slot=golden"

work=$(mktemp -d -p /var/tmp wallview-init-test.XXXXXX)
loops=()
cleanup() {
	set +e
	if [ -n "${P_CACHE:-}" ]; then
		for leaked in $(sudo losetup -n -O NAME -j "$P_CACHE"); do
			sudo losetup -d "$leaked"
		done
	fi
	for ((i = ${#loops[@]} - 1; i >= 0; i--)); do
		sudo losetup -d "${loops[i]}"
	done
	sudo rm -rf "$work"
}
trap cleanup EXIT

passed=0
failed=0
failures=()
ok() {
	passed=$((passed + 1))
	echo "ok   $1"
}
not_ok() {
	failed=$((failed + 1))
	failures+=("$1")
	echo "FAIL $1"
	[ -z "${2:-}" ] || echo "     $2"
}
check() {
	local label=$1
	shift
	if "$@"; then ok "$label"; else not_ok "$label"; fi
}
section() {
	echo
	echo "== $1"
}

for name in misc backup cache system metadata stback; do
	if grep -qsx "PARTNAME=$name" /sys/class/block/*/uevent; then
		echo "a block device with PARTNAME=$name already exists in this VM, the test needs the names to itself" >&2
		exit 1
	fi
done

section "build"
cc -O2 -s -static -Wall -Wextra -Werror -o "$work/wallview-state" "$WALLVIEW/initramfs/state/wallview-state.c"
mkdir "$work/bin"
"$BUSYBOX" --install -s "$work/bin"
sed -n '/^find_partition() {/,/^}/p; /^wait_partitions() {/,/^}/p; /^start_watchdog() {/,/^}/p' "$INIT" > "$work/init-functions.sh"
for function in find_partition wait_partitions start_watchdog; do
	grep -q "^$function() {" "$work/init-functions.sh" || { echo "$function not found in $INIT" >&2; exit 1; }
done
ok "wallview-state built; find_partition, wait_partitions and start_watchdog taken from initramfs/init"

cat > "$work/guard" <<EOF
#!$BUSYBOX sh
echo "guard started" >> "\$GUARD_EVENTS"
echo \$\$ > "\$GUARD_RUN/../guard.pid"
if [ -n "\$GUARD_MODE" ]; then
	sleep "\${GUARD_DELAY:-0}"
	printf '%s\n' "\$GUARD_MODE" > "\$GUARD_RUN/wallview-guard.mode.tmp"
	mv "\$GUARD_RUN/wallview-guard.mode.tmp" "\$GUARD_RUN/wallview-guard.mode"
fi
exec sleep 10
EOF
chmod 0755 "$work/guard"

cat > "$work/state-noisy" <<EOF
#!$BUSYBOX sh
head -c 2000 /dev/zero | tr '\\0' x
exit 1
EOF
chmod 0755 "$work/state-noisy"

cat > "$work/state-golden" <<EOF
#!$BUSYBOX sh
[ "\$1" = golden-repair ] || exit 2
sleep "\${GOLDEN_SLEEP:-0}"
cat "\$GOLDEN_OUT"
[ -z "\$GOLDEN_ERR" ] || echo "\$GOLDEN_ERR" >&2
exit "\${GOLDEN_EXIT:-0}"
EOF
chmod 0755 "$work/state-golden"

cat > "$work/state-record" <<EOF
#!$BUSYBOX sh
echo "\$(cut -d. -f1 "\$CASE/uptime") \$*" >> "\$CASE/calls"
plan=\$(sed -n "\$(wc -l < "\$CASE/calls")p" "\$CASE/plan")
[ -n "\$plan" ] || plan=\$(tail -n 1 "\$CASE/plan")
[ "\$2" != --unreadable-copy ] || plan=\$GOLDEN_RETURN
case \$plan in
	hang) exec sleep 10 ;;
	none) exit 3 ;;
esac
cat "\$WORK/golden-\${plan% *}.out"
exit "\${plan#* }"
EOF
chmod 0755 "$work/state-record"

cat > "$work/prelude.sh" <<'EOF'
. "$WALLVIEW/initramfs/ab.sh"
. "$WORK/init-functions.sh"
AB_MODEL=$CASE/model
AB_RUN=$CASE/run
AB_NEWROOT=$CASE/newroot
AB_KMSG=$CASE/kmsg
AB_GUARD=$WORK/guard
AB_STATE=$WORK/wallview-state
AB_SYSRQ=$CASE/sysrq
AB_TTY=$CASE/tty
EVENTS=$CASE/events
GUARD_EVENTS=$EVENTS
GUARD_RUN=$AB_RUN
export GUARD_EVENTS GUARD_RUN
reboot() {
	echo "reboot $*" >> "$EVENTS"
}
ab_halt() {
	echo "halt" >> "$EVENTS"
	exit 0
}
save_log() {
	echo "save_log $*" >> "$EVENTS"
}
enter_rootfs() {
	echo "enter_rootfs" >> "$EVENTS"
	exit 0
}
switch_to_rootfs() {
	echo "switch_to_rootfs $primary" >> "$EVENTS"
	return 1
}
losetup() {
	if [ "$1" = -f ]; then
		echo /dev/loop-stub
	else
		echo "losetup $*" >> "$EVENTS"
	fi
}
mount() {
	echo "mount $*" >> "$EVENTS"
	[ "$MOUNT" != fail ] || return 32
	mkdir -p "$AB_NEWROOT/sbin"
	[ "$MOUNT" = noinit ] && return 0
	echo '#!/bin/sh' > "$AB_NEWROOT/sbin/init"
	chmod 0755 "$AB_NEWROOT/sbin/init"
}
umount() {
	echo "umount $*" >> "$EVENTS"
}
watchdog() {
	echo "watchdog $*" >> "$EVENTS"
}
dmesg() {
	echo "dmesg $*" >> "$EVENTS"
}
sync() {
	echo "sync" >> "$EVENTS"
}
boot() {
	ab_read_cmdline
	ab_start_feeder
	wait_partitions
	ab_boot
	echo "stays in the rescue system" >> "$EVENTS"
}
EOF

cat > "$work/run.py" <<'EOF'
import os
import sys
import time

boottime, cmdline, dev, *command = sys.argv[1:]
if boottime != "-":
    os.unshare(os.CLONE_NEWTIME)
    seconds, nanoseconds = divmod(int(boottime) * 10**9 - time.clock_gettime_ns(time.CLOCK_BOOTTIME), 10**9)
    with open("/proc/self/timens_offsets", "w") as offsets:
        offsets.write(f"boottime {seconds} {nanoseconds}")
script = '''
mount --bind "$1" /proc/cmdline || exit 125
if [ "$2" = tmpfs ]; then
	mount -t tmpfs tmpfs /dev || exit 125
	: > /dev/watchdog
fi
shift 2
exec "$@"
'''
os.execvp("unshare", ["unshare", "-m", "sh", "-c", script, "sh", cmdline, dev] + command)
EOF

cat > "$work/pending.py" <<'EOF'
import struct
import sys
import zlib

data = open(sys.argv[1], "rb").read()
copies = [bytearray(data[0:512]), bytearray(data[4096:4608])]


def valid(record):
    return record[0:4] == b"WVAB" and struct.unpack_from("<H", record, 4)[0] == 1 and \
        zlib.crc32(bytes(record[0:508])) == struct.unpack_from("<I", record, 508)[0]


def sequence(record):
    return struct.unpack_from("<I", record, 8)[0]


best = None
for index, record in enumerate(copies):
    if valid(record) and (best is None or 0 < (sequence(record) - sequence(copies[best])) & 0xFFFFFFFF < 0x80000000):
        best = index
record = bytearray(copies[best])
record[13] |= 0x04
struct.pack_into("<I", record, 8, sequence(record) + 1)
struct.pack_into("<I", record, 508, zlib.crc32(bytes(record[0:508])))
open(sys.argv[2], "wb").write(bytes(record))
print((1 - best) * 4096)
EOF

tool() {
	local cmdline=$1
	shift
	printf '%s\n' "$cmdline" > "$work/tool-cmdline"
	sudo python3 -I "$work/run.py" 3600 "$work/tool-cmdline" real "$work/wallview-state" "$@"
}
records() {
	if ! tool "$CMDLINE_A" "$@" > "$work/tool.out" 2>&1; then
		echo "wallview-state $* failed: $(cat "$work/tool.out")" >&2
		exit 1
	fi
}
status_value() { tool "$CMDLINE_A" status 2>/dev/null | sed -n "s/^$1=//p"; }

run_case() {
	local name=$1 boottime=$2 cmdline=$3 dev=${4:-real}
	case_dir=$work/case-$name
	mkdir -p "$case_dir/run"
	printf '%s\n' "$cmdline" > "$case_dir/cmdline"
	printf 'Sonoff NSPanel Pro\0' > "$case_dir/model"
	: > "$case_dir/events"
	: > "$case_dir/kmsg"
	{
		echo '. "$WORK/prelude.sh"'
		cat
	} > "$case_dir/case.sh"
	[ -z "${case_model:-}" ] || printf '%s\0' "$case_model" > "$case_dir/model"
	case_model=""
	case_status=0
	sudo python3 -I "$work/run.py" "$boottime" "$case_dir/cmdline" "$dev" \
		env -i PATH="$work/bin" WORK="$work" CASE="$case_dir" WALLVIEW="$WALLVIEW" "$BUSYBOX" sh "$case_dir/case.sh" \
		> "$case_dir/output" 2>&1 || case_status=$?
}
has_event() { grep -qxF -- "$1" "$case_dir/events"; }
no_event() { ! grep -q -- "$1" "$case_dir/events"; }
logged() { grep -qF -- "<14>wallview-init: $1" "$case_dir/kmsg"; }
not_logged() { ! grep -qF -- "<14>wallview-init: $1" "$case_dir/kmsg"; }
detail() {
	echo "exit $case_status; events: $(tr '\n' '|' < "$case_dir/events") kmsg: $(tr '\n' '|' < "$case_dir/kmsg" | head -c 600) output: $(head -c 300 "$case_dir/output")"
}
expect() {
	local label=$1
	shift
	if [ "$case_status" = 0 ] && "$@"; then ok "$label"; else not_ok "$label" "$(detail)"; fi
}
all() {
	local condition
	for condition in "$@"; do
		eval "$condition" || return 1
	done
}
rebooted() {
	[ "$(grep -xE "save_log basic failed-start 3|reboot -f|halt" "$case_dir/events" | tr '\n' ' ')" = "save_log basic failed-start 3 reboot -f halt " ] &&
		[ "$(cat "$case_dir/sysrq" 2>/dev/null)" = b ] && logged "rebooting: $1" && no_event "stays in the rescue system"
}
guard_killed() {
	local pid
	pid=$(cat "$case_dir/guard.pid" 2>/dev/null) || return 1
	sleep 0.2
	[ ! -d "/proc/$pid" ] || grep -q '^State:.*Z' "/proc/$pid/status" 2>/dev/null
}
guard_alive() {
	local pid
	pid=$(cat "$case_dir/guard.pid" 2>/dev/null) || return 1
	[ -d "/proc/$pid" ] && ! grep -q '^State:.*Z' "/proc/$pid/status" 2>/dev/null
}
failed_start() {
	rebooted "failed start: $1"
}

make_disk() {
	truncate -s $((DISK_SECTORS * 512)) "$1"
	{
		echo "label: gpt"
		while read -r name start size; do
			echo "start=$start, size=$size, name=$name"
		done <<< "$2"
	} | sfdisk --quiet "$1"
}
attach() {
	local variable=$1 device
	shift
	device=$(sudo losetup -f --show "$@")
	loops+=("$device")
	printf -v "$variable" '%s' "$device"
}
detach() {
	local kept=() item
	sudo losetup -d "$1"
	for item in "${loops[@]}"; do
		[ "$item" = "$1" ] || kept+=("$item")
	done
	loops=("${kept[@]}")
}
wait_for_partitions() {
	for _ in $(seq 1 100); do
		if [ -b "${1}p$2" ]; then
			udevadm settle -t 10 2>/dev/null || true
			return 0
		fi
		sleep 0.1
	done
	echo "partitions of $1 did not appear" >&2
	exit 1
}
put_erofs() { printf '\342\341\365\340' | sudo dd of="$1" bs=1 seek=$MAGIC_OFFSET conv=notrunc,fsync status=none; }
drop_erofs() { printf '\0\0\0\0' | sudo dd of="$1" bs=1 seek=$MAGIC_OFFSET conv=notrunc,fsync status=none; }
counter_sector() { sudo dd if="$P_MISC" bs=512 skip=2046 count=1 status=none | sha256sum | cut -d' ' -f1; }
metadata_hash() { sudo dd if="$P_METADATA" bs=4096 count=2 status=none | sha256sum | cut -d' ' -f1; }

section "partition wait with a missing slot partition or metadata"
for variant in no-metadata no-stback; do
	case $variant in
	no-metadata) layout=${LAYOUT/metadata 4505600/metadata0 4505600} ;;
	no-stback) layout=${LAYOUT/stback 5883904/stback0 5883904} ;;
	esac
	make_disk "$work/$variant.img" "$layout"
	attach variant_disk -P "$work/$variant.img"
	wait_for_partitions "$variant_disk" 20
	for cmdline in "$CMDLINE_LEGACY" "$CMDLINE_A" "$CMDLINE_B"; do
		slot_label=${cmdline%% *}
		[ "${slot_label#rauc.slot=}" != "$slot_label" ] || slot_label=legacy
		run_case "wait-$variant-${slot_label#rauc.slot=}" - "$cmdline" <<'EOF'
sleep() {
	echo "sleep $*" >> "$CASE/sleeps"
}
ab_read_cmdline
wait_partitions
echo "sleeps $(cat "$CASE/sleeps" 2>/dev/null | wc -l) misc=$misc cache=$primary backup=$golden partition=$ab_partition metadata=$ab_metadata" >> "$EVENTS"
EOF
		sleeps=$(sed -n 's/^sleeps \([0-9]*\).*/\1/p' "$case_dir/events")
		disk_name=${variant_disk#/dev/}
		case "$variant-${slot_label#rauc.slot=}" in
		no-metadata-legacy | no-stback-legacy)
			expect "$variant, legacy: the wait ends at once ($sleeps pauses)" \
				all '[ "$sleeps" = 0 ]' 'grep -q "misc=${disk_name}p3 cache=${disk_name}p10 backup=${disk_name}p8 " "$case_dir/events"' ;;
		no-metadata-A | no-metadata-B)
			expect "$variant, ${slot_label}: waits the full bound for metadata (60 attempts, $sleeps pauses of 0.5 s)" \
				all '[ "$sleeps" = 60 ]' '! grep -qvx "sleep 0.5" "$case_dir/sleeps"' 'grep -q "metadata=$" "$case_dir/events"' ;;
		no-stback-A)
			expect "$variant, ${slot_label}: waits the full bound for the slot partition ($sleeps pauses)" \
				all '[ "$sleeps" = 60 ]' 'grep -q "partition= metadata=${disk_name}p12$" "$case_dir/events"' ;;
		no-stback-B)
			expect "$variant, ${slot_label}: system and metadata found at once ($sleeps pauses)" \
				all '[ "$sleeps" = 0 ]' 'grep -q "partition=${disk_name}p11 metadata=${disk_name}p12$" "$case_dir/events"' ;;
		esac
	done
	detach "$variant_disk"
	rm -f "$work/$variant.img"
done

section "test disk with the panel's partition table"
make_disk "$work/disk.img" "$LAYOUT"
attach disk -P "$work/disk.img"
wait_for_partitions "$disk" 20
D=${disk#/dev/}
P_MISC=${disk}p3
P_CACHE=${disk}p10
P_SYSTEM=${disk}p11
P_METADATA=${disk}p12
P_STBACK=${disk}p19
records --admin tries 1
counter_before=$(counter_sector)
records --admin init
records --admin slot-set A status=trial primary version=2026.12.1
records --admin slot-set B status=good version=2026.11.1
put_erofs "$P_STBACK"
put_erofs "$P_SYSTEM"
ok "disk attached as $disk, record: A on trial and primary, B good, both slots with an EROFS magic"

section "command line and slot partition"
for value in A B C "" "B rauc.slot=A"; do
	run_case "slot-${value%% *}-${#value}" - "rauc.slot=$value $CMD wallview.slot=primary" <<'EOF'
ab_read_cmdline
wait_partitions
echo "present=$ab_present slot=$ab_slot name=$(ab_slot_partition_name) failure=$ab_failure partition=$ab_partition metadata=$ab_metadata" >> "$EVENTS"
EOF
	case "$value" in
	A) expect "rauc.slot=A: stback and metadata" has_event "present=yes slot=A name=stback failure= partition=${D}p19 metadata=${D}p12" ;;
	B) expect "rauc.slot=B: system and metadata" has_event "present=yes slot=B name=system failure= partition=${D}p11 metadata=${D}p12" ;;
	C) expect "rauc.slot=C: invalid, a failed start" has_event "present=yes slot= name= failure=invalid rauc.slot=C partition= metadata=${D}p12" ;;
	"") expect "rauc.slot= without a value: invalid" has_event "present=yes slot= name= failure=invalid rauc.slot= partition= metadata=${D}p12" ;;
	*) expect "two rauc.slot= values: the first counts, as in wallview-state" has_event "present=yes slot=B name=system failure= partition=${D}p11 metadata=${D}p12" ;;
	esac
done
for restart in 0x57565401:warm 0x575654ff:warm 0x57564702:cold 0x00000000:cold none:cold; do
	run_case "restart-mode-${restart%:*}" - "$CMDLINE_A" <<EOF
devmem() {
	[ "\$*" = "0xff01021c 32" ] && [ "${restart%:*}" != none ] && echo "${restart%:*}"
}
AB_REBOOT_MODE=\$CASE/reboot-mode
echo cold > "\$AB_REBOOT_MODE"
ab_restart_mode
EOF
	expect "OS_REG7 ${restart%:*}: an unplanned restart is ${restart#*:}" \
		all '[ "$(cat "$case_dir/reboot-mode")" = "${restart#*:}" ]'
done

run_case chain-counter - "$CMDLINE_A" <<'EOF'
AB_REBOOT_MODE=$CASE/reboot-mode
register=$((0x57565400))
devmem() {
	if [ $# = 3 ]; then
		register=$(($3))
		echo "counter cleared" >> "$EVENTS"
	else
		printf '0x%08X\n' "$register"
	fi
}
start() {
	[ $((register & 0xffffff00)) = $((0x57565400)) ] || register=$((0x57565400))
	register=$((register + 1))
	echo "start $1 counter $((register & 0xff))" >> "$EVENTS"
	ab_restart_mode
}
start trial
start trial
start golden
ab_confirm_chain
start good
register=$((0x57564702))
ab_confirm_chain
printf 'guard 0x%08x\n' "$register" >> "$EVENTS"
EOF
expect "a failed trial and its repair stay below the guard's fourth start" \
	all 'has_event "start golden counter 3"' 'has_event "start good counter 1"' 'has_event "guard 0x57564702"' \
	'[ "$(grep -c "counter cleared" "$case_dir/events")" = 1 ]'
expect "the rescue system confirms the chain before the golden repair may reboot" \
	all 'grep -q "save_log full t60 3; ab_confirm_chain; : > /run/wallview-log3" "$WALLVIEW/initramfs/init"' \
	'grep -B 1 "save_log basic golden-repair 3" "$WALLVIEW/initramfs/ab.sh" | grep -qx "[[:space:]]*ab_confirm_chain"'
run_case slot-none - "$CMDLINE_LEGACY" <<'EOF'
ab_read_cmdline
echo "present=$ab_present slot=$ab_slot" >> "$EVENTS"
EOF
expect "no rauc.slot=: the legacy path" has_event "present= slot="
run_case invalid-boot - "rauc.slot=C $CMD wallview.slot=primary" <<'EOF'
export GUARD_MODE=feeder
boot
EOF
expect "rauc.slot=C: failed start (log to misc, reboot -f)" all 'failed_start "invalid rauc.slot=C"' 'no_event "mount "'

section "feeder: BusyBox daemon on the legacy path, the guard on the A/B path"
run_case feeder-legacy - "$CMDLINE_LEGACY" tmpfs <<'EOF'
ab_read_cmdline
ab_start_feeder
sleep 0.3
EOF
expect "legacy: init's start_watchdog runs the BusyBox daemon, no guard" \
	all 'has_event "watchdog -T 30 -t 5 /dev/watchdog"' 'no_event "guard started"'
run_case feeder-ab - "$CMDLINE_A" tmpfs <<'EOF'
ab_read_cmdline
ab_start_feeder
echo "guard started at $ab_guard_started" >> "$EVENTS"
sleep 0.3
EOF
expect "A/B: the guard starts, no BusyBox daemon" \
	all 'has_event "guard started"' 'no_event "^watchdog "' 'grep -q "^guard started at [0-9]" "$case_dir/events"'
case_model="Rockchip PX30 EVB"
run_case feeder-other-model - "$CMDLINE_A" <<'EOF'
ab_read_cmdline
ab_start_feeder
ab_wait_mode
echo "mode $ab_mode" >> "$EVENTS"
sleep 0.3
EOF
expect "another device tree model: no guard, no wait for its mode" \
	all 'no_event "guard started"' 'has_event "mode none"' 'logged "the device tree is not the panel'"'"'s: the guard is not started"' \
	'logged "no guard was started: not waiting for its mode"'
run_case guard-missing - "$CMDLINE_A" <<'EOF'
AB_GUARD=$CASE/wallview-guard
export GUARD_MODE=trial
boot
EOF
expect "a missing guard binary: failed start" \
	all 'failed_start "the guard $case_dir/wallview-guard is missing"' 'no_event "guard started"' 'no_event "mount "'

section "adopted legacy image and record states"
records --admin init
records --admin slot-set B status=good primary
put_erofs "$P_CACHE"
before=$(metadata_hash)
run_case adopted - "$CMDLINE_B" <<'EOF'
export GUARD_MODE=feeder
boot
EOF
expect "adopted legacy image as B (valid record, no version): mode wait, then the legacy path with cache" \
	all 'logged "slot B holds an adopted legacy image"' 'logged "guard mode: feeder"' 'has_event "switch_to_rootfs ${D}p10"' \
	'has_event "stays in the rescue system"' 'no_event "^reboot"' 'not_logged "reconcile"' '[ "$(metadata_hash)" = "$before" ]'
records --admin slot-set B status=trial
run_case adopted-trial - "$CMDLINE_B" <<'EOF'
export GUARD_MODE=feeder
boot
EOF
expect "adopted legacy image on trial with the mode feeder: the reboot rule applies before the legacy path" \
	all 'has_event "reboot -f"' 'no_event "switch_to_rootfs"' 'rebooted "slot B is on trial and the guard mode is feeder"'
records --admin slot-set B status=good version=2026.11.1
run_case versioned - "$CMDLINE_B" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "B with a version: the A/B path, reconcile, rootfs from system at 64 MiB" \
	all 'not_logged "adopted"' 'logged "reconcile done"' 'has_event "losetup -r -o 67108864 /dev/loop-stub /dev/${D}p11"' \
	'has_event "mount -t erofs -o ro /dev/loop-stub $case_dir/newroot"' 'has_event "enter_rootfs"'
records --admin clear
run_case invalid-record - "$CMDLINE_B" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "an invalid record: the A/B path, reconcile fails and the boot continues" \
	all 'not_logged "adopted"' 'logged "reconcile failed, the boot continues"' 'has_event "enter_rootfs"' 'no_event "^reboot"'
records --admin init
records --admin slot-set B status=good primary
drop_erofs "$P_CACHE"
drop_erofs "$P_SYSTEM"
run_case no-legacy-rootfs - "$CMDLINE_B" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "B without a version but no rootfs in cache: the A/B path, which fails its start without an EROFS in system" \
	all 'not_logged "adopted"' 'failed_start "no EROFS at 64 MiB of the slot partition ${D}p11"' 'no_event "mount "'
put_erofs "$P_SYSTEM"

section "mode wait and the single reboot rule"
records --admin init
records --admin slot-set A status=trial primary version=2026.12.1
records --admin slot-set B status=good version=2026.11.1
for mode in trial test deadman feeder no-watchdog; do
	run_case "trial-$mode" - "$CMDLINE_A" <<EOF
export GUARD_MODE=$mode GUARD_DELAY=0.5
MOUNT=ok
boot
EOF
	case $mode in
	trial | test | deadman)
		expect "A on trial, mode $mode (after 0.5 s): the boot continues" all 'logged "guard mode: $mode"' 'has_event "enter_rootfs"' 'no_event "^reboot"' ;;
	*)
		expect "A on trial, mode $mode: reboot -f before the rootfs" \
			all 'rebooted "slot A is on trial and the guard mode is $mode, a trial never runs without its deadline"' 'no_event "mount "' 'guard_killed' ;;
	esac
done
records --admin slot-set A status=good
for mode in feeder no-watchdog; do
	run_case "good-$mode" - "$CMDLINE_A" <<EOF
export GUARD_MODE=$mode
MOUNT=ok
boot
EOF
	case $mode in
	feeder) expect "A good, mode feeder: the boot continues" all 'has_event "enter_rootfs"' 'no_event "^reboot"' ;;
	*) expect "A good, mode no-watchdog: the boot continues and logs it" \
		all 'has_event "enter_rootfs"' 'logged "the guard does not feed the watchdog (mode no-watchdog) and slot A is not on trial"' ;;
	esac
done
for record in trial good in-time; do
	case $record in
	in-time) records --admin slot-set A status=trial; guard_mode="trial" ;;
	*) records --admin slot-set A status=$record; guard_mode="" ;;
	esac
	run_case "timeout-$record" 193 "$CMDLINE_A" <<EOF
export GUARD_MODE=$guard_mode GUARD_DELAY=0.5
ab_read_cmdline
ab_start_feeder
ab_guard_started=100.00
wait_partitions
ab_reconcile
ab_wait_mode
echo "waited until \$(cut -d' ' -f1 /proc/uptime) mode \$ab_mode" >> "\$EVENTS"
ab_reboot_rule
echo "continues" >> "\$EVENTS"
EOF
	until_time=$(sed -n 's/^waited until \([0-9.]*\) mode.*/\1/p' "$case_dir/events")
	case $record in
	trial) expect "time namespace, guard started at 100 s, no mode: the wait ends at 195 s ($until_time), A on trial reboots" \
		all 'awk -v t="$until_time" "BEGIN { exit !(t >= 195 && t < 195.6) }"' 'grep -q " mode none$" "$case_dir/events"' \
		'logged "no guard mode 95 s after the guard started"' 'rebooted "slot A is on trial and the guard mode is none"' 'no_event continues' ;;
	good) expect "time namespace, no mode within 95 s, A good: the boot continues and logs it ($until_time)" \
		all 'awk -v t="$until_time" "BEGIN { exit !(t >= 195 && t < 195.6) }"' 'has_event continues' \
		'logged "the guard does not feed the watchdog (mode none) and slot A is not on trial"' ;;
	in-time) expect "time namespace, the mode arrives before 195 s ($until_time): trial, the boot continues" \
		all 'awk -v t="$until_time" "BEGIN { exit !(t < 195) }"' 'grep -q " mode trial$" "$case_dir/events"' 'has_event continues' ;;
	esac
done

run_case poll-cap - "$CMDLINE_A" <<'EOF'
printf '100.00 0.00\n' > "$CASE/uptime"
AB_UPTIME=$CASE/uptime
AB_MODE_POLLS=5
ab_read_cmdline
ab_start_feeder
ab_wait_mode
echo "mode $ab_mode" >> "$EVENTS"
EOF
expect "a clock that stands still: the poll cap ends the wait (cap 5 in the test, 1000 in init)" \
	all 'has_event "mode none"' 'logged "no guard mode after 5 polls"'
run_case poll-no-clock - "$CMDLINE_A" <<'EOF'
AB_UPTIME=$CASE/no-uptime
AB_MODE_POLLS=5
ab_read_cmdline
ab_start_feeder
echo "guard started at '$ab_guard_started'" >> "$EVENTS"
ab_wait_mode
echo "mode $ab_mode" >> "$EVENTS"
EOF
expect "no readable clock: the guard counts as started by its flag, the wait still runs and ends at the cap" \
	all "has_event \"guard started at ''\"" 'has_event "mode none"' 'logged "no guard mode after 5 polls"' 'not_logged "no guard was started"'
grep -q '^AB_MODE_POLLS=1000$' "$AB" && ok "init's poll cap is 1000 polls of 0.1 s" || not_ok "init's poll cap is 1000 polls of 0.1 s"

section "the reboot helper"
run_case reboot-helper - "$CMDLINE_A" <<'EOF'
export GUARD_MODE=trial
ab_read_cmdline
ab_start_feeder
sleep 0.3
ab_reboot "the helper on its own"
echo "after the reboot" >> "$EVENTS"
EOF
expect "ab_reboot: kills the guard, saves the log, reboot -f, sysrq b, then never returns" \
	all 'rebooted "the helper on its own"' 'no_event "after the reboot"' 'guard_killed'
run_case reconcile-noisy - "$CMDLINE_A" <<'EOF'
AB_STATE=$WORK/state-noisy
ab_read_cmdline
ab_reconcile
EOF
expect "a long tool message is cut to 400 bytes in the kernel log" \
	all '[ "$(awk -F "continues: " "/reconcile failed/ { print length(\$2) }" "$case_dir/kmsg")" = 400 ]'

section "slot rootfs"
records --admin slot-set A status=good
drop_erofs "$P_STBACK"
run_case rootfs-no-magic - "$CMDLINE_A" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "no EROFS magic at 64 MiB of stback: failed start" all 'failed_start "no EROFS at 64 MiB of the slot partition ${D}p19"' 'no_event "mount "'
put_erofs "$P_STBACK"
run_case rootfs-mount-fails - "$CMDLINE_A" <<'EOF'
export GUARD_MODE=feeder
MOUNT=fail
boot
EOF
expect "the EROFS does not mount: loop released, failed start" \
	all 'has_event "losetup -d /dev/loop-stub"' 'failed_start "the EROFS of ${D}p19 does not mount"' 'no_event enter_rootfs'
run_case rootfs-no-init - "$CMDLINE_A" <<'EOF'
export GUARD_MODE=feeder
MOUNT=noinit
boot
EOF
expect "no /sbin/init: unmounted, loop released, failed start" \
	all 'has_event "umount $case_dir/newroot"' 'has_event "losetup -d /dev/loop-stub"' 'failed_start "the rootfs of ${D}p19 has no /sbin/init"'
run_case rootfs-good - "$CMDLINE_A" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "a good rootfs: stback at 64 MiB mounted read only, then the switch; the guard keeps running" \
	all 'has_event "losetup -r -o 67108864 /dev/loop-stub /dev/${D}p19"' 'has_event "mount -t erofs -o ro /dev/loop-stub $case_dir/newroot"' \
	'has_event "enter_rootfs"' 'no_event "save_log"' 'guard_alive'
drop_erofs "$P_STBACK"
run_case rescue-broken - "$CMDLINE_A wallview.rescue=1" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "wallview.rescue=1 with a broken rootfs: stays in the rescue system" \
	all 'has_event "stays in the rescue system"' 'no_event "^reboot"' 'no_event "mount "' 'logged "wallview.rescue=1: staying in the rescue system"'
put_erofs "$P_STBACK"
run_case rescue-good - "$CMDLINE_A wallview.rescue=1" <<'EOF'
export GUARD_MODE=feeder
MOUNT=ok
boot
EOF
expect "wallview.rescue=1 with a good rootfs: stays in the rescue system, as today" \
	all 'has_event "stays in the rescue system"' 'no_event enter_rootfs' 'no_event "^reboot"'

section "reconcile and wallview.test=1"
records --admin init
records --admin slot-set A status=good
records --admin slot-set B status=trial primary
sudo dd if="$P_METADATA" of="$work/metadata.copies" bs=4096 count=2 status=none
python3 -I "$work/pending.py" "$work/metadata.copies" "$work/pending.record" > "$work/pending.offset"
sudo dd if="$work/pending.record" of="$P_METADATA" bs=1 seek="$(cat "$work/pending.offset")" conv=notrunc,fsync status=none
check "record: copy pending, B primary on trial, A good" [ "$(status_value copy_pending) $(status_value primary)" = "1 B" ]
before=$(metadata_hash)
run_case reconcile-test - "$CMDLINE_A wallview.test=1" <<'EOF'
ab_read_cmdline
ab_reconcile
EOF
expect "wallview.test=1: reconcile is a dry run, the record is unchanged" \
	all 'logged "reconcile done as a dry run (wallview.test=1)"' '[ "$(metadata_hash)" = "$before" ]'
run_case reconcile-real - "$CMDLINE_A" <<'EOF'
ab_read_cmdline
ab_reconcile
EOF
expect "without wallview.test=1: reconcile resolves the interrupted copy" \
	all 'logged "reconcile done"' '[ "$(status_value primary) $(status_value copy_pending) $(status_value slot_b_reason)" = "A 0 copy-interrupted" ]'

section "golden repair and rescue screen"
golden_output() {
	local name=$1
	shift
	printf '%s\n' "$@" > "$work/golden-$name.out"
}
golden_output copy decision=switch action=copy source=B switched=1
golden_output rescue decision=trial-failed action=rescue boot_copy=B source=none switched=0 \
	"message=no slot can be started: slot A is bad (trial-failed), slot B is bad (trial-failed)"
golden_output only decision=legacy action=rescue-only boot_copy=none source=none switched=0
golden_output failed decision=no-boot-copy action=copy source=A switched=0
golden_case() {
	cat <<EOF
AB_STATE=\$WORK/state-golden
AB_SSH_WAIT=${golden_ssh_wait:-0}
AB_GOLDEN_TIMEOUT=${golden_timeout:-5}
GOLDEN_OUT=\$WORK/golden-$1.out
GOLDEN_EXIT=$2
GOLDEN_SLEEP=${golden_sleep:-0}
GOLDEN_ERR="${golden_err:-}"
export GOLDEN_OUT GOLDEN_EXIT GOLDEN_SLEEP GOLDEN_ERR
mkdir -p "\$AB_RUN"
[ -n "${golden_no_ssh:-}" ] || : > "\$AB_RUN/wallview-ssh"
[ -n "${golden_no_log:-}" ] || : > "\$AB_RUN/wallview-log3"
AB_LOG_WAIT=1
ab_read_cmdline
ab_golden
echo "stays in the rescue system" >> "\$EVENTS"
EOF
}
golden_rebooted() {
	[ "$(grep -xE "save_log basic golden-repair 3|sync|reboot -f|halt" "$case_dir/events" | tr '\n' ' ')" = "save_log basic golden-repair 3 sync reboot -f halt " ] &&
		[ "$(cat "$case_dir/sysrq" 2>/dev/null)" = b ] && logged "rebooting after the golden repair" && no_event "stays in the rescue system"
}
on_screen() { grep -qF -- "$1" "$case_dir/tty" 2>/dev/null && grep -qF "WallView rescue system" "$case_dir/tty"; }
stays() { has_event "stays in the rescue system" && no_event "reboot"; }

run_case golden-copy - "$CMDLINE_GOLDEN" < <(golden_case copy 0)
expect "a repair: logged, saved, synced, rebooted" \
	all 'logged "golden decision switch, action copy, source B, exit 0"' golden_rebooted '[ ! -e "$case_dir/tty" ]'
run_case golden-test - "$CMDLINE_GOLDEN wallview.test=1" < <(golden_case copy 0)
expect "wallview.test=1: a repair is only reported, no reboot" \
	all 'logged "wallview.test=1: golden only reports its decision, no reboot"' stays '[ ! -e "$case_dir/tty" ]'
run_case golden-rescue - "$CMDLINE_GOLDEN" < <(golden_case rescue 1)
expect "rescue: the message is on the screen and in the log, kernel messages off the console, no reboot" \
	all 'on_screen "no slot can be started: slot A is bad (trial-failed), slot B is bad (trial-failed)"' \
	'logged "golden stays in the rescue system: no slot can be started"' 'has_event "dmesg -n 1"' stays
run_case golden-rescue-only - "$CMDLINE_GOLDEN" < <(golden_case only 1)
expect "rescue only: logged, the screen is left alone" \
	all 'logged "golden decision legacy, action rescue-only, source none, exit 1"' '[ ! -e "$case_dir/tty" ]' 'no_event "dmesg"' stays
run_case golden-failed - "$CMDLINE_GOLDEN" < <(golden_err="cannot write cache" golden_case failed 1)
expect "a failed repair: the error is on the screen" \
	all 'on_screen "The repair failed: cannot write cache"' stays
run_case golden-timeout - "$CMDLINE_GOLDEN" < <(golden_sleep=10 golden_timeout=1 golden_case copy 0)
expect "a repair past its time is killed and the screen says so" \
	all 'logged "golden decision none, action none, source , exit 137"' 'on_screen "The repair did not finish within"' stays
run_case golden-no-ssh - "$CMDLINE_GOLDEN wallview.test=1" < <(golden_no_ssh=yes golden_ssh_wait=1 golden_case copy 0)
expect "SSH not started: golden waits, logs it and repairs anyway" \
	all 'logged "SSH did not start within 1 s, the golden repair runs anyway"' 'logged "golden decision switch"'
run_case golden-ssh - "$CMDLINE_GOLDEN wallview.test=1" < <(golden_case copy 0)
expect "SSH started: no wait" not_logged "SSH did not start"
run_case golden-no-log - "$CMDLINE_GOLDEN" < <(golden_no_log=yes golden_case copy 0)
expect "the 60 s log not saved yet: golden waits, logs it and reboots anyway" \
	all 'logged "the 60 s log was not saved within 1 s"' golden_rebooted
golden_output unread decision=read-error action=rescue-only boot_copy=none source=none switched=0
golden_output return decision=read-error action=copy boot_copy=B source=A switched=1
golden_output none decision=read-error action=rescue boot_copy=B source=none switched=0 \
	"message=one record copy cannot be read and no slot is started: slot A is bad, slot B is trial"
golden_output hold decision=rescue-hold action=rescue-only boot_copy=none source=none switched=0
golden_output retry decision=retry action=retry boot_copy=A source=none switched=0
wait_case() {
	cat <<EOF
AB_STATE=\$WORK/state-record
AB_SSH_WAIT=0
AB_LOG_WAIT=0
AB_GOLDEN_TIMEOUT=${golden_timeout:-20}
AB_UPTIME=\$CASE/uptime
GOLDEN_RETURN="$1"
export CASE GOLDEN_RETURN
cat > "\$CASE/plan" <<PLAN
$(printf '%s\n' "${@:2}")
PLAN
echo "40.50 0.00" > "\$AB_UPTIME"
sleep() {
	if [ "\$1" = "\$AB_GOLDEN_TIMEOUT" ]; then
		"$BUSYBOX" sleep "\$1" > /dev/null 2>&1
		return
	fi
	echo "\$((\$(cut -d. -f1 "\$AB_UPTIME") + \$1)).50 0.00" > "\$AB_UPTIME"
}
ab_confirm_chain() {
	echo "confirm chain" >> "\$EVENTS"
}
: > "\$AB_RUN/wallview-ssh"
: > "\$AB_RUN/wallview-log3"
ab_read_cmdline
ab_golden
echo "stays in the rescue system" >> "\$EVENTS"
EOF
}
calls() { [ "$(cat "$case_dir/calls")" = "$(printf '%s\n' "$@")" ]; }
reads_until() { local at; for ((at = 40; at <= $1; at += 30)); do echo "$at golden-repair"; done; }
chain_confirmed() {
	[ "$(grep -xE "confirm chain|save_log basic golden-repair 3|reboot -f" "$case_dir/events" | tr '\n' ' ')" = "confirm chain save_log basic golden-repair 3 reboot -f " ]
}
run_case golden-return - "$CMDLINE_GOLDEN" < <(wait_case "return 0" "unread 1")
expect "a record copy stays unreadable: a read every 30 s, after 300 s the other copy decides, the chain is confirmed" \
	all 'calls "$(reads_until 340)" "340 golden-repair --unreadable-copy"' golden_rebooted chain_confirmed \
	'on_screen "In about 5 minutes the panel starts a slot"' 'on_screen "wallview-state --admin tries 99"' \
	'logged "golden decision read-error, action copy, source A, exit 0"'
run_case golden-return-none - "$CMDLINE_GOLDEN" < <(wait_case "none 1" "unread 1")
expect "a record copy stays unreadable and no slot may start: rescue with the message, no further read" \
	all 'calls "$(reads_until 340)" "340 golden-repair --unreadable-copy"' 'on_screen "no slot is started: slot A is bad"' \
	'on_screen "The panel stays in the rescue system."' stays
run_case golden-read-again - "$CMDLINE_GOLDEN" < <(wait_case "return 0" "unread 1" "unread 1" "retry 0")
expect "the record copy reads again after 60 s: the normal repair at once" \
	all 'calls "$(reads_until 100)"' 'logged "golden decision retry, action retry"' golden_rebooted chain_confirmed
run_case golden-read-first - "$CMDLINE_GOLDEN" < <(wait_case "return 0" "retry 0")
expect "both record copies read: no wait" all 'calls "40 golden-repair"' golden_rebooted '[ ! -e "$case_dir/tty" ]'
run_case golden-wait-hold - "$CMDLINE_GOLDEN" < <(wait_case "return 0" "unread 1" "unread 1" "hold 1")
expect "tries 99 during the wait: the panel stays in the rescue system and the screen says so" \
	all 'calls "$(reads_until 100)"' 'on_screen "No slot is started: rescue-hold."' stays
run_case golden-last-hold - "$CMDLINE_GOLDEN" < <(wait_case "hold 1" "unread 1")
expect "tries 99 right before the last decision: the panel stays in the rescue system" \
	all 'calls "$(reads_until 340)" "340 golden-repair --unreadable-copy"' 'on_screen "No slot is started: rescue-hold."' stays
run_case golden-wait-test - "$CMDLINE_GOLDEN wallview.test=1" < <(wait_case "return 0" "unread 1")
expect "wallview.test=1: one decision, no wait, no return" all 'calls "40 golden-repair"' stays '[ ! -e "$case_dir/tty" ]'
run_case golden-wait-crash - "$CMDLINE_GOLDEN" < <(wait_case "return 0" "unread 1" none "unread 1")
expect "a run without a decision during the wait: golden goes on waiting" \
	all 'calls "$(reads_until 340)" "340 golden-repair --unreadable-copy"' golden_rebooted
run_case golden-wait-hang - "$CMDLINE_GOLDEN" < <(golden_timeout=1 wait_case "return 0" "unread 1" hang "retry 0")
expect "a run that hangs during the wait is killed by its own timer, the wait goes on" \
	all 'calls "$(reads_until 100)"' 'logged "golden decision none, action none, source , exit 137"' golden_rebooted
check "the waits for SSH and for the record take 360 s, below the 600 s after which init restarts a rescue system without an address" \
	[ "$(sed -n 's/^AB_SSH_WAIT=//p; s/^AB_RECORD_WAIT=//p' "$WALLVIEW/initramfs/ab.sh" | tr '\n' ' ')" = "60 300 " ]
check "init marks log slot 3 as written after the t20 and t60 logs" \
	[ "$(grep -c 'save_log full t[26]0 3; \(ab_confirm_chain; \)\{0,1\}: > /run/wallview-log3) &$' "$INIT")" = 2 ]
check "init runs the golden repair in the background in golden only" grep -qx '\[ "$slot" = golden \] && ab_golden &' "$INIT"
check "init marks SSH as started right after dropbear" \
	bash -c 'grep -A1 "^[[:space:]]*dropbear -R" "$1" | tail -n 1 | grep -qx "[[:space:]]*: > /run/wallview-ssh"' sh "$INIT"

section "golden access from /data"
DATA_SEEK=320
WIFI_TEXT=$'ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid="test"\n\tpsk="test-passphrase"\n}'
KEYS_TEXT="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKeyOnlyForTheInitTest test"
BUILTIN_WIFI_TEXT=$'ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid="builtin"\n}'
BUILTIN_KEYS_TEXT="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBuiltinKey builtin"
data_tree() {
	local tree=$work/data-tree-$1
	rm -rf "$tree"
	mkdir -p "$tree/wallview/ssh"
	printf '%s\n' "$WIFI_TEXT" > "$tree/wallview/wpa_supplicant.conf"
	printf '%s\n' "$KEYS_TEXT" > "$tree/wallview/ssh/authorized_keys"
	echo "$tree"
}
put_data() {
	local name=$1 tree=$2 image=$work/data-$1.img
	rm -f "$image"
	mke2fs -q -F -t ext4 -b 4096 -L wallview-data -d "$tree" "$image" 64M
	[ "${3:-}" != dirty ] || debugfs -w -R "feature needs_recovery" "$image" > /dev/null 2>&1
	sudo dd if="$image" of="$P_CACHE" bs=$MIB seek=$DATA_SEEK conv=notrunc,fsync status=none
	rm -f "$image"
}
data_hash() { sudo dd if="$P_CACHE" bs=$MIB skip=$DATA_SEEK count=64 status=none | sha256sum | cut -d' ' -f1; }
cache_loops() { sudo losetup -n -O NAME -j "$P_CACHE" | tr -d ' '; }
access_case() {
	local name=$1 cmdline=${2:-$CMDLINE_GOLDEN} setup=""
	[ -z "${access_builtin_wifi:-}" ] ||
		setup+="printf '%s\n' '$BUILTIN_WIFI_TEXT' > \"\$AB_ETC/wpa_supplicant.conf\""$'\n'
	[ -z "${access_builtin_keys:-}" ] ||
		setup+="mkdir -p \"\$AB_HOME/.ssh\" && printf '%s\n' '$BUILTIN_KEYS_TEXT' > \"\$AB_HOME/.ssh/authorized_keys\""$'\n'
	run_case "access-$name" - "$cmdline" <<EOF
unset -f losetup mount umount
AB_ETC=\$CASE/etc
AB_HOME=\$CASE/root
AB_DATA_MOUNT=\$CASE/data
mkdir -p "\$AB_ETC"
$setup
ab_read_cmdline
wait_partitions
ab_golden_access
grep -q " \$AB_DATA_MOUNT " /proc/mounts && echo "still mounted" >> "\$EVENTS"
echo "access done" >> "\$EVENTS"
EOF
}
file_is() {
	[ "$(sudo cat "$case_dir/$1" 2>/dev/null)" = "$2" ] && [ "$(sudo stat -c %a "$case_dir/$1")" = 600 ]
}
absent() { ! sudo test -e "$case_dir/$1"; }
access_clean() {
	has_event "access done" && no_event "still mounted" && [ -z "$(cache_loops)" ] && [ "$(data_hash)" = "$data_before" ] &&
		! sudo find "$case_dir" -name '*.new' | grep -q .
}

put_data full "$(data_tree full)"
data_before=$(data_hash)
access_case full
expect "no built-in credentials: Wi-Fi and SSH keys copied from /data, mode 0600, /data unmounted and untouched" \
	all 'file_is etc/wpa_supplicant.conf "$WIFI_TEXT"' 'file_is root/.ssh/authorized_keys "$KEYS_TEXT"' \
	'[ "$(sudo stat -c %a "$case_dir/root/.ssh")" = 700 ]' access_clean \
	'logged "golden access: Wi-Fi from /data"' 'logged "golden access: SSH keys from /data"'
run_case access-mount-options - "$CMDLINE_GOLDEN" <<'EOF'
unset -f losetup mount umount
AB_DATA_MOUNT=$CASE/data
ab_read_cmdline
wait_partitions
ab_data_mount || exit 1
echo "loop ro=$(cat "/sys/block/${ab_data_loop#/dev/}/ro") offset=$(cat "/sys/block/${ab_data_loop#/dev/}/loop/offset")" >> "$EVENTS"
grep " $AB_DATA_MOUNT " /proc/mounts | cut -d' ' -f4 | tr ',' '\n' | sed 's/^noload$/norecovery/' |
	grep -xE 'ro|nodev|nosuid|noexec|norecovery|errors=remount-ro' | sort | tr '\n' ' ' >> "$EVENTS"
echo >> "$EVENTS"
ab_data_unmount
echo "access done" >> "$EVENTS"
EOF
expect "the data area is attached read only at 320 MiB and mounted ro, nodev, nosuid, noexec, without journal replay" \
	all 'has_event "loop ro=1 offset=$((DATA_SEEK * MIB))"' 'has_event "errors=remount-ro nodev noexec norecovery nosuid ro "' access_clean

access_builtin_wifi=yes access_builtin_keys=yes access_case builtin
expect "built-in Wi-Fi and SSH keys: /data is not read, the built-in files stay" \
	all '[ "$(sudo cat "$case_dir/etc/wpa_supplicant.conf")" = "$BUILTIN_WIFI_TEXT" ]' \
	'[ "$(sudo cat "$case_dir/root/.ssh/authorized_keys")" = "$BUILTIN_KEYS_TEXT" ]' access_clean \
	'logged "golden access: built-in Wi-Fi and SSH keys, /data is not read"' 'not_logged "from /data"'
access_builtin_wifi=yes access_case builtin-wifi
expect "built-in Wi-Fi only: the SSH keys come from /data, the built-in Wi-Fi stays" \
	all '[ "$(sudo cat "$case_dir/etc/wpa_supplicant.conf")" = "$BUILTIN_WIFI_TEXT" ]' 'file_is root/.ssh/authorized_keys "$KEYS_TEXT"' \
	access_clean 'not_logged "Wi-Fi from /data"' 'logged "golden access: SSH keys from /data"'
access_builtin_keys=yes access_case builtin-keys
expect "built-in SSH keys only: Wi-Fi comes from /data, the built-in keys stay" \
	all 'file_is etc/wpa_supplicant.conf "$WIFI_TEXT"' '[ "$(sudo cat "$case_dir/root/.ssh/authorized_keys")" = "$BUILTIN_KEYS_TEXT" ]' \
	access_clean 'not_logged "SSH keys from /data"'
access_case slot "$CMDLINE_A"
expect "rauc.slot= on the command line: golden access does nothing" \
	all 'absent etc/wpa_supplicant.conf' 'absent root' access_clean '[ ! -s "$case_dir/kmsg" ]'

put_data dirty "$(data_tree dirty)" dirty
data_before=$(data_hash)
check "the dirty fixture needs journal recovery: a plain read-only mount of a read-only loop refuses it" \
	sudo bash -c 'l=$(losetup -f --show -r -o $(('"$DATA_SEEK"' * 1048576)) "$1"); d=$(mktemp -d); if mount -t ext4 -o ro "$l" "$d" 2>/dev/null; then umount "$d"; r=1; else r=0; fi; losetup -d "$l"; rmdir "$d"; exit $r' sh "$P_CACHE"
access_case dirty
expect "a journal that needs recovery: read without replay, nothing written" \
	all 'file_is etc/wpa_supplicant.conf "$WIFI_TEXT"' 'file_is root/.ssh/authorized_keys "$KEYS_TEXT"' access_clean

tree=$(data_tree links)
mkdir -p "$tree/secret"
printf 'secret\n' > "$tree/secret/authorized_keys"
rm "$tree/wallview/wpa_supplicant.conf" "$tree/wallview/ssh/authorized_keys"
ln -s /etc/passwd "$tree/wallview/wpa_supplicant.conf"
ln -s ../../secret/authorized_keys "$tree/wallview/ssh/authorized_keys"
put_data links "$tree"
data_before=$(data_hash)
access_case links
expect "symbolic links to the files are refused, nothing is copied" \
	all 'absent etc/wpa_supplicant.conf' 'absent root/.ssh/authorized_keys' access_clean \
	'logged "golden access: no Wi-Fi from /data: /data/wallview/wpa_supplicant.conf is a symbolic link"' \
	'logged "golden access: no SSH keys from /data: /data/wallview/ssh/authorized_keys is a symbolic link"'

tree=$(data_tree dir-link)
mv "$tree/wallview/ssh" "$tree/keys"
ln -s ../keys "$tree/wallview/ssh"
put_data dir-link "$tree"
data_before=$(data_hash)
access_case dir-link
expect "a symbolic link in the directory path is refused; the other file is still copied" \
	all 'file_is etc/wpa_supplicant.conf "$WIFI_TEXT"' 'absent root/.ssh/authorized_keys' access_clean \
	'logged "golden access: no SSH keys from /data: /data/wallview/ssh is a symbolic link"'

tree=$(data_tree sizes)
head -c 65537 /dev/zero | tr '\0' '#' > "$tree/wallview/wpa_supplicant.conf"
head -c 65536 /dev/zero | tr '\0' '#' > "$tree/wallview/ssh/authorized_keys"
put_data sizes "$tree"
data_before=$(data_hash)
access_case sizes
expect "a file over 64 KiB is refused, one of exactly 64 KiB is copied" \
	all 'absent etc/wpa_supplicant.conf' '[ "$(sudo stat -c %s "$case_dir/root/.ssh/authorized_keys")" = 65536 ]' access_clean \
	'logged "golden access: no Wi-Fi from /data: /data/wallview/wpa_supplicant.conf is empty or larger than 65536 bytes"'

tree=$(data_tree odd)
: > "$tree/wallview/wpa_supplicant.conf"
rm "$tree/wallview/ssh/authorized_keys"
mkdir "$tree/wallview/ssh/authorized_keys"
put_data odd "$tree"
data_before=$(data_hash)
access_case odd
expect "an empty file and a directory in place of a file are refused" \
	all 'absent etc/wpa_supplicant.conf' 'absent root/.ssh/authorized_keys' access_clean \
	'logged "golden access: no Wi-Fi from /data: /data/wallview/wpa_supplicant.conf is empty"' \
	'logged "golden access: no SSH keys from /data: /data/wallview/ssh/authorized_keys is missing or not a regular file"'

tree=$work/data-tree-empty
rm -rf "$tree"
mkdir -p "$tree"
put_data empty "$tree"
data_before=$(data_hash)
access_case missing
expect "/data without wallview/: nothing copied, both logged" \
	all 'absent etc/wpa_supplicant.conf' 'absent root/.ssh/authorized_keys' access_clean \
	'logged "golden access: no Wi-Fi from /data: /data/wallview/wpa_supplicant.conf is missing"' \
	'logged "golden access: no SSH keys from /data: /data/wallview/ssh/authorized_keys is missing"'

sudo dd if=/dev/zero of="$P_CACHE" bs=$MIB seek=$DATA_SEEK count=64 conv=notrunc,fsync status=none
data_before=$(data_hash)
access_case no-fs
expect "no file system in the data area: the mount fails, the loop device is detached, golden goes on" \
	all 'absent etc/wpa_supplicant.conf' 'absent root/.ssh/authorized_keys' access_clean \
	'logged "golden access: /data does not mount read only, nothing is taken from /data"'

check "init takes golden's access from /data first in start_wifi, in golden only" \
	bash -c 'grep -A1 "^start_wifi() {" "$1" | tail -n 1 | grep -qx "[[:space:]]*\[ \"\$slot\" = golden \] && ab_golden_access"' sh "$INIT"
check "ab_golden_access is called nowhere else" [ "$(grep -c 'ab_golden_access' "$INIT")" = 1 ]

section "no counter write on the A/B path"
check "the counter sector is unchanged by every A/B case" [ "$(counter_sector)" = "$counter_before" ]
check "ab.sh never touches the counter, it only tells the operator the command" bash -c \
	'! sed "/^[[:space:]]*\"To stay in the rescue system: wallview-state --admin tries 99\"$/d" "$1" | grep -qiE "tries"' sh "$AB"
calls=$(grep -n 'write_tries' "$INIT" | grep -v 'write_tries() {' | sed 's/^[0-9]*:[[:space:]]*//')
expected_calls='[ "$slot" = primary ] && [ -z "$ab_present" ] && (sleep 60 && write_tries 0) &
write_tries "$tries"'
check "init writes the counter only in the loader stage and in the legacy rescue reset" [ "$calls" = "$expected_calls" ]
check "the loader stage write is inside the loader stage" \
	bash -c 'sed -n "/^if \[ \"\$stage\" = loader \]; then/,/^fi/p" "$1" | grep -q "write_tries \"\$tries\""' sh "$INIT"

section "summary"
echo "$passed passed, $failed failed"
if [ "$failed" -gt 0 ]; then
	printf 'failed: %s\n' "${failures[@]}"
	exit 1
fi
