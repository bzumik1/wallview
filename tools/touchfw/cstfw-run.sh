#!/bin/sh
ROOT=
VENDOR_SHA=0496946b4abe9cf9ad1760011570614d2612c88614cd72fdc75b92b5ac4cbbf1
VENDOR_CHECKSUM=0x99630e41
DRIVER=$ROOT/sys/bus/i2c/drivers/Hynitron-TS
LOCK=$ROOT/tmp/wallview-panel.lock
RUN=$ROOT/tmp/cstfw.run
QUERY=$ROOT/tmp/cstfw.query
ALIVE=$ROOT/tmp/cstfw.alive
PAUSED=$ROOT/tmp/cstfw.agent-pids
SPARE_MARK=$ROOT/tmp/cstfw-failed
SPARE_HISTORY=$ROOT/tmp/cstfw-writes.log
DATA=$ROOT/data/wallview
MARK=$DATA/cstfw-failed
CANDIDATE=$DATA/cstfw-candidate
RECOVERY=$DATA/cstfw-recovery
HISTORY=$DATA/cstfw-writes.log
LOGS=$DATA/cstfw-logs
NO_REBOOT=$ROOT/run/wallview/no-reboot
OWNER="touch controller flash"
HOLD_SECONDS=14400
SLOT_HOLD_SECONDS=900
WRITE_LIMIT=2
LOADER_LIMIT=3
HANG_MINUTES=5
CHECKSUM_PATTERN='0x[0-9a-f]{8}'

fail() {
	echo "$1" >&2
	exit "${2:-2}"
}

field() {
	sed -n "s/^$2=//p" "$1" 2>/dev/null
}

same() {
	[ "$(sha256sum "$1" 2>/dev/null | cut -d' ' -f1)" = "$2" ]
}

equal() {
	[ -s "$1" ] && [ "$(cat "$1")" = "$(cat "$2" 2>/dev/null)" ]
}

trailer_checksum() {
	od -An -t x1 -j 7676 -N 4 "$1" 2>/dev/null | awk 'NF == 4 { print "0x" $4 $3 $2 $1 }'
}

field_is() {
	[ "$(grep -c "^$2=" "$1")" = 1 ] && grep -qE "^$2=($3)\$" "$1" || fail "$1: $2 is missing, repeated or not valid"
}

check_manifest() {
	[ -s "$1" ] || fail "$1: no manifest"
	field_is "$1" name '[A-Za-z0-9._-]+'
	field_is "$1" image '.+'
	field_is "$1" sha256 '[0-9a-f]{64}'
	field_is "$1" checksum "$CHECKSUM_PATTERN"
	field_is "$1" predecessors "$CHECKSUM_PATTERN( $CHECKSUM_PATTERN)*"
	field_is "$1" return_image '.+'
	field_is "$1" return_sha256 '[0-9a-f]{64}'
	field_is "$1" return_checksum "$CHECKSUM_PATTERN"
	field_is "$1" review '.*[^ ].*'
	field_is "$1" approval '.*[^ ].*'
	field_is "$1" approved_writes '[1-9][0-9]?'
	if [ "$(field "$1" return_sha256)" != "$VENDOR_SHA" ]; then
		field_is "$1" return_review '.*[^ ].*'
		field_is "$1" return_approval '.*[^ ].*'
		field_is "$1" return_approved_writes '[1-9][0-9]?'
	fi
	[ "$(field "$1" sha256)" != "$VENDOR_SHA" ] || fail "$1: the vendor image needs no manifest"
	[ "$(field "$1" sha256)" != "$(field "$1" return_sha256)" ] || fail "$1: the image is its own return image"
}

running() {
	{ [ -e "$ALIVE" ] && ! flock -n -s "$ALIVE" true; } || pidof cstfw > /dev/null
}

claim_chip() {
	touch "$ALIVE" 2>/dev/null || fail "cannot write $ALIVE: free some space in /tmp"
	exec 9>> "$ALIVE"
	tries=0
	while ! flock -n 9 || pidof cstfw > /dev/null; do
		tries=$((tries + 1))
		[ "$tries" -lt 4 ] || fail "the chip is in use, nothing started: 'state' shows by what and what to do" 75
		sleep 1
	done
	rm -rf "$QUERY"
}

chip_pids() {
	live=$(pidof cstfw)
	holders=$(fuser "$ALIVE" 2>/dev/null)
	writer=$(cat "$RUN/writer" 2>/dev/null)
	if [ -z "$live" ] && [ -n "$writer" ]; then
		for pid in $holders; do [ "$pid" != "$writer" ] || live=$pid; done
	fi
	echo ${live:-$holders}
}

