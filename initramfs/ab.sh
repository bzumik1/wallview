AB_CMDLINE=/proc/cmdline
AB_MODEL=/proc/device-tree/model
AB_UPTIME=/proc/uptime
AB_RUN=/run
AB_DEV=/dev
AB_NEWROOT=/newroot
AB_KMSG=/dev/kmsg
AB_SYSRQ=/proc/sysrq-trigger
AB_GUARD=/bin/wallview-guard
AB_STATE=/bin/wallview-state
AB_PANEL_MODEL="Sonoff NSPanel Pro"
AB_MODE_WAIT=95
AB_MODE_POLLS=1000
AB_ROOTFS_OFFSET=$((64 * 1048576))
AB_EROFS_MAGIC=e0f5e1e2
AB_TTY=/dev/tty0
AB_SSH_WAIT=60
AB_GOLDEN_TIMEOUT=300
AB_RECORD_WAIT=300
AB_RECORD_POLL=30
AB_LOG_WAIT=90
AB_ETC=/etc
AB_HOME=/root
AB_DATA_MOUNT=/run/wallview-data
AB_DATA_OFFSET=$((320 * 1048576))
AB_DATA_OPTIONS=ro,noload,nodev,nosuid,noexec,errors=remount-ro
AB_DATA_LIMIT=65536
AB_OS_REG7=0xff01021c
AB_REBOOT_MODE=/sys/kernel/reboot/mode

ab_present=""
ab_slot=""
ab_test=""
ab_rescue=""
ab_failure=""
ab_partition=""
ab_metadata=""
ab_guard_running=""
ab_guard_started=""
ab_guard_pid=""
ab_mode=none
ab_problem=""
ab_data_loop=""
ab_data_path=""
ab_access_problem=""

ab_log() {
	echo "<14>wallview-init: $*" 2>/dev/null >> "$AB_KMSG"
}

ab_restart_mode() {
	case $(devmem "$AB_OS_REG7" 32 2>/dev/null) in
	0x575654??)
		if echo warm 2>/dev/null > "$AB_REBOOT_MODE"; then
			ab_log "open boot chain: only a planned restart goes through the RK809"
		else
			ab_log "open boot chain: $AB_REBOOT_MODE cannot be written"
		fi
		;;
	esac
}

ab_confirm_chain() {
	case $(devmem "$AB_OS_REG7" 32 2>/dev/null) in
	0x575654??) devmem "$AB_OS_REG7" 32 0 && ab_log "open boot chain confirmed by the rescue system" ;;
	esac
}

ab_read_cmdline() {
	ab_tokens=$(tr -s ' \t\n' '\n\n\n' < "$AB_CMDLINE")
	ab_present=""
	ab_slot=""
	ab_failure=""
	ab_test=""
	ab_rescue=""
	if printf '%s\n' "$ab_tokens" | grep -q '^rauc\.slot='; then
		ab_present=yes
		ab_value=$(printf '%s\n' "$ab_tokens" | sed -n 's/^rauc\.slot=//p' | head -n 1)
		case "$ab_value" in
		A | B) ab_slot=$ab_value ;;
		*) ab_failure="invalid rauc.slot=$ab_value" ;;
		esac
	fi
	printf '%s\n' "$ab_tokens" | grep -qx 'wallview\.test=1' && ab_test=yes
	grep -qw "wallview.rescue=1" "$AB_CMDLINE" && ab_rescue=yes
	return 0
}

ab_slot_partition_name() {
	case "$ab_slot" in
	A) echo stback ;;
	B) echo system ;;
	esac
}

ab_start_guard() {
	if [ "$(tr -d '\0' < "$AB_MODEL" 2>/dev/null)" != "$AB_PANEL_MODEL" ]; then
		ab_log "the device tree is not the panel's: the guard is not started"
		return 0
	fi
	if [ ! -x "$AB_GUARD" ]; then
		[ -n "$ab_failure" ] || ab_failure="the guard $AB_GUARD is missing"
		return 0
	fi
	ab_guard_started=$(cut -d' ' -f1 "$AB_UPTIME")
	"$AB_GUARD" &
	ab_guard_pid=$!
	ab_guard_running=yes
}

ab_start_feeder() {
	if [ -z "$ab_present" ]; then
		start_watchdog
		return
	fi
	ab_start_guard
}

ab_partitions_found() {
	[ -n "$ab_present" ] || return 0
	ab_metadata=$(find_partition metadata | head -n 1)
	[ -n "$ab_metadata" ] || return 1
	[ -n "$ab_slot" ] || return 0
	ab_partition=$(find_partition "$(ab_slot_partition_name)" | head -n 1)
	[ -n "$ab_partition" ]
}

