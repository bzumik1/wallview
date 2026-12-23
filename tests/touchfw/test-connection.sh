#!/bin/sh
. "$(dirname "$0")/panel.sh"

lose_ssh() {
	new_panel "ssh-$command-$side-$number"
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	[ "$command" = session-begin ] || expect 0 tool session-begin "$VENDOR"
	[ "$command" != return ] || expect 0 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	rm -f "$P/ssh-calls"
	echo "$side $number" > "$P/ssh-lost"
	case $command in
	session-begin) tool session-begin "$VENDOR" ;;
	flash) tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program ;;
	recover) tool recover "$VENDOR" --erase-and-program ;;
	return) tool return "$P/manifest" --erase-and-program ;;
	esac
	reached=$(cat "$P/ssh-calls")
	rm "$P/ssh-lost"
	check "the writer did not end" wait_for no_writer
	if [ "$reached" -ge "$number" ] && [ -e "$RUN/id" ]; then
		check "the lost connection gave up the lock" held
	fi
	recovers
	stop_panel
	[ "$reached" -ge "$number" ]
}

build_tools
for command in ${COMMANDS:-session-begin flash recover return}; do
	for side in before after; do
		number=1
		while [ "$number" -lt 40 ]; do
			lose_ssh || break
			number=$((number + ${STRIDE:-1}))
		done
		check "$command: the connection was never lost" [ "$number" -gt 1 ]
	done
done
finish "touch flash tool: recover works after every lost connection"