writing() {
	[ ! -s "$RUN/rc" ] && [ ! -d "$QUERY" ] || return 1
	[ -z "$(pidof cstfw)" ] || return 0
	for pid in $(fuser "$ALIVE" 2>/dev/null); do
		[ "$pid" != "$(cat "$RUN/pid" 2>/dev/null)" ] || return 0
	done
	return 1
}

seconds_since() {
	echo $(($(date +%s) - $(date -r "$1" +%s 2>/dev/null || date +%s)))
}

owner() {
	cat "$LOCK/owner" 2>/dev/null
}

ours() {
	case "$(owner)" in "$OWNER"*) return 0 ;; esac
	return 1
}

take_lock() {
	fresh=yes
	if ! mkdir "$LOCK" 2>/dev/null; then
		[ -n "$(owner)" ] || sleep 2
		if ours; then
			fresh=no
			return
		fi
		[ -z "$(owner)" ] || fail "the panel lock is held by: $(owner); ask its holder, then run this again" 75
		echo "taking over a panel lock without an owner"
		mkdir -p "$LOCK"
	fi
	date '+%Y-%m-%dT%H:%M:%S%z' > "$LOCK/since"
	echo "$OWNER · ${LABEL:-by hand}" > "$LOCK/owner"
}

unlock() {
	mv "$LOCK" "$LOCK.$$" && rm -rf "$LOCK.$$"
}

need_session() {
	ours || fail "no session is open here (panel lock: $(owner)): run session-begin"
	[ -z "${LABEL:-}" ] || [ "$(owner)" = "$OWNER · $LABEL" ] ||
		fail "the session belongs to: $(owner); set WALLVIEW_AGENT to its name if it is yours" 75
	slot_write || hold_reboots || fail "cannot hold the reboots of the health supervisor"
}

uptime_seconds() {
	cut -d. -f1 "$ROOT/proc/uptime"
}

seconds_left() {
	until=$(cat "$1" 2>/dev/null)
	case $until in '' | *[!0-9]*) until=0 ;; esac
	echo $((until - $(uptime_seconds)))
}

hold_left() {
	seconds_left "$NO_REBOOT"
}

slot_hold() {
	left=$(hold_left)
	[ "$left" -gt 0 ] && [ "$left" -le "$SLOT_HOLD_SECONDS" ] && ! equal "$NO_REBOOT" "$LOCK/hold"
}

slot_write() {
	slot_hold || [ "$(seconds_left "$LOCK/slot-hold")" -gt 0 ]
}

hold_reboots() {
	! slot_hold || cp "$NO_REBOOT" "$LOCK/slot-hold" 2>/dev/null
	wallview-boot hold "$HOLD_SECONDS" 2>/dev/null
	if [ "$(hold_left)" -le "$SLOT_HOLD_SECONDS" ]; then
		mkdir -p "${NO_REBOOT%/*}" 2>/dev/null
		{ echo $(($(uptime_seconds) + HOLD_SECONDS)) > "$NO_REBOOT"; } 2>/dev/null
	fi
	cp "$NO_REBOOT" "$LOCK/hold" 2>/dev/null
	[ "$(hold_left)" -gt "$SLOT_HOLD_SECONDS" ]
}

release_reboots() {
	if ! slot_write; then
		wallview-boot release
		return
	fi
	slot_hold || cp "$LOCK/slot-hold" "$NO_REBOOT"
	echo "a slot write may still run: its hold on reboots is kept"
}

update_running() {
	slot_write || [ -e "$DATA/update-pending" ] ||
		grep -qE ' (/run/wallview/bundle|/run/rauc/[^ ]*) ' "$ROOT/proc/mounts"
}

driver() {
	echo 1-005a > "$DRIVER/$1"
}

bound() {
	[ -e "$DRIVER/1-005a" ]
}

unbind_driver() {
	bound || return 0
	driver unbind
	! bound || echo "the touch driver could not be unbound"
}

bind_driver() {
	bound || driver bind
	bound || { echo "the touch driver could not be bound"; return 1; }
}

is_agent() {
	[ "$(cat "$ROOT/proc/$1/comm" 2>/dev/null)" = wallview-agent ]
}

pause_agent() {
	pids=
	for pid in $(cat "$PAUSED" 2>/dev/null) $(pidof wallview-agent); do
		is_agent "$pid" || continue
		case " $pids " in *" $pid "*) ;; *) pids="$pids $pid" ;; esac
	done
	echo "$pids" > "$PAUSED"
	for pid in $pids; do kill -STOP "$pid" 2>/dev/null; done
}

resume_agent() {
	for pid in $(cat "$PAUSED" 2>/dev/null) $(pidof wallview-agent); do
		is_agent "$pid" && kill -CONT "$pid" 2>/dev/null
	done
	rm -f "$PAUSED"
}