ab_has_erofs() {
	[ -n "$1" ] || return 1
	[ "$(dd if="$AB_DEV/$1" bs=1 skip=$((AB_ROOTFS_OFFSET + 1024)) count=4 2>/dev/null | od -An -t x4 | tr -d ' ')" = "$AB_EROFS_MAGIC" ]
}

ab_adopted_legacy() {
	[ -n "$ab_slot" ] || return 1
	ab_status=$("$AB_STATE" status 2>/dev/null)
	printf '%s\n' "$ab_status" | grep -qx 'record=valid' || return 1
	printf '%s\n' "$ab_status" | grep -qx "slot_$(echo "$ab_slot" | tr AB ab)_version=" || return 1
	ab_has_erofs "$primary"
}

ab_reconcile() {
	ab_dry_run=""
	[ -z "$ab_test" ] || ab_dry_run=--dry-run
	if ab_output=$("$AB_STATE" $ab_dry_run reconcile 2>&1); then
		ab_log "reconcile done${ab_dry_run:+ as a dry run (wallview.test=1)}"
	else
		ab_log "reconcile failed, the boot continues: $(printf '%s' "$ab_output" | tr '\n' ' ' | head -c 400)"
	fi
}

ab_wait_mode() {
	ab_mode=none
	if [ -z "$ab_guard_running" ]; then
		ab_log "no guard was started: not waiting for its mode"
		return 0
	fi
	ab_deadline=$(awk -v start="$ab_guard_started" -v wait="$AB_MODE_WAIT" 'BEGIN { printf "%.2f", start + wait }')
	ab_polls=0
	ab_why=""
	while [ ! -s "$AB_RUN/wallview-guard.mode" ]; do
		if [ "$ab_polls" -ge "$AB_MODE_POLLS" ]; then
			ab_why="after $AB_MODE_POLLS polls"
			break
		fi
		if ! awk -v now="$(cut -d' ' -f1 "$AB_UPTIME")" -v deadline="$ab_deadline" 'BEGIN { exit !(now < deadline) }'; then
			ab_why="$AB_MODE_WAIT s after the guard started"
			break
		fi
		sleep 0.1
		ab_polls=$((ab_polls + 1))
	done
	if [ -s "$AB_RUN/wallview-guard.mode" ]; then
		ab_mode=$(head -n 1 "$AB_RUN/wallview-guard.mode")
		ab_log "guard mode: $ab_mode"
	else
		ab_log "no guard mode $ab_why"
	fi
}

ab_reboot_rule() {
	if "$AB_STATE" is-trial > /dev/null 2>&1; then
		case "$ab_mode" in
		trial | test | deadman) return 0 ;;
		esac
		ab_reboot "slot $ab_slot is on trial and the guard mode is $ab_mode, a trial never runs without its deadline"
	fi
	case "$ab_mode" in
	feeder | trial | test | deadman) ;;
	*) ab_log "the guard does not feed the watchdog (mode $ab_mode) and slot $ab_slot is not on trial: the boot continues" ;;
	esac
}

ab_halt() {
	while :; do
		sleep 1
	done
}

ab_reboot() {
	ab_log "rebooting: $1"
	[ -z "$ab_guard_pid" ] || kill -9 "$ab_guard_pid" 2>/dev/null
	save_log basic failed-start 3
	reboot -f
	echo b 2>/dev/null > "$AB_SYSRQ"
	ab_halt
}

ab_failed_start() {
	ab_reboot "failed start: $1"
}

ab_mount_rootfs() {
	if ! ab_has_erofs "$ab_partition"; then
		ab_problem="no EROFS at 64 MiB of the slot partition ${ab_partition:-(not found)}"
		return 1
	fi
	if ! ab_loop=$(losetup -f); then
		ab_problem="no free loop device"
		return 1
	fi
	if ! losetup -r -o "$AB_ROOTFS_OFFSET" "$ab_loop" "$AB_DEV/$ab_partition"; then
		ab_problem="losetup of $ab_partition failed"
		return 1
	fi
	mkdir -p "$AB_NEWROOT"
	if ! mount -t erofs -o ro "$ab_loop" "$AB_NEWROOT"; then
		losetup -d "$ab_loop"
		ab_problem="the EROFS of $ab_partition does not mount"
		return 1
	fi
	if [ ! -x "$AB_NEWROOT/sbin/init" ]; then
		umount "$AB_NEWROOT"
		losetup -d "$ab_loop"
		ab_problem="the rootfs of $ab_partition has no /sbin/init"
		return 1
	fi
}

