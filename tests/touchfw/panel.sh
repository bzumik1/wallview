HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
T=$(mktemp -d)
FAILED=$T/failed
BIN=$T/bin
TOOL=$T/repo/tools/touchfw/panel-cstfw.sh
RUNNER=$T/repo/tools/touchfw/cstfw-run.sh
VENDOR=$T/images/vendor.img
CANDIDATE=$T/images/candidate.img
SECOND=$T/images/second.img
PATCHED=$T/images/patched.img
VENDOR_CHECKSUM=0x99630e41
export WALLVIEW_TOUCHFW_DIR="$T/local" WALLVIEW_TOUCHFW_PIN="$T/pin" WALLVIEW_AGENT=tester T

cleanup() {
	for panel in "$T"/panels/*; do
		[ -e "$panel" ] || continue
		chmod -R u+w "$panel" 2>/dev/null
		P=$panel
		stop_panel
		for part in data tmp; do
			! grep -q " $panel/$part " /proc/mounts 2>/dev/null || sudo umount "$panel/$part"
		done
	done
	rm -rf "$T"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

digest() {
	shasum -a 256 "$1" | cut -d' ' -f1
}

stub() {
	cat > "$BIN/$1"
	chmod +x "$BIN/$1"
}

build_tools() {
	mkdir -p "$BIN" "$T/repo/tools/touchfw" "$T/local" "$T/panels" "$T/images"
	python3 "$HERE/images.py" "$T/images"
	${CC:-cc} -O2 ${CFLAGS:-} -DSOURCE="\"$REPO/tools/touchfw/cstfw.c\"" -o "$T/local/cstfw" "$HERE/chip.c"
	digest "$T/local/cstfw" > "$T/pin"
	python3 - "$REPO/tools/touchfw" "$T/repo/tools/touchfw" "$(digest "$VENDOR")" <<'P'
import pathlib
import re
import sys

source, target, vendor = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3]
kernel = '''driver() {
	write_driver "$1"
	id=
	read -r id < "$DRIVER/$1"
	rm -f "$DRIVER/$1"
	[ "$id" = 1-005a ] || return
	if [ "$1" = unbind ]; then
		rm -f "$DRIVER/1-005a"
	elif [ ! -e "$P/no-bind" ]; then
		: > "$DRIVER/1-005a"
	fi
}

bound() {
'''


def replace(pattern, value, text):
    text, count = re.subn(pattern, lambda match: value, text, flags=re.M | re.S)
    assert count == 1, pattern
    return text


for name in ("cstfw-run.sh", "panel-cstfw.sh"):
    text = replace(r"^VENDOR_SHA=[0-9a-f]{64}$", f"VENDOR_SHA={vendor}", (source / name).read_text())
    if name == "cstfw-run.sh":
        text = replace(r"^ROOT=$", "ROOT=${P:?}", text)
        text = replace(r"^driver\(\) \{$", "write_driver() {", text)
        text = replace(r"^bound\(\) \{\n", kernel, text)
    (target / name).write_text(text)
    (target / name).chmod(0o755)
P
	ln -s "$(command -v "${TEST_SHELL:-sh}")" "$BIN/sh"
	if [ "${TEST_SHELL:-}" = busybox ]; then
		for applet in awk cat chmod cp cut date flock fuser grep mkdir mv od rm sed setsid sha256sum touch; do
			! busybox --list | grep -qx "$applet" || ln -s "$(command -v busybox)" "$BIN/$applet"
		done
	fi
	command -v flock > /dev/null || cp "${FALLBACKS:?flock is missing}/flock" "$BIN/flock"
	command -v setsid > /dev/null || cp "${FALLBACKS:?setsid is missing}/setsid" "$BIN/setsid"
	command -v fuser > /dev/null || stub fuser <<-'X'
		#!/bin/sh
		for file in /proc/[0-9]*/fd/*; do
			[ "$(readlink "$file" 2> /dev/null)" != "$1" ] || echo "$file" | cut -d/ -f3
		done | sort -u
	X
	SLEEP=$(command -v sleep)
	stub sleep <<-X
		#!/bin/sh
		[ "\$1" != 86400 ] || exec "$SLEEP" 86400
		exec "$SLEEP" 0.05
	X
	stub sync <<-X
		#!/bin/sh
		[ -e "\$P/stuck" ] || exit 0
		echo "\$\$" >> "\$P/stuck-pids"
		exec "$SLEEP" 600
	X
	stub limactl <<-'X'
		#!/bin/sh
		[ ! -e "$P/probe" ] || exec cp "$P/probe" "$8"
		echo "${10}" >> "$T/limactl-called"
		exit 1
	X
	stub pidof <<-'X'
		#!/bin/sh
		case $1 in
		cstfw) pgrep -f "^$P/tmp/cstfw\.(run|query)/cstfw( |\$)" ;;
		wallview-agent)
			[ ! -e "$P/on-pause" ] || sh "$P/on-pause"
			cat "$P/agent"
			;;
		*) exit 1 ;;
		esac
	X
	stub wallview-state <<-'X'
		#!/bin/sh
		[ -e "$P/on-trial" ]
	X
	stub wallview-boot <<-'X'
		#!/bin/sh
		case $1 in
		hold) echo $(($(cut -d. -f1 "$P/proc/uptime") + $2)) > "$P/run/wallview/no-reboot" ;;
		release) rm -f "$P/run/wallview/no-reboot" ;;
		esac
	X
	stub ssh <<-'X'
		#!/bin/sh
		for last; do :; done
		command=$(printf '%s' "$last" | sed "s|/tmp/|$P/tmp/|g; s|/data/wallview|$P/data/wallview|g; s|/sys/bus|$P/sys/bus|g")
		number=$(($(cat "$P/ssh-calls" 2>/dev/null || echo 0) + 1))
		echo "$number" > "$P/ssh-calls"
		[ "$(cat "$P/ssh-lost" 2>/dev/null)" != "before $number" ] || exit 255
		sh -c "$command"
		status=$?
		[ "$(cat "$P/ssh-lost" 2>/dev/null)" != "after $number" ] || exit 255
		exit "$status"
	X
	PATH=$BIN:$PATH
	export PATH
}

new_panel() {
	P=$T/panels/$1
	mkdir -p "$P/tmp" "$P/run/wallview" "$P/data/wallview" "$P/proc/sys/kernel/random" "$P/sys/bus/i2c/drivers/Hynitron-TS"
	echo "1000.00 0" > "$P/proc/uptime"
	echo "/dev/data /data ext4 rw,relatime 0 0" > "$P/proc/mounts"
	echo "console=null" > "$P/proc/cmdline"
	echo "boot0001-0000" > "$P/proc/sys/kernel/random/boot_id"
	: > "$P/sys/bus/i2c/drivers/Hynitron-TS/1-005a"
	cp "$VENDOR" "$P/chip"
	: > "$P/faults"
	: > "$P/trace"
	"$SLEEP" 86400 > /dev/null 2>&1 &
	echo $! > "$P/agent"
	mkdir "$P/proc/$!"
	echo wallview-agent > "$P/proc/$!/comm"
	LOCK=$P/tmp/wallview-panel.lock
	RUN=$P/tmp/cstfw.run
	DATA=$P/data/wallview
	CHIP_FILE=$P/chip CHIP_TRACE=$P/trace CHIP_FAULTS=$P/faults
	CHIP_DRIVER=$P/sys/bus/i2c/drivers/Hynitron-TS/1-005a
	export P CHIP_FILE CHIP_TRACE CHIP_FAULTS CHIP_DRIVER
}

stop_panel() {
	rm -f "$P/stuck"
	for pid in $(cat "$P/tmp/cstfw.run/pid" "$P/tmp/cstfw.run/writer" "$P/stuck-pids" 2>/dev/null) $(pidof cstfw); do
		! pgrep -f "$P|sleep (86400|600)" | grep -qx "$pid" || kill -9 "$pid" 2>/dev/null
	done
	{ kill -9 "$(cat "$P/agent")" && wait "$(cat "$P/agent")"; } 2>/dev/null
	true
}

reboot_panel() {
	rm -rf "$P/tmp" "$P/run/wallview"
	mkdir -p "$P/tmp" "$P/run/wallview"
	: > "$CHIP_DRIVER"
	echo "50.00 0" > "$P/proc/uptime"
	echo "boot0002-0000" > "$P/proc/sys/kernel/random/boot_id"
	kill -CONT "$(cat "$P/agent")"
}

manifest() {
	cat > "$1" <<-X
		name=$2
		image=$3
		sha256=$(digest "$3")
		checksum=$4
		predecessors=$5
		return_name=released
		return_image=${6:-$PATCHED}
		return_sha256=$(digest "${6:-$PATCHED}")
		return_checksum=${7:-0x42098f28}
		return_review=example-return-review
		return_approval=example-return-approval
		return_approved_writes=${9:-9}
		review=example-review
		approval=example-approval
		approved_writes=${8:-3}
	X
}

tool() {
	"$TOOL" root@panel "$@" > "$P/out" 2>&1
}

on_panel() {
	sh "$RUNNER" "$@" > "$P/out" 2>&1
}

bad() {
	echo "FAIL ${P##*/}: $1"
	sed 's/^/    /' "$P/out"
	echo "${P##*/}: $1" >> "$FAILED"
	[ -z "${FAIL_FAST:-}" ] || exit 1
}