failed() {
	[ -e "$MARK" ] || [ -e "$SPARE_MARK" ]
}

failed_text() {
	text=$(cat "$SPARE_MARK" 2>/dev/null)
	[ -n "$text" ] || text=$(cat "$MARK" 2>/dev/null)
	echo "${text:-unknown failure}"
}

mark() {
	{ mkdir -p "$DATA" && echo "$1" > "$MARK"; } 2>/dev/null
	sync
	if [ "$(cat "$MARK" 2>/dev/null)" = "$1" ]; then
		rm -f "$SPARE_MARK"
		return 0
	fi
	echo "$1" > "$SPARE_MARK"
	echo "$MARK cannot be written, the mark is only in /tmp"
	return 1
}

clear_mark() {
	rm -f "$MARK" "$SPARE_MARK" 2>/dev/null
	sync
	[ ! -e "$MARK" ] || echo "$MARK cannot be removed: remove it when /data can be written again"
}

keep_candidate() {
	cp "$1" "$CANDIDATE.new" 2>/dev/null && mv "$CANDIDATE.new" "$CANDIDATE" && sync && equal "$1" "$CANDIDATE"
}

drop_candidate() {
	rm -f "$CANDIDATE" 2>/dev/null
	[ ! -e "$CANDIDATE" ] || echo "$CANDIDATE cannot be removed: remove it when /data can be written again"
}

record() {
	[ ! -s "$SPARE_HISTORY" ] || { cat "$SPARE_HISTORY" >> "$HISTORY" && rm -f "$SPARE_HISTORY"; } 2>/dev/null
	line="$(date -u +%Y-%m-%dT%H:%M:%SZ) boot=$(cut -c1-8 "$ROOT/proc/sys/kernel/random/boot_id") run=$run $*"
	{ echo "$line" >> "$HISTORY"; } 2>/dev/null && sync && return 0
	echo "$HISTORY cannot be written, the entry is only in /tmp"
	echo "$line" >> "$SPARE_HISTORY"
	return 1
}

count() {
	cat "$HISTORY" "$SPARE_HISTORY" 2>/dev/null | awk -v what="$1" -v sha="${2:-}" '
		$4 == "launch" && !($3 in kind) { runs[++n] = $3; kind[$3] = substr($5, 6); image[$3] = substr($6, 8); rc[$3] = "none" }
		$4 == "result" { rc[$3] = substr($5, 4) }
		END {
			for (i = 1; i <= n; i++) {
				run = runs[i]
				if (kind[run] == "rehearsal") continue
				unwritten = rc[run] == 2 || rc[run] == 3 || rc[run] == 5
				if (image[run] == sha && !unwritten) writes++
				if (rc[run] == 0 && rc[run] != "none") {
					failures = unreached = 0
					recovered = kind[run] == "recover"
				} else if (kind[run] == "recover" && rc[run] == 5) unreached++
				else if (kind[run] == "recover" && !unwritten) failures++
			}
			print (what == "writes" ? writes : what == "failures" ? failures : what == "unreached" ? unreached : recovered) + 0
		}'
}

check_recover_limit() {
	failures=$(count failures)
	unreached=$(count unreached)
	echo "recover runs since the last verified write: $failures failed (limit $WRITE_LIMIT), $unreached did not reach the boot loader (limit $LOADER_LIMIT)"
	if [ "$failures" -ge "$WRITE_LIMIT" ]; then
		reason="$failures recover runs failed: read their logs in $LOGS, get an independent review and the owner's decision"
	elif [ "$unreached" -ge $((LOADER_LIMIT + 2)) ]; then
		reason="the boot loader was not reached in $unreached runs: get an independent review and the owner's decision"
	elif [ "$unreached" -ge "$LOADER_LIMIT" ]; then
		reason="the boot loader was not reached in $unreached runs: check the reset line and the bus, power-cycle the panel with the owner's consent, then two more runs"
	else
		return
	fi
	[ "$1" = --override-limit ] || fail "stopped before the write: $reason. Then run recover again with --override-limit"
	echo "limit overridden: $reason"
}

verified() {
	grep -qx "$VENDOR_SHA  image.bin" "$1/SHA256SUMS" 2>/dev/null &&
		grep -q "^${2:-[0-9a-f]*}  cstfw\$" "$1/SHA256SUMS" &&
		grep -q "  cstfw-run.sh\$" "$1/SHA256SUMS" &&
		(cd "$1" && sha256sum -c SHA256SUMS) > /dev/null 2>&1
}

stored() {
	verified "$RECOVERY" "${PIN:-}" && { [ -x "$RECOVERY/cstfw" ] || { chmod 755 "$RECOVERY/cstfw" 2>/dev/null && sync; }; }
}