ab_boot() {
	[ -z "$ab_failure" ] || ab_failed_start "$ab_failure"
	if ab_adopted_legacy; then
		ab_log "slot $ab_slot holds an adopted legacy image: the legacy path with the rootfs in cache"
		ab_wait_mode
		ab_reboot_rule
		switch_to_rootfs
		return 1
	fi
	ab_reconcile
	ab_wait_mode
	ab_reboot_rule
	if [ -n "$ab_rescue" ]; then
		ab_log "wallview.rescue=1: staying in the rescue system"
		return 1
	fi
	if ab_mount_rootfs; then
		enter_rootfs
		ab_problem="switch_root did not run"
	fi
	ab_failed_start "$ab_problem"
}

ab_golden_value() {
	sed -n "s/^$1=//p" "$AB_RUN/golden-repair.out" | head -n 1
}

ab_screen() {
	dmesg -n 1 2>/dev/null
	printf '\033[2J\033[H\033[9;0]\n WallView rescue system\n\n %s\n\n %s\n' "$1" "$2" 2>/dev/null > "$AB_TTY"
}

ab_golden_screen() {
	ab_log "golden stays in the rescue system: $1"
	ab_screen "$1" "The panel stays in the rescue system."
}

ab_wait_ssh() {
	ab_waited=0
	while [ ! -e "$AB_RUN/wallview-ssh" ]; do
		if [ "$ab_waited" -ge "$AB_SSH_WAIT" ]; then
			ab_log "SSH did not start within $AB_SSH_WAIT s, the golden repair runs anyway"
			return 0
		fi
		sleep 1
		ab_waited=$((ab_waited + 1))
	done
}

ab_wait_log() {
	ab_waited=0
	while [ ! -e "$AB_RUN/wallview-log3" ]; do
		if [ "$ab_waited" -ge "$AB_LOG_WAIT" ]; then
			ab_log "the 60 s log was not saved within $AB_LOG_WAIT s, the golden log overwrites log slot 3"
			return 0
		fi
		sleep 1
		ab_waited=$((ab_waited + 1))
	done
}

ab_uptime() {
	cut -d. -f1 "$AB_UPTIME"
}

ab_golden_repair() {
	"$AB_STATE" golden-repair $1 > "$AB_RUN/golden-repair.out" 2> "$AB_RUN/golden-repair.err" &
	ab_repair_pid=$!
	(sleep "$AB_GOLDEN_TIMEOUT" && kill -9 "$ab_repair_pid" 2>/dev/null) &
	ab_timer_pid=$!
	wait "$ab_repair_pid"
	ab_repair_status=$?
	kill "$ab_timer_pid" 2>/dev/null
	ab_decision=$(ab_golden_value decision)
	ab_action=$(ab_golden_value action)
	ab_log "golden decision ${ab_decision:-none}, action ${ab_action:-none}, source $(ab_golden_value source), exit $ab_repair_status"
}

ab_record_unread() {
	[ -z "$ab_test" ] || return 1
	[ "$ab_decision" = read-error ] || { [ -n "$ab_waiting" ] && [ -z "$ab_decision" ]; }
}

ab_golden_decided() {
	ab_waiting=""
	ab_record_deadline=$(($(ab_uptime) + AB_RECORD_WAIT))
	ab_golden_repair
	while ab_record_unread; do
		ab_left=$((ab_record_deadline - $(ab_uptime)))
		if [ "$ab_left" -le 0 ]; then
			ab_log "the state record copy stays unreadable: golden decides by the other copy"
			ab_golden_repair --unreadable-copy
			return 0
		fi
		if [ -z "$ab_waiting" ]; then
			ab_waiting=yes
			ab_log "a state record copy cannot be read: golden reads it again for $ab_left s"
			ab_screen "A state record copy cannot be read. In about $(((ab_left + 59) / 60)) minutes the panel starts a slot that the other copy calls good, if there is one." \
				"To stay in the rescue system: wallview-state --admin tries 99"
		fi
		[ "$ab_left" -le "$AB_RECORD_POLL" ] || ab_left=$AB_RECORD_POLL
		sleep "$ab_left"
		ab_golden_repair
	done
}

