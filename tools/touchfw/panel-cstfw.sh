#!/bin/sh
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
DIR=${WALLVIEW_TOUCHFW_DIR:-$REPO/local/touchfw}
RUNNER=$HERE/cstfw-run.sh
WRITER=$DIR/cstfw
CC=${WALLVIEW_TOUCHFW_CC:-build/br/host/bin/aarch64-none-linux-gnu-gcc}
PIN_FILE=${WALLVIEW_TOUCHFW_PIN:-$HERE/cstfw.sha256}
VENDOR_SHA=0496946b4abe9cf9ad1760011570614d2612c88614cd72fdc75b92b5ac4cbbf1
SSH="ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3"
LABEL=$(printf '%s' "${WALLVIEW_AGENT:-}" | tr -d "'")
SELF=$0

usage() {
	cat >&2 <<EOF
usage: $0 build
       $0 root@<panel> session-begin <vendor image>
       $0 root@<panel> info|boot-check|boot-checksum
       $0 root@<panel> watch <0-1000 ms> <1-120 s> [0xd105]
       $0 root@<panel> flash <vendor image or manifest> <current checksum> --erase-and-program
       $0 root@<panel> return <manifest> --erase-and-program
       $0 root@<panel> recover <vendor image> --erase-and-program [--override-limit]
       $0 root@<panel> release|session-end|touch-lost
       $0 root@<panel> rehearse fail|hang|die|clear
       $0 root@<panel> follow|state
WALLVIEW_AGENT must name the session, except for build, recover, follow and state
EOF
	exit 2
}

fail() {
	echo "$1" >&2
	exit "${2:-2}"
}

sha() {
	shasum -a 256 "$1" 2>/dev/null | cut -d' ' -f1
}

field() {
	sed -n "s/^$2=//p" "$1"
}