store_recovery() {
	stored && equal "$1/SHA256SUMS" "$RECOVERY/SHA256SUMS" && return
	rm -rf "$RECOVERY.new"
	mkdir -p "$RECOVERY.new" && cp "$1/cstfw" "$1/cstfw-run.sh" "$1/image.bin" "$1/SHA256SUMS" "$RECOVERY.new/" &&
		chmod 755 "$RECOVERY.new/cstfw" && sync && verified "$RECOVERY.new" || return 1
	[ ! -d "$RECOVERY" ] || { rm -rf "$RECOVERY.old" && mv "$RECOVERY" "$RECOVERY.old"; }
	mv "$RECOVERY.new" "$RECOVERY" && sync && stored && rm -rf "$RECOVERY.old"
}

start_runner() {
	kind=$1
	current=$2
	image=$3
	tools=$4
	manifest=$5
	run=$(date -u +%Y%m%dT%H%M%SZ)-$$
	[ ! -d "$RUN" ] || [ -s "$RUN/rc" ] || archive_log unfinished
	rm -rf "$RUN" "$RUN.new"
	mkdir "$RUN.new" && cp "$tools/cstfw-run.sh" "$RUN.new/" && echo "$run" > "$RUN.new/id" ||
		fail "cannot prepare $RUN: free some space in /tmp"
	image_sha=
	writer_sha=
	if [ "$kind" != rehearsal ]; then
		cp "$tools/cstfw" "$RUN.new/cstfw" && chmod +x "$RUN.new/cstfw" && cp "$image" "$RUN.new/image.bin" ||
			fail "cannot prepare $RUN: free some space in /tmp"
		[ -z "$manifest" ] || cp "$manifest" "$RUN.new/manifest" || fail "cannot prepare $RUN: free some space in /tmp"
		writer_sha=$(sed -n 's/  cstfw$//p' "$tools/SHA256SUMS")
		case $kind in
		candidate) image_sha=$(field "$manifest" sha256) ;;
		return) image_sha=$(field "$manifest" return_sha256) ;;
		*) image_sha=$VENDOR_SHA ;;
		esac
	fi
	mv "$RUN.new" "$RUN"
	rm -rf "$ROOT"/tmp/cstfw.in.*
	setsid sh "$RUN/cstfw-run.sh" run "$kind" "$current" "$image_sha" "$writer_sha" < /dev/null > /dev/null 2>&1 &
	echo "run $run started: $kind"
}

archive_log() {
	{ mkdir -p "$LOGS" && cp "$RUN/log" "$LOGS/$(cat "$RUN/id")-$1.log"; } 2>/dev/null
}

prepare_write() {
	if ! hold_reboots; then
		echo "runner: cannot hold the reboots of the health supervisor"
		[ "$kind" = recover ] || return 1
	fi
	started="running since $(date) ($kind)"
	[ "$kind" != rehearsal ] || started="REHEARSAL $started"
	mark "$started" || [ "$kind" = recover ] || return 1
	[ "$kind" = candidate ] || return 0
	[ ! -e "$CANDIDATE" ] || cp "$CANDIDATE" "$RUN/previous" || return 1
	marked=yes
	keep_candidate "$RUN/manifest" || { echo "runner: cannot write $CANDIDATE"; return 1; }
}

no_update_started() {
	[ "$kind" = recover ] || ! update_running || { echo "runner: an update or a slot write has started"; return 1; }
}

check_write() {
	[ "$kind" != rehearsal ] || return 0
	same "$RUN/image.bin" "$1" || { echo "runner: the image does not have its sha256"; return 1; }
	same "$RUN/cstfw" "$2" || { echo "runner: the writer does not have its sha256"; return 1; }
	case "$("$RUN/cstfw" 2>&1)" in usage:*) ;; *) echo "runner: the writer does not run here"; return 1 ;; esac
	if [ "$kind" = candidate ] && ! stored; then
		echo "runner: the recovery files in $RECOVERY are not intact"
		return 1
	fi
}

rehearse_writer() {
	echo "rehearsal ($1): no I2C device is opened, nothing is written"
	case $1 in
	hang) exec sleep 86400 ;;
	die) sleep 1; kill -9 $$ ;;
	*) sleep 1; echo "rehearsal: page 3 not acknowledged"; exit 1 ;;
	esac
}

write_chip() {
	case $kind in
	rehearsal) rehearse_writer "$current" & ;;
	recover) "$RUN/cstfw" flash "$RUN/image.bin" --recover --erase-and-program & ;;
	*) "$RUN/cstfw" flash "$RUN/image.bin" --current-checksum "$current" --erase-and-program & ;;
	esac
	writer=$!
	echo "$writer" > "$RUN/writer"
	while kill -0 "$writer" 2>/dev/null; do
		[ "$(hold_left)" -gt "$SLOT_HOLD_SECONDS" ] || hold_reboots
		sleep 1
	done
	wait "$writer"
}

