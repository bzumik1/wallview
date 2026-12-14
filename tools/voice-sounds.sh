#!/bin/bash
set -euo pipefail

usage() {
	echo "usage: voice-sounds.sh root@PANEL install DIR" >&2
	echo "       voice-sounds.sh root@PANEL remove" >&2
	echo "       voice-sounds.sh root@PANEL status" >&2
	echo "install and remove refuse unless the panel lock is held; they cannot tell whose it is, so take it yourself first (tools/panel-lock.sh)" >&2
	exit 2
}

PANEL=${1:-}
ACTION=${2:-}
[ -n "$PANEL" ] && [ -n "$ACTION" ] || usage
SSH_OPTIONS=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10)
HERE=$(cd "$(dirname "$0")" && pwd)
TARGET=/data/wallview/voice-sounds
NAMES="wake.wav follow_up.wav error.wav chime.wav thinking_start.wav thinking.wav"
BUDGET=262144

panel() {
	ssh "${SSH_OPTIONS[@]}" "$PANEL" "$@"
}

require_lock() {
	local state
	state=$("$HERE/panel-lock.sh" "$PANEL" status)
	case "$state" in
	"held by:"*) ;;
	*)
		echo "refused: the panel lock is not held ($state); acquire it with tools/panel-lock.sh $PANEL acquire \"<agent> · <task>\"" >&2
		exit 75
		;;
	esac
}

restart_agent() {
	panel '[ -x /etc/init.d/S60wallview-agent ] && /etc/init.d/S60wallview-agent stop; true'
}

verify_script() {
	cat <<'EOF'
DIR=$1
NAMES="wake.wav follow_up.wav error.wav chime.wav thinking_start.wav thinking.wav"
BUDGET=262144
failed=0
total=0
count=0
field() {
	printf '%s\n' "$HEADER" | cut -d' ' -f"$1"
}
[ -d "$DIR" ] || { echo "no directory $DIR"; exit 1; }
for entry in "$DIR"/*; do
	[ -e "$entry" ] || continue
	name=${entry##*/}
	case " $NAMES " in
	*" $name "*) ;;
	*)
		echo "unknown file $name"
		failed=1
		;;
	esac
done
[ -f "$DIR/wake.wav" ] || { echo "wake.wav is missing"; failed=1; }
for name in $NAMES; do
	file=$DIR/$name
	[ -f "$file" ] || continue
	count=$((count + 1))
	size=$(wc -c < "$file")
	total=$((total + size))
	if [ "$size" -lt 44 ]; then
		echo "$name: $size bytes, too short for a WAV"
		failed=1
		continue
	fi
	HEADER=$(dd if="$file" bs=1 count=36 2>/dev/null | od -An -v -tu1 | tr -s ' \n' ' ' | sed 's/^ //;s/ $//')
	if [ "$(field 1-4)" != "82 73 70 70" ] || [ "$(field 9-12)" != "87 65 86 69" ] || [ "$(field 13-16)" != "102 109 116 32" ]; then
		echo "$name: not a RIFF WAVE file with the fmt chunk first"
		failed=1
	elif [ "$(field 21-22)" != "1 0" ]; then
		echo "$name: not PCM"
		failed=1
	elif [ "$(field 23-24)" != "1 0" ]; then
		echo "$name: not mono"
		failed=1
	elif [ "$(field 25-28)" != "128 62 0 0" ]; then
		echo "$name: not 16000 Hz"
		failed=1
	elif [ "$(field 35-36)" != "16 0" ]; then
		echo "$name: not 16 bit"
		failed=1
	else
		echo "$name: $size bytes, PCM 16 kHz mono 16 bit"
	fi
done
echo "$count files, $total bytes of $BUDGET"
[ "$total" -le "$BUDGET" ] || { echo "over the budget"; failed=1; }
exit "$failed"
EOF
}

case "$ACTION" in
install)
	[ $# -ge 3 ] || usage
	SOURCE=$3
	[ -d "$SOURCE" ] || { echo "$SOURCE is not a directory" >&2; exit 2; }
	for entry in "$SOURCE"/*; do
		[ -e "$entry" ] || continue
		case " $NAMES " in
		*" ${entry##*/} "*) ;;
		*)
			echo "refused: unknown file ${entry##*/}; the names are: $NAMES" >&2
			exit 2
			;;
		esac
	done
	[ -f "$SOURCE/wake.wav" ] || { echo "refused: wake.wav is missing" >&2; exit 2; }
	require_lock
	panel "rm -rf $TARGET.new && mkdir -p $TARGET.new"
	for name in $NAMES; do
		[ -f "$SOURCE/$name" ] || continue
		panel "cat > $TARGET.new/$name" < "$SOURCE/$name"
	done
	if ! panel "sh -s $TARGET.new" < <(verify_script); then
		panel "rm -rf $TARGET.new"
		echo "refused: the files on the panel failed the check, nothing was installed" >&2
		exit 1
	fi
	panel "rm -rf $TARGET.old; [ -d $TARGET ] && mv $TARGET $TARGET.old; mv $TARGET.new $TARGET && rm -rf $TARGET.old; sync"
	restart_agent
	echo "installed; the agent restarts so Home Assistant lists the Custom sound set"
	;;
remove)
	require_lock
	panel "rm -rf $TARGET $TARGET.new $TARGET.old; sync"
	restart_agent
	echo "removed; the agent restarts so Home Assistant stops listing the Custom sound set"
	;;
status)
	if panel "[ -d $TARGET ]"; then
		panel "sh -s $TARGET" < <(verify_script) || true
	else
		echo "no voice sounds installed"
	fi
	;;
*)
	usage
	;;
esac