manifest_path() {
	case $(field "$1" "$2") in
	/*) field "$1" "$2" ;;
	*) echo "$(cd "$(dirname "$1")" && pwd)/$(field "$1" "$2")" ;;
	esac
}

build() {
	mkdir -p "$DIR"
	rm -f "$WRITER.new"
	limactl shell wallview -- bash -c '"$HOME/$3" -O2 -Wall -Wextra -Werror -o "$1" "$2"' \
		_ "$WRITER.new" "$HERE/cstfw.c" "$CC"
	[ -s "$WRITER.new" ] || fail "cstfw was not built" 1
	mv "$WRITER.new" "$WRITER"
	echo "built $WRITER"
	echo "sha256 $(sha "$WRITER")"
	if [ "$(sha "$WRITER")" = "$PIN" ]; then
		echo "this is the pinned writer"
	else
		echo "not the pinned writer: after its review, put this sha256 into $PIN_FILE and commit it"
	fi
}

writer_ready() {
	[ -n "$PIN" ] && [ "$(sha "$WRITER")" = "$PIN" ]
}

need_writer() {
	[ -n "$PIN" ] || fail "no writer is pinned in $PIN_FILE: run '$SELF build', have it reviewed, commit its sha256"
	writer_ready || fail "$WRITER is missing or not the pinned one: run '$SELF build'"
}

need_vendor_image() {
	[ "$(sha "$1")" = "$VENDOR_SHA" ] || fail "$1 is not the vendor image (sha256 $VENDOR_SHA)"
}

remote() {
	$SSH "$PANEL" "LABEL='$LABEL' PIN='$PIN' sh -s -- $*" < "$RUNNER"
}

put() {
	$SSH "$PANEL" "mkdir -p $IN && cat > $IN/$2" < "$1"
}

put_recovery_files() {
	sums=$(printf '%s  cstfw\n%s  cstfw-run.sh\n%s  image.bin' "$PIN" "$(sha "$RUNNER")" "$VENDOR_SHA")
	put "$WRITER" cstfw && put "$RUNNER" cstfw-run.sh && put "$1" image.bin &&
		$SSH "$PANEL" "echo '$sums' > $IN/SHA256SUMS" < /dev/null
}

note() {
	{ mkdir -p "$DIR" && echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) ${LABEL:-by hand}: $*" >> "$DIR/writes.log"; } 2>/dev/null ||
		echo "could not write $DIR/writes.log" >&2
}

recover_command() {
	echo "$SELF $PANEL recover '$(cat "$DIR/vendor-image" 2>/dev/null || echo '<vendor image>')' --erase-and-program"
}

show_state() {
	remote state && st=0 || st=$?
	[ "$st" != 255 ] || echo "the panel does not answer over ssh, its state is unknown: try again, do not cut its power" >&2
	return "$st"
}

follow() {
	log=$(remote follow) && rc=0 || rc=$?
	printf '%s\n' "$log"
	case $rc in
	0) echo "written and verified" ;;
	2 | 3 | 5) echo "nothing was written in this run (rc $rc)" >&2 ;;
	96) return 96 ;;
	97 | 255)
		echo "no result yet, the write may still run on the panel; next: $SELF $PANEL follow" >&2
		return "$rc"
		;;
	*) echo "THE WRITE FAILED or its runner was lost (rc $rc)" >&2 ;;
	esac
	note "result rc=$rc"
	{ mkdir -p "$DIR/logs" && printf '%s\n' "$log" > "$DIR/logs/$(date -u +%Y%m%dT%H%M%SZ)-$$-rc$rc.log"; } 2>/dev/null ||
		echo "could not keep the log in $DIR/logs" >&2
	return "$rc"
}

launch() {
	note "launch $1 sha256=$2"
	shift 2
	remote "$@" && started=0 || started=$?
	if [ "$started" = 255 ]; then
		fail "connection lost at the start: the write may run; next: $SELF $PANEL follow, then $SELF $PANEL state" 255
	elif [ "$started" != 0 ]; then
		note "not started rc=$started"
		exit "$started"
	fi
	follow && rc=0 || rc=$?
}

check_candidate_files() {
	image=$(manifest_path "$1" image)
	back=$(manifest_path "$1" return_image)
	[ "$(sha "$back")" = "$(field "$1" return_sha256)" ] || fail "$back is missing or not the return image of the manifest"
	[ "$(sh "$RUNNER" checksum "$back")" = "$(field "$1" return_checksum)" ] || fail "$back does not have the return_checksum of the manifest"
}

flash() {
	need_writer
	case $2 in 0x | 0x*[!0-9a-fA-F]* | 0x?????????*) fail "the current checksum must be 0x and 1-8 hex digits" ;; 0x*) ;; *) usage ;; esac
	current=$(printf '0x%08x' "$2")
	if [ "$(sha "$1")" = "$VENDOR_SHA" ]; then
		launch vendor "$VENDOR_SHA" flash-vendor "$current"
		return
	fi
	sh "$RUNNER" manifest "$1" || fail "$1 is neither the vendor image nor a valid manifest"
	check_candidate_files "$1"
	[ "$(sha "$image")" = "$(field "$1" sha256)" ] || fail "$image is missing or not the image of the manifest"
	put "$image" image.bin && put "$1" manifest || fail "upload failed, nothing started" 1
	launch candidate "$(field "$1" sha256)" flash-candidate "$IN" "$current"
}

return_image() {
	need_writer
	sh "$RUNNER" manifest "$1" || exit 2
	check_candidate_files "$1"
	put "$back" image.bin && put "$1" manifest || fail "upload failed, nothing started" 1
	launch return "$(field "$1" return_sha256)" return "$IN"
	case $rc in
	0 | 97 | 255) ;;
	2) echo "the return write did not start, the reason is above; correct it and repeat, or: $(recover_command)" >&2 ;;
	*) echo "the return image is not on the chip; next, as a separate decision: $(recover_command)" >&2 ;;
	esac
}

recover() {
	need_vendor_image "$1"
	if writer_ready; then
		put_recovery_files "$1" && up=0 || up=$?
		[ "$up" != 255 ] || fail "ssh failed during the upload, nothing started: run this again" 255
		[ "$up" = 0 ] || echo "upload failed, trying the recovery files stored on the panel" >&2
	else
		echo "no pinned writer on this machine, trying the recovery files stored on the panel" >&2
	fi
	launch recover "$VENDOR_SHA" recover "$IN" "${2:-}"
}

session_begin() {
	need_writer
	need_vendor_image "$1"
	put_recovery_files "$1" || fail "upload failed, no session opened" 1
	remote session-begin "$IN" || exit $?
	{ echo "$(cd "$(dirname "$1")" && pwd)/$(basename "$1")" > "$DIR/vendor-image"; } 2>/dev/null || true
	note "session-begin"
}

confirmed() {
	[ "$1" = --erase-and-program ] || usage
}

PIN=$(sed -n 's/^\([0-9a-f]\{64\}\).*/\1/p' "$PIN_FILE" 2>/dev/null | head -1)
if [ "${1:-}" = build ]; then
	[ $# -eq 1 ] || usage
	build
	exit
fi
[ $# -ge 2 ] || usage
PANEL=$1
CMD=$2
IN=/tmp/cstfw.in.$$.$(date +%s)
shift 2
rc=0
case $CMD in
state | follow | recover) ;;
*) [ -n "$LABEL" ] || fail "set WALLVIEW_AGENT to the name of this agent or person: it names the session" ;;
esac
case $CMD in
state)
	[ $# -eq 0 ] || usage
	show_state && exit 0 || exit $?
	;;
follow)
	[ $# -eq 0 ] || usage
	follow && rc=0 || rc=$?
	;;
info | boot-check | boot-checksum)
	[ $# -eq 0 ] || usage
	need_writer
	remote "$CMD" && exit 0 || exit $?
	;;
watch)
	[ $# -ge 2 ] && [ $# -le 3 ] || usage
	case "$*" in *[!0-9a-fx\ ]*) usage ;; esac
	need_writer
	remote watch "$@" && exit 0 || exit $?
	;;
release | session-end | touch-lost)
	[ $# -eq 0 ] || usage
	remote "$CMD" || exit $?
	note "$CMD"
	;;
rehearse)
	[ $# -eq 1 ] || usage
	case $1 in
	clear) remote rehearse clear && exit 0 || exit $? ;;
	fail | hang | die) launch "rehearsal of $1" none rehearse "$1" ;;
	*) usage ;;
	esac
	;;
session-begin)
	[ $# -eq 1 ] && [ -f "$1" ] || usage
	session_begin "$1"
	;;
flash)
	[ $# -eq 3 ] && [ -f "$1" ] || usage
	confirmed "$3"
	flash "$1" "$2"
	;;
return)
	[ $# -eq 2 ] && [ -f "$1" ] || usage
	confirmed "$2"
	return_image "$1"
	;;
recover)
	[ $# -ge 2 ] && [ $# -le 3 ] && [ -f "$1" ] || usage
	confirmed "$2"
	[ "${3:---override-limit}" = --override-limit ] || usage
	recover "$1" "${3:-}"
	;;
*) usage ;;
esac
show_state || true
exit "$rc"