settle_verified() {
	if [ "$kind" = candidate ]; then
		clear_mark
		echo "runner: candidate on the chip; driver unbound, agent paused, lock kept until return or recover"
		return
	fi
	checksum=$VENDOR_CHECKSUM
	[ "$kind" != return ] || checksum=$(field "$RUN/manifest" return_checksum)
	echo "$checksum" > "$LOCK/proven"
	drop_candidate
	clear_mark
	bind_driver
	resume_agent
}

settle_unwritten() {
	[ ! -e "$RUN/proven" ] || mv "$RUN/proven" "$LOCK/proven"
	if [ "$marked" = yes ]; then
		if [ -s "$RUN/previous" ]; then keep_candidate "$RUN/previous"; else drop_candidate; fi
	fi
	if [ "$had_mark" = yes ]; then mark "$old_mark"; else clear_mark; fi
	if [ "$troubled" = yes ]; then
		echo "runner: nothing written, but a failed write or a candidate is still on the chip: driver unbound, agent paused, lock kept"
		return
	fi
	[ "$was_bound" = no ] || bind_driver
	resume_agent
}

run_writer() {
	trap '' HUP INT TERM PIPE
	kind=$1
	current=$2
	{ flock -n 9; } 2>/dev/null || exit 2
	echo $$ > "$RUN/pid"
	exec >> "$RUN/log" 2>&1
	run=$(cat "$RUN/id")
	had_mark=no
	troubled=no
	was_bound=no
	marked=no
	failed && had_mark=yes troubled=yes
	[ -e "$CANDIDATE" ] && troubled=yes
	bound && was_bound=yes
	old_mark=$(failed_text)
	echo "runner: $run $kind, driver bound: $was_bound, earlier failure or candidate: $troubled"
	rc=2
	if prepare_write; then
		pause_agent
		unbind_driver
		if no_update_started && check_write "$3" "$4" &&
			{ record launch "kind=$kind" "sha256=$3" || [ "$kind" = rehearsal ] || [ "$3" = "$VENDOR_SHA" ]; }; then
			[ "$kind" = rehearsal ] || [ ! -e "$LOCK/proven" ] || mv "$LOCK/proven" "$RUN/proven"
			write_chip
			rc=$?
		fi
	fi
	if [ "$rc" = 0 ] && ! grep -q '^cstfw: done and verified' "$RUN/log"; then
		echo "runner: the writer returned 0 without its success line; treated as failed"
		rc=6
	fi
	case $kind-$rc in *-2 | *-3 | *-5 | rehearsal-*) ;; *) touch "$LOCK/wrote" ;; esac
	case $rc in
	0) settle_verified ;;
	2 | 3 | 5) settle_unwritten ;;
	*)
		ended="FAILED rc $rc $(date) ($kind)"
		[ "$kind" != rehearsal ] || ended="REHEARSAL $ended"
		mark "$ended"
		;;
	esac
	record result "rc=$rc"
	archive_log "$kind-rc$rc"
	rm -f "$RUN/image.bin"
	echo "$rc" > "$RUN/rc.new" && mv "$RUN/rc.new" "$RUN/rc"
	exit 0
}

query() {
	mkdir "$QUERY" && cp "$RECOVERY/cstfw" "$QUERY/cstfw" && chmod +x "$QUERY/cstfw" || return 1
	was_bound=no
	bound && was_bound=yes
	unbind_driver >&2
	"$QUERY/cstfw" "$@"
	result=$?
	if [ "$result" = 0 ] && [ -n "${4:-}" ]; then
		echo "the driver stays unbound so that nothing wakes the chip: boot-check next" >&2
	elif [ "$was_bound" = yes ]; then
		bind_driver >&2
	fi
	rm -rf "$QUERY"
	return "$result"
}

check_watch() {
	case "${1:-x}${2:-x}" in *[!0-9]*) fail "watch needs <0-1000 ms> <1-120 s>" ;; esac
	[ "$1" -le 1000 ] && [ "$2" -ge 1 ] && [ "$2" -le 120 ] || fail "watch needs <0-1000 ms> <1-120 s>"
	case ${3:-} in '' | 0xd105) ;; *) fail "watch sends no command except 0xd105" ;; esac
}

chip_checksum() {
	stored || fail "the recovery files are not intact: run session-begin again"
	output=$(query boot-checksum) || fail "$output
the chip does not answer: repeat this command, then recover"
	echo "$output" | sed -n 's/^a008 .*(checksum \(0x[0-9a-f]*\), vendor.*/\1/p'
}