ab_golden() {
	ab_wait_ssh
	ab_golden_decided
	if [ "$ab_repair_status" = 0 ]; then
		if [ -n "$ab_test" ]; then
			ab_log "wallview.test=1: golden only reports its decision, no reboot"
			return 0
		fi
		ab_wait_log
		ab_log "rebooting after the golden repair"
		ab_confirm_chain
		save_log basic golden-repair 3
		sync
		reboot -f
		echo b 2>/dev/null > "$AB_SYSRQ"
		ab_halt
	fi
	if [ "$ab_repair_status" = 137 ]; then
		ab_golden_screen "The repair did not finish within $((AB_GOLDEN_TIMEOUT / 60)) minutes."
		return 0
	fi
	ab_message=$(ab_golden_value message)
	if [ -n "$ab_message" ]; then
		ab_golden_screen "$ab_message"
	elif [ "$ab_action" != rescue-only ]; then
		ab_golden_screen "The repair failed: $(tr '\n' ' ' < "$AB_RUN/golden-repair.err" | head -c 300)"
	elif [ -n "$ab_waiting" ]; then
		ab_golden_screen "No slot is started: $ab_decision."
	fi
}

ab_data_mount() {
	if [ -z "$primary" ]; then
		ab_access_problem="the cache partition was not found"
		return 1
	fi
	if ! ab_data_loop=$(losetup -f); then
		ab_access_problem="no free loop device"
		return 1
	fi
	if ! losetup -r -o "$AB_DATA_OFFSET" "$ab_data_loop" "$AB_DEV/$primary"; then
		ab_access_problem="losetup of the data area in $primary failed"
		return 1
	fi
	mkdir -p "$AB_DATA_MOUNT"
	if ! mount -t ext4 -o "$AB_DATA_OPTIONS" "$ab_data_loop" "$AB_DATA_MOUNT"; then
		losetup -d "$ab_data_loop"
		ab_access_problem="/data does not mount read only"
		return 1
	fi
}

ab_data_unmount() {
	if ! umount "$AB_DATA_MOUNT"; then
		ab_log "golden access: /data could not be unmounted, it stays mounted read only"
		return 0
	fi
	losetup -d "$ab_data_loop" || ab_log "golden access: the loop device of /data could not be detached"
}

ab_data_file() {
	ab_data_path=$AB_DATA_MOUNT
	for ab_part in $(printf '%s' "$1" | tr / ' '); do
		ab_data_path=$ab_data_path/$ab_part
		if [ -L "$ab_data_path" ]; then
			ab_access_problem="/data/${ab_data_path#"$AB_DATA_MOUNT"/} is a symbolic link"
			return 1
		fi
	done
	if [ ! -f "$ab_data_path" ]; then
		ab_access_problem="/data/$1 is missing or not a regular file"
		return 1
	fi
}

ab_data_copy() {
	ab_data_file "$1" || return 1
	rm -f "$2.new"
	if ! (umask 077 && head -c $((AB_DATA_LIMIT + 1)) "$ab_data_path" > "$2.new"); then
		rm -f "$2.new"
		ab_access_problem="/data/$1 cannot be read"
		return 1
	fi
	ab_size=$(wc -c < "$2.new")
	if [ "$ab_size" -eq 0 ] || [ "$ab_size" -gt "$AB_DATA_LIMIT" ]; then
		rm -f "$2.new"
		ab_access_problem="/data/$1 is empty or larger than $AB_DATA_LIMIT bytes"
		return 1
	fi
	mv "$2.new" "$2"
}

ab_golden_access() {
	[ -z "$ab_present" ] || return 0
	ab_need_wifi=""
	ab_need_keys=""
	[ -f "$AB_ETC/wpa_supplicant.conf" ] || ab_need_wifi=yes
	[ -f "$AB_HOME/.ssh/authorized_keys" ] || ab_need_keys=yes
	if [ -z "$ab_need_wifi$ab_need_keys" ]; then
		ab_log "golden access: built-in Wi-Fi and SSH keys, /data is not read"
		return 0
	fi
	if ! ab_data_mount; then
		ab_log "golden access: $ab_access_problem, nothing is taken from /data"
		return 0
	fi
	if [ -n "$ab_need_wifi" ]; then
		if ab_data_copy wallview/wpa_supplicant.conf "$AB_ETC/wpa_supplicant.conf"; then
			ab_log "golden access: Wi-Fi from /data"
		else
			ab_log "golden access: no Wi-Fi from /data: $ab_access_problem"
		fi
	fi
	if [ -n "$ab_need_keys" ]; then
		if ! mkdir -p "$AB_HOME/.ssh" || ! chmod 0700 "$AB_HOME/.ssh"; then
			ab_log "golden access: no SSH keys from /data: $AB_HOME/.ssh cannot be created"
		elif ab_data_copy wallview/ssh/authorized_keys "$AB_HOME/.ssh/authorized_keys"; then
			ab_log "golden access: SSH keys from /data"
		else
			ab_log "golden access: no SSH keys from /data: $ab_access_problem"
		fi
	fi
	ab_data_unmount
}
