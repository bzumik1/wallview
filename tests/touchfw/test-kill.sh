#!/bin/sh
. "$(dirname "$0")/panel.sh"

COMMANDS="awk cat chmod cp cut date flock grep mkdir mv od pidof rm sed sha256sum sleep sync touch wallview-boot"

count_commands() {
	mkdir "$T/count"
	for name in $COMMANDS; do
		real=$(command -v "$name")
		cat > "$T/count/$name" <<-X
			#!/bin/sh
			if [ -s "\$P/kill-at" ]; then
				echo >> "\$P/steps"
				[ "\$(wc -l < "\$P/steps")" -ne "\$(command cat "\$P/kill-at")" ] || kill -9 0
			fi
			exec "$real" "\$@"
		X
		chmod +x "$T/count/$name"
	done
	sed -i.bak 's|command cat|'"$(command -v cat)"'|' "$T"/count/*
	rm "$T"/count/*.bak
}

prepare() {
	new_panel "$1"
	mkdir "$P/tmp/session"
	cp "$T/local/cstfw" "$RUNNER" "$P/tmp/session/"
	cp "$VENDOR" "$P/tmp/session/image.bin"
	(cd "$P/tmp/session" && sha256sum cstfw cstfw-run.sh image.bin > SHA256SUMS)
	[ "$command" = session-begin ] && return
	expect 0 on_panel session-begin "$P/tmp/session"
	mkdir "$P/tmp/cstfw.in.test"
	manifest "$P/tmp/cstfw.in.test/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	cp "$CANDIDATE" "$P/tmp/cstfw.in.test/image.bin"
	case $command in
	return | release)
		expect 0 on_panel flash-candidate "$P/tmp/cstfw.in.test" "$VENDOR_CHECKSUM"
		expect 0 on_panel follow
		mkdir "$P/tmp/cstfw.in.test"
		cp "$DATA/cstfw-candidate" "$P/tmp/cstfw.in.test/manifest"
		cp "$PATCHED" "$P/tmp/cstfw.in.test/image.bin"
		;;
	recover | touch-lost)
		echo "fail 60 100000" > "$P/faults"
		expect 0 on_panel flash-vendor "$VENDOR_CHECKSUM"
		expect 1 on_panel follow
		[ "$command" = recover ] || { expect 0 on_panel recover; expect 1 on_panel follow; }
		: > "$P/faults"
		;;
	esac
}

run_command() {
	case $command in
	session-begin) set -- session-begin "$P/tmp/session" ;;
	flash-candidate) set -- flash-candidate "$P/tmp/cstfw.in.test" "$VENDOR_CHECKSUM" ;;
	return) set -- return "$P/tmp/cstfw.in.test" ;;
	*) set -- "$command" ;;
	esac
	PATH=$T/count:$PATH setsid -w sh "$RUNNER" "$@" > "$P/out" 2>&1
	wait_for no_writer
}

kill_at() {
	prepare "$command-$1"
	echo "$1" > "$P/kill-at"
	run_command
	check "the command did not end" [ $? = 0 ]
	: > "$P/kill-at"
	reached=$(wc -l < "$P/steps")
	if ! chip_holds "$VENDOR" && ! chip_holds "$PATCHED"; then
		check "an unproven chip without a mark" marked
		[ "$command" = release ] || check "the driver is bound to an unproven chip" unbound
		grep -q "TOUCH LOST" "$DATA/cstfw-failed" 2> /dev/null || check "an unproven chip without the lock" held
	fi
	if [ "$command" = session-begin ]; then
		tool recover "$VENDOR" --erase-and-program || bad "recover did not run"
	else
		expect 0 on_panel recover
		expect 0 on_panel follow
	fi
	check "recover did not write the vendor image" chip_holds "$VENDOR"
	check "recover did not restore normal operation" normal
	check "marks are left" no_marks
	expect 0 on_panel session-end
	check "session-end kept the lock" free
	stop_panel
	rm -rf "$P"
	[ "$reached" -ge "$1" ]
}

marked() {
	[ -e "$DATA/cstfw-failed" ] || [ -e "$DATA/cstfw-candidate" ]
}

unbound() {
	! bound
}

kill_every_step() {
	step=$1
	while kill_at "$step"; do step=$((step + JOBS * STRIDE)); done
	echo "$step" > "$T/$command-$1.steps"
}

JOBS=${JOBS:-1}
STRIDE=${STRIDE:-1}
build_tools
count_commands
for command in ${COMMANDS_TO_KILL:-session-begin flash-candidate recover return release touch-lost session-end}; do
	job=1
	while [ "$job" -le "$JOBS" ]; do
		(trap - EXIT; kill_every_step $((job * STRIDE))) &
		job=$((job + 1))
	done
	wait
	echo "$command: killed at up to $(cat "$T/$command"-*.steps | sort -n | tail -n 1) steps"
done
finish "touch flash tool: recover works after every kill"