session_begin() {
	update_running && fail "an update or a slot write is running or waiting for its restart: wait until it has finished"
	wallview-state is-trial > /dev/null 2>&1 && fail "this slot is on trial and may restart by itself: wait until it is marked good"
	grep -qw wallview.test=1 "$ROOT/proc/cmdline" && fail "this is a test boot that restarts by itself"
	awk '$2 == "/data" && $4 ~ /^rw/ { found = 1 } END { exit !found }' "$ROOT/proc/mounts" ||
		fail "/data is not mounted read-write"
	verified "$1" "${PIN:-}" || fail "the uploaded recovery files do not have their pinned sha256"
	take_lock
	[ "$fresh" = yes ] || need_session
	if ! hold_reboots || ! store_recovery "$1"; then
		[ "$fresh" = no ] || { release_reboots; unlock; }
		fail "the reboots could not be held or the recovery files not be stored in $RECOVERY: no session opened"
	fi
	if [ "$fresh" = yes ] && { failed || [ -e "$CANDIDATE" ]; }; then
		pause_agent
		unbind_driver
		echo "a failed write or a candidate is on the chip: driver unbound, agent paused"
	fi
	rm -rf "$1"
	echo "session open: $(owner); recovery files stored in $RECOVERY"
}

ready_to_write() {
	need_session
	! failed || fail "a write failed earlier ($(failed_text)): only recover may touch the chip"
	! update_running || fail "an update or a slot write is running: wait until it has finished"
	stored || fail "the recovery files are not intact or hold another writer than the pinned one: run session-begin again"
}

need_approved_write() {
	approved=$(field "$1" "$3")
	used=$(count writes "$2")
	echo "$4: $used of $approved approved writes used"
	[ "$used" -lt "$approved" ] || fail "no approved write of $4 is left: a new approval goes into the manifest; recover needs none"
}

need_approved_return() {
	[ "$(field "$1" return_sha256)" = "$VENDOR_SHA" ] ||
		need_approved_write "$1" "$(field "$1" return_sha256)" return_approved_writes "the return image"
}

flash_vendor() {
	echo "$1" | grep -qxE "$CHECKSUM_PATTERN" || fail "the current checksum is missing or not valid"
	ready_to_write
	start_runner vendor "$1" "$RECOVERY/image.bin" "$RECOVERY" ""
}

flash_candidate() {
	ready_to_write
	check_manifest "$1/manifest"
	same "$1/image.bin" "$(field "$1/manifest" sha256)" || fail "the image does not have the sha256 of its manifest"
	[ "$(trailer_checksum "$1/image.bin")" = "$(field "$1/manifest" checksum)" ] ||
		fail "the image does not have the checksum of its manifest"
	case " $(field "$1/manifest" predecessors) " in
	*" $2 "*) ;;
	*) fail "the manifest does not allow this image over $2" ;;
	esac
	need_approved_write "$1/manifest" "$(field "$1/manifest" sha256)" approved_writes "candidate $(field "$1/manifest" name)"
	need_approved_return "$1/manifest"
	start_runner candidate "$2" "$1/image.bin" "$RECOVERY" "$1/manifest"
}

return_image() {
	ready_to_write
	check_manifest "$1/manifest"
	same "$1/image.bin" "$(field "$1/manifest" return_sha256)" || fail "the return image does not have the sha256 of the manifest"
	[ "$(trailer_checksum "$1/image.bin")" = "$(field "$1/manifest" return_checksum)" ] ||
		fail "the return image does not have the checksum of the manifest"
	current=$VENDOR_CHECKSUM
	if [ -e "$CANDIDATE" ]; then
		[ "$(field "$CANDIDATE" sha256)" = "$(field "$1/manifest" sha256)" ] ||
			fail "the candidate on the chip is $(field "$CANDIDATE" name): use its manifest"
		current=$(field "$CANDIDATE" checksum)
	elif [ "$(field "$1/manifest" return_sha256)" = "$VENDOR_SHA" ]; then
		fail "no candidate is on the chip and the return image is the vendor image: nothing to return"
	elif [ "$(count writes "$(field "$1/manifest" sha256)")" = 0 ] && [ "$(count recovered)" = 0 ]; then
		fail "the candidate of this manifest was never written and the last verified write was not a recover: nothing to return from"
	fi
	need_approved_return "$1/manifest"
	start_runner return "$current" "$1/image.bin" "$RECOVERY" "$1/manifest"
}