expect() {
	want=$1
	shift
	"$@"
	got=$?
	[ "$got" = "$want" ] || bad "'$*' returned $got, expected $want"
}

check() {
	text=$1
	shift
	"$@" || bad "$text"
}

says() {
	grep -qF -- "$1" "$P/out" || bad "the output does not say: $1"
}

chip_holds() {
	cmp -s "$P/chip" "$1"
}

bound() {
	[ -e "$CHIP_DRIVER" ]
}

paused() {
	case $(ps -o state= -p "$(cat "$P/agent")") in T*) return 0 ;; esac
	return 1
}

free() {
	[ ! -d "$LOCK" ]
}

held() {
	[ "$(cat "$P/run/wallview/no-reboot" 2>/dev/null || echo 0)" -gt $(($(cut -d. -f1 "$P/proc/uptime") + 900)) ]
}

normal() {
	bound && ! paused
}

blocked() {
	! bound && paused && ! free && held
}

no_marks() {
	[ ! -e "$DATA/cstfw-failed" ] && [ ! -e "$DATA/cstfw-candidate" ] && [ ! -e "$P/tmp/cstfw-failed" ]
}

transfers() {
	wc -l < "$P/trace" | tr -d ' '
}

wait_for() {
	tries=0
	while ! "$@"; do
		tries=$((tries + 1))
		[ "$tries" -lt 200 ] || return 1
		"$SLEEP" 0.05
	done
}

no_writer() {
	! pidof cstfw > /dev/null && flock -n "$P/tmp/cstfw.alive" true
}

nothing_stuck() {
	[ -s "$P/stuck-pids" ] || return 1
	for pid in $(cat "$P/stuck-pids"); do
		! pgrep -f "sleep 600" | grep -qx "$pid" || return 1
	done
}

recovers() {
	expect 0 tool recover "$VENDOR" --erase-and-program
	check "recover did not write the vendor image" chip_holds "$VENDOR"
	check "recover did not restore normal operation" normal
}

finish() {
	if [ -e "$FAILED" ]; then
		echo "$(wc -l < "$FAILED" | tr -d ' ') checks failed"
		exit 1
	fi
	echo "$1"
}
