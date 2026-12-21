#!/bin/sh

overlay=$(cd "$(dirname "$0")/../../buildroot/board/wallview/rootfs-overlay" && pwd)
export WALLVIEW_STORAGE_LIB=$overlay/usr/lib/wallview/storage
work=$(mktemp -d) || exit 1
trap 'rm -rf "$work"' EXIT
export WALLVIEW_HEALTH_ROOT=$work PATH=$work:$PATH
sed '/^command=\${1:-}/,$d' "$overlay/usr/sbin/wallview-health" > "$work/health"
. "$work/health"
mkdir -p "$DATA" "$STATE" "$ROOT/proc" || exit 1
cat > "$work/fsync" <<'SYNC'
#!/bin/sh
[ ! -e "$WALLVIEW_HEALTH_ROOT/full" ]
SYNC
chmod +x "$work/fsync"
fail() { echo "FAIL $*" >&2; exit 1; }
transition() { return 0; }
announce() { :; }
agent_age() { AGENT_AGE=100; }
chromium_configured() { return 1; }
WIFI=ok
ENGINE=webkit
BROWSER_UP=yes
STALE=no
DRM_STUCK=no
HUNG=no
DRY_RUN=yes
MANUAL=0
touch "$BOOT_COMPLETE"
healthy() {
	echo /dev/loop1 > "$STORAGE_READY"
	echo "/dev/loop1 /data ext4 rw 0 0" > "$ROOT/proc/mounts"
	rm -f "$STORAGE_FAILED" "$work/full" "$STATE/validated"
}
BOOTED=A
probe() {
	if [ "$1" = record ]; then
		[ "$record" != unreadable ] || return 1
		PROBE_OUT=$work/record
		printf 'booted=%s\nrecord=%s\nmanual_good=%s\nslot_a_status=%s\n' "$fixture_boot" "$record" "$MANUAL_FLAG" "$slot" > "$PROBE_OUT"
		return
	fi
	shift 2
	"$@"
}
guard_pids() {
	guard_check=$((guard_check + 1))
	[ "$NOW" -ge "$guard_start" ] && [ "$guard_check" != "$lost_check" ]
}
sample() {
	NOW=$1
	echo "$NOW.00 0.00" > "$ROOT/proc/uptime"
	guard_check=0
	validate_slot
	if [ "$2" = passed ]; then
		[ -f "$STATE/validated" ] || fail "$scenario still blocked at $NOW"
	else
		[ ! -f "$STATE/validated" ] || fail "$scenario promoted early at $NOW"
	fi
}
for scenario in unreadable late-guard invalid unknown-format unknown-slot wrong-boot missing-manual sample-guard first-final last-final; do
	healthy
	drop trial_since
	record=valid
	fixture_boot=A
	slot=trial
	MANUAL_FLAG=0
	lost_check=0
	guard_start=0
	[ "$scenario" = late-guard ] && guard_start=190
	sample 100 waiting
	if [ "$scenario" != late-guard ]; then
		[ "$(cat "$STATE/trial_since")" = 100 ] || fail "$scenario missing initial sample"
	fi
	case $scenario in
	unreadable) record=unreadable; echo read > "$STORAGE_FAILED" ;;
	invalid | unknown-format) record=$scenario ;;
	unknown-slot) slot=unknown ;;
	wrong-boot) fixture_boot=B ;;
	missing-manual) MANUAL_FLAG= ;;
	sample-guard) lost_check=1 ;;
	esac
	sample 130 waiting
	case $scenario in
	first-final) lost_check=2 ;;
	last-final) lost_check=3 ;;
	*) [ ! -e "$STATE/trial_since" ] || fail "$scenario retained time at 130"; lost_check=0 ;;
	esac
	record=valid
	slot=trial
	fixture_boot=A
	MANUAL_FLAG=0
	rm -f "$STORAGE_FAILED"
	sample 160 waiting
	lost_check=0
	case $scenario in
	late-guard | first-final | last-final)
		[ ! -e "$STATE/trial_since" ] || fail "$scenario retained time at 160"
		sample 190 waiting
		sample 220 waiting
		sample 250 passed ;;
	*)
		sample 190 waiting
		sample 220 passed ;;
	esac
done
healthy
guard_pids() { return 0; }
for fault in missing absent ro full failed replaced; do
	healthy
	rm -f "$STATE/trial_since"
	NOW=100
	judge_trial
	[ -f "$STATE/trial_since" ] || fail "healthy probe $STORAGE_WHY"
	case $fault in
	missing) rm "$STORAGE_READY" ;;
	absent) : > "$ROOT/proc/mounts" ;;
	ro) echo "/dev/loop1 /data ext4 ro 0 0" > "$ROOT/proc/mounts" ;;
	full) touch "$work/full" ;;
	failed) echo read > "$STORAGE_FAILED" ;;
	replaced) echo "/dev/loop2 /data ext4 rw 0 0" > "$ROOT/proc/mounts" ;;
	esac
	NOW=160
	judge_trial
	[ ! -e "$STATE/trial_since" ] && [ ! -e "$STATE/validated" ] || fail "$fault accepted"
	healthy
	NOW=190
	judge_trial
	NOW=220
	judge_trial
	[ ! -e "$STATE/validated" ] || fail "$fault did not reset the interval"
	NOW=250
	judge_trial
	[ -e "$STATE/validated" ] || fail "$fault did not recover"
done
healthy
rm -f "$STATE/trial_since"
NOW=100
judge_trial
probe() {
	shift 2
	"$@" || return 1
	echo "/dev/loop1 /data ext4 ro 0 0" > "$ROOT/proc/mounts"
}
NOW=160
judge_trial
[ ! -e "$STATE/validated" ] && [ ! -e "$STATE/trial_since" ] || fail "read-only at mark-good"
probe() { shift 2; "$@"; }
healthy
echo "600.00 0.00" > "$ROOT/proc/uptime"
mark_good
[ ! -e "$STATE/validated" ] || fail "trial deadline missed"
WIFI=slow
echo read > "$STORAGE_FAILED"
trial_failing || fail "failed plus ready"
case $TRIAL_WHY in
*"storage failed (read), Wi-Fi slow"*) ;;
*) fail "lost reasons $TRIAL_WHY" ;;
esac
healthy
ENGINE=chromium
echo /dev/mmcblk0p9 > "$USERDATA_READY"
echo "/dev/mmcblk0p9 /userdata ext4 ro 0 0" >> "$ROOT/proc/mounts"
storage_failing || fail "accepted read-only profile"
for reason in fsck read data flag format; do
	echo "$reason" > "$USERDATA_FAILED"
	userdata_unavailable || fail "$reason blocked WebKit"
done
for reason in foreign restart partition mount mountpoint unknown; do
	echo "$reason" > "$USERDATA_FAILED"
	userdata_unavailable && fail "$reason accepted WebKit"
done
echo "Trial storage checks passed"