recover() {
	files=
	! verified "$1" "${PIN:-}" || files=$1
	for stored_files in "$RECOVERY" "$RECOVERY.new" "$RECOVERY.old"; do
		[ -n "$files" ] || ! verified "$stored_files" || files=$stored_files
	done
	[ -n "$files" ] || fail "no intact recovery files, neither uploaded nor stored in $RECOVERY: build the pinned writer on the Mac, then recover again"
	echo "using $files"
	check_recover_limit "${2:-}"
	update_running && echo "WARNING: an update or a slot write is running or waiting for its restart; do not restart the panel until this has finished"
	wallview-state is-trial > /dev/null 2>&1 && echo "WARNING: this slot is on trial and may restart the panel by itself; run state after this and recover again if it did"
	previous=$(owner)
	take_lock
	new="$OWNER · ${LABEL:-by hand}"
	if [ "$fresh" = no ] && [ "$previous" != "$new" ]; then
		echo "taking over the session of: $previous"
		run=takeover
		record takeover "by=$new" "from=$previous"
	fi
	[ -z "${LABEL:-}" ] || echo "$new" > "$LOCK/owner"
	[ "$files" != "$1" ] || store_recovery "$files" || echo "the recovery files could not be stored in $RECOVERY"
	start_runner recover "" "$files/image.bin" "$files" ""
}

release_candidate() {
	need_session
	! failed || fail "a write failed earlier ($(failed_text)): only recover may touch the chip"
	[ -e "$CANDIDATE" ] || fail "no candidate is on the chip"
	checksum=$(chip_checksum) || exit 2
	[ "$checksum" = "$(field "$CANDIDATE" checksum)" ] ||
		fail "the chip holds ${checksum:-an unknown image}, not the candidate: recover"
	bind_driver || exit 1
	run=release
	record release "sha256=$(field "$CANDIDATE" sha256)"
	echo "driver bound to the candidate; the agent stays paused and the lock is kept until return or recover"
}

session_end() {
	need_session
	if [ ! -s "$LOCK/proven" ]; then
		! failed || fail "a write failed ($(failed_text)): recover first, or touch-lost when recovery has finally failed"
		[ ! -e "$CANDIDATE" ] || fail "a candidate is on the chip: return first, or recover when it does not answer"
	fi
	if [ -e "$LOCK/wrote" ]; then
		checksum=$(chip_checksum) || exit 2
		[ "$checksum" = "$VENDOR_CHECKSUM" ] || [ "$checksum" = "$(cat "$LOCK/proven" 2>/dev/null)" ] ||
			fail "the chip holds ${checksum:-an unknown image}, neither the vendor nor the return image: recover first"
		echo "the chip holds $checksum"
	fi
	bind_driver || fail "the session stays open: repeat session-end; if that does not help, restart the panel with the owner's consent" 1
	drop_candidate
	clear_mark
	resume_agent
	release_reboots
	[ ! -d "$RUN" ] || [ -s "$RUN/rc" ] || archive_log unfinished
	rm -rf "$RUN"
	unlock && echo "session closed"
}

touch_lost() {
	need_session
	if failed; then
		lost=$(failed_text)
	else
		[ -e "$CANDIDATE" ] || fail "no failed write and no candidate: touch-lost is only for a recovery that has finally failed"
		lost="the candidate $(field "$CANDIDATE" name) is still on the chip"
	fi
	case $lost in REHEARSAL*) fail "this was a rehearsal: use rehearse clear" ;; esac
	[ "$(count failures)" -gt 0 ] || [ "$(count unreached)" -gt 0 ] ||
		fail "no recover has failed since the last verified write: recover first"
	unbind_driver
	mark "TOUCH LOST $(date): $lost"
	resume_agent
	release_reboots
	unlock && echo "touch is lost: driver unbound, mark kept, agent resumed, panel free; recover stays possible"
}

rehearse() {
	need_session
	[ ! -e "$CANDIDATE" ] || fail "a candidate is on the chip: no rehearsal"
	if failed; then
		case "$(failed_text)" in REHEARSAL*) ;; *) fail "a real write failed: only recover may touch the chip" ;; esac
	fi
	if [ "$1" = clear ]; then
		bind_driver || fail "the rehearsal is not cleared: repeat rehearse clear" 1
		clear_mark
		resume_agent
		echo "rehearsal cleared, the chip was never written"
		return
	fi
	stored || fail "the recovery files are not intact or hold another writer than the pinned one: run session-begin again"
	start_runner rehearsal "$1" "" "$RECOVERY" ""
}

show_chip_use() {
	pids=$(chip_pids)
	if [ -z "$pids" ]; then
		echo "it has just ended"
		echo "next: state"
	elif writing; then
		echo "write in progress: the log last grew $(seconds_since "$RUN/log") s ago"
		echo "next: follow; only if the log has not grown for $HANG_MINUTES minutes: kill -9 $pids on the panel, then recover"
	else
		echo "chip in use: a command that writes nothing has run for $(seconds_since "$QUERY") s"
		echo "next: wait; only after $HANG_MINUTES minutes: kill -9 $pids on the panel, then state"
	fi
	echo "if state still shows a process after kill -9: restart the panel with the owner's consent, then recover"
}

state() {
	if failed; then echo "failed write: $(failed_text)"; else echo "failed write: none"; fi
	if [ -e "$CANDIDATE" ]; then
		echo "candidate on the chip: $(field "$CANDIDATE" name) $(field "$CANDIDATE" checksum)"
	else
		echo "candidate on the chip: none"
	fi
	if [ -d "$LOCK" ]; then echo "panel lock: $(owner) since $(cat "$LOCK/since" 2>/dev/null)"; else echo "panel lock: free"; fi
	if bound; then echo "touch driver: bound"; else echo "touch driver: not bound"; fi
	if pidof wallview-touch > /dev/null; then echo "touch resampling: running"; else echo "touch resampling: not running"; fi
	if [ -s "$PAUSED" ]; then echo "agent paused:$(cat "$PAUSED")"; else echo "agent paused: no"; fi
	left=$(hold_left)
	if [ "$left" -gt 0 ]; then echo "reboots held for: $left s"; else echo "reboots held: no"; fi
	if ! verified "$RECOVERY"; then
		echo "recovery files on the panel: missing or not intact"
	elif ! verified "$RECOVERY" "${PIN:-}"; then
		echo "recovery files on the panel: intact, with another writer than the pinned one; recover works, session-begin replaces them"
	elif [ ! -x "$RECOVERY/cstfw" ]; then
		echo "recovery files on the panel: intact, but the writer is not executable; session-begin or recover repairs this"
	else
		echo "recovery files on the panel: intact"
	fi
	echo "recover runs since the last verified write: $(count failures) failed, $(count unreached) without the boot loader"
	if [ -d "$RUN" ]; then echo "last run: $(cat "$RUN/id" 2>/dev/null) rc $(cat "$RUN/rc" 2>/dev/null || echo none)"; fi
	if running; then
		show_chip_use
		exit 5
	fi
	echo "chip not in use"
	first=
	ours || first="session-begin <vendor image>, then "
	if failed; then
		case "$(failed_text)" in
		REHEARSAL*) echo "next: ${first}rehearse clear, or recover <vendor image> --erase-and-program" ;;
		*) echo "next: recover <vendor image> --erase-and-program" ;;
		esac
		exit 1
	fi
	if [ -e "$CANDIDATE" ]; then
		echo "next: ${first}return <manifest> --erase-and-program, or recover <vendor image> --erase-and-program when it does not answer"
		exit 4
	fi
	! ours || echo "next: session-end when the work is done"
	exit 0
}

follow() {
	[ -d "$RUN" ] || fail "no flash run on the panel" 96
	waited=0
	while [ ! -s "$RUN/rc" ]; do
		if ! running && [ ! -s "$RUN/rc" ]; then
			cat "$RUN/log" 2>/dev/null
			fail "the runner ended without a result" 98
		fi
		waited=$((waited + 1))
		[ "$waited" -le 300 ] || fail "no result after 300 s" 97
		sleep 1
	done
	cat "$RUN/log"
	exit "$(cat "$RUN/rc")"
}

main() {
	action=${1:-}
	[ $# -eq 0 ] || shift
	case $action in
	state | follow) "$action" ;;
	manifest) check_manifest "$1" ;;
	checksum) trailer_checksum "$1" ;;
	run) run_writer "$@" ;;
	esac
	case $action in state | follow | manifest | checksum | run) exit ;; esac
	trap '' HUP INT TERM PIPE
	case $action in
	session-begin) claim_chip; session_begin "$1" ;;
	flash-vendor) claim_chip; flash_vendor "$1" ;;
	flash-candidate) claim_chip; flash_candidate "$1" "$2" ;;
	return) claim_chip; return_image "$1" ;;
	recover)
		[ "${1:-}" != --override-limit ] || set -- "$RECOVERY" --override-limit
		claim_chip
		recover "${1:-$RECOVERY}" "${2:-}"
		;;
	info | boot-check | boot-checksum) claim_chip; ready_to_write; query "$action" ;;
	watch) check_watch "$@"; claim_chip; ready_to_write; query watch "$@" ;;
	release) claim_chip; release_candidate ;;
	session-end) claim_chip; session_end ;;
	touch-lost) claim_chip; touch_lost ;;
	rehearse)
		case "${1:-}" in fail | hang | die | clear) ;; *) fail "rehearse needs fail, hang, die or clear" ;; esac
		claim_chip
		rehearse "$1"
		;;
	*) fail "usage: cstfw-run.sh state|follow|recover [--override-limit]|touch-lost|session-end|release|rehearse <fail|hang|die|clear>" ;;
	esac
}

main "$@"
