#!/bin/sh
. "$(dirname "$0")/panel.sh"

begin() {
	new_panel "$1"
	expect 0 tool session-begin "$VENDOR"
}

begin_candidate() {
	begin "$1"
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	expect 0 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	check "the candidate is not on the chip" chip_holds "$CANDIDATE"
}

test_session() {
	begin session
	check "the session does not hold lock and reboots" held
	check "an open session changed normal operation" normal
	expect 0 tool session-begin "$VENDOR"
	expect 0 tool info
	expect 0 tool boot-check
	expect 0 tool boot-checksum
	expect 0 tool flash "$VENDOR" 0x99630E41 --erase-and-program
	check "the vendor image is not on the chip" chip_holds "$VENDOR"
	check "a verified vendor write did not restore normal operation" normal
	check "the lock went away with the write" held
	expect 0 tool session-end
	check "session-end kept the lock" free
	check "session-end kept the hold" [ ! -e "$P/run/wallview/no-reboot" ]
	check "session-end did not restore normal operation" normal
	check "marks are left" no_marks
	check "session-end left the run directory" [ ! -e "$RUN" ]
	check "the write is not in the panel's log" grep -q "launch kind=vendor" "$DATA/cstfw-writes.log"
	check "the write is not in this machine's log" grep -q "launch vendor" "$T/local/writes.log"
	expect 2 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	says "no session is open"
}

test_session_refusals() {
	new_panel session-refusals
	echo 1600 > "$P/run/wallview/no-reboot"
	expect 2 tool session-begin "$VENDOR"
	rm "$P/run/wallview/no-reboot"
	touch "$DATA/update-pending"
	expect 2 tool session-begin "$VENDOR"
	rm "$DATA/update-pending"
	echo "/dev/loop0 /run/wallview/bundle squashfs ro 0 0" >> "$P/proc/mounts"
	expect 2 tool session-begin "$VENDOR"
	echo "/dev/data /data ext4 rw,relatime 0 0" > "$P/proc/mounts"
	touch "$P/on-trial"
	expect 2 tool session-begin "$VENDOR"
	rm "$P/on-trial"
	echo "wallview.test=1" > "$P/proc/cmdline"
	expect 2 tool session-begin "$VENDOR"
	echo "console=null" > "$P/proc/cmdline"
	echo "/dev/data /data ext4 ro,relatime 0 0" > "$P/proc/mounts"
	expect 2 tool session-begin "$VENDOR"
	check "a refused session left the lock" free
	expect 2 tool session-begin "$CANDIDATE"
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
}

test_candidate() {
	begin_candidate candidate
	check "a verified candidate did not keep the panel blocked" blocked
	check "no mark for the candidate" [ -s "$DATA/cstfw-candidate" ]
	expect 4 tool state
	says "return <manifest>"
	expect 2 tool session-end
	says "a candidate is on the chip"
	manifest "$P/wrong" wrong "$SECOND" 0x22222222 0x12345678
	expect 3 tool flash "$P/wrong" 0x12345678 --erase-and-program
	check "rc 3 over a candidate restored normal operation" blocked
	check "rc 3 lost the mark of the candidate" grep -q "^name=first" "$DATA/cstfw-candidate"
	echo no-loader > "$P/faults"
	manifest "$P/second" second "$SECOND" 0x22222222 0x11111111
	expect 5 tool flash "$P/second" 0x11111111 --erase-and-program
	check "rc 5 over a candidate restored normal operation" blocked
	check "rc 5 lost the mark of the candidate" grep -q "^name=first" "$DATA/cstfw-candidate"
	: > "$P/faults"
	expect 0 tool release
	check "release did not bind the driver" bound
	check "release resumed the agent" paused
	check "release gave up the lock" held
	expect 0 tool return "$P/manifest" --erase-and-program
	check "the return image is not on the chip" chip_holds "$PATCHED"
	check "return did not restore normal operation" normal
	expect 0 tool session-end
	check "marks are left" no_marks
	check "session-end kept the lock" free
}

test_second_candidate() {
	begin_candidate second-candidate
	manifest "$P/second" second "$SECOND" 0x22222222 "0x99630e41 0x11111111" "$VENDOR" "$VENDOR_CHECKSUM"
	expect 0 tool flash "$P/second" 0x11111111 --erase-and-program
	check "the second candidate is not on the chip" chip_holds "$SECOND"
	check "the second candidate did not keep the panel blocked" blocked
	expect 2 tool return "$P/manifest" --erase-and-program
	says "use its manifest"
	expect 0 tool return "$P/second" --erase-and-program
	check "the vendor image is not on the chip" chip_holds "$VENDOR"
	expect 0 tool session-end
}

test_silent_candidate() {
	begin_candidate silent-candidate
	echo "silent 0x11111111" > "$P/faults"
	expect 2 tool release
	check "release bound the driver to a silent candidate" blocked
	expect 3 tool return "$P/manifest" --erase-and-program
	says "recover '$VENDOR' --erase-and-program"
	check "return wrote over a silent candidate" chip_holds "$CANDIDATE"
	check "a refused return restored normal operation" blocked
	check "return started a second write" [ "$(grep -c launch "$DATA/cstfw-writes.log")" = 2 ]
	recovers
	expect 0 tool return "$P/manifest" --erase-and-program
	check "the return image is not on the chip" chip_holds "$PATCHED"
	expect 0 tool session-end
}

test_failing_return() {
	begin_candidate failing-return
	echo "fail 60 100000" > "$P/faults"
	expect 1 tool return "$P/manifest" --erase-and-program
	says "recover '$VENDOR' --erase-and-program"
	check "a failed return did not keep the panel blocked" blocked
	check "return started a second write" [ "$(grep -c launch "$DATA/cstfw-writes.log")" = 2 ]
	expect 1 tool state
	expect 2 tool return "$P/manifest" --erase-and-program
	says "only recover may touch the chip"
	expect 2 tool boot-checksum
	expect 2 tool session-end
	rm "$P/run/wallview/no-reboot"
	expect 0 tool session-begin "$VENDOR"
	check "repeating session-begin did not keep the panel blocked" blocked
	: > "$P/faults"
	recovers
	expect 0 tool session-end
}

test_manifests() {
	begin manifests
	manifest "$P/good" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	for key in name image sha256 checksum predecessors return_image return_sha256 return_checksum review approval approved_writes return_review return_approval return_approved_writes; do
		grep -v "^$key=" "$P/good" > "$P/manifest"
		expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	done
	{ cat "$P/good"; echo "approved_writes=9"; } > "$P/manifest"
	expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	sed "s/^sha256=.*/sha256=$(digest "$SECOND")/" "$P/good" > "$P/manifest"
	expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	sed "s/^checksum=.*/checksum=0x22222222/" "$P/good" > "$P/manifest"
	expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	expect 2 tool flash "$P/good" 0x42098f28 --erase-and-program
	says "does not allow this image over 0x42098f28"
	sed "s/^return_checksum=.*/return_checksum=0x22222222/" "$P/good" > "$P/manifest"
	expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	says "does not have the return_checksum of the manifest"
	expect 2 tool flash "$CANDIDATE" "$VENDOR_CHECKSUM" --erase-and-program
	expect 2 tool recover "$CANDIDATE" --erase-and-program
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
	mkdir "$P/tmp/cstfw.in.test"
	cp "$P/good" "$P/tmp/cstfw.in.test/manifest"
	cp "$SECOND" "$P/tmp/cstfw.in.test/image.bin"
	expect 2 on_panel flash-candidate "$P/tmp/cstfw.in.test" "$VENDOR_CHECKSUM"
	says "does not have the sha256 of its manifest"
	echo x >> "$DATA/cstfw-recovery/image.bin"
	expect 2 tool flash "$P/good" "$VENDOR_CHECKSUM" --erase-and-program
	says "the recovery files are not intact"
	rm -rf "$P/tmp/cstfw.in.test"
	expect 0 tool session-begin "$VENDOR"
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
	manifest "$P/good" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM" "$VENDOR" "$VENDOR_CHECKSUM"
	grep -v "^return_[ar][ep][vp]" "$P/good" > "$P/manifest"
	check "the test left the return approval" [ "$(grep -c "^return_" "$P/manifest")" = 4 ]
	expect 0 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
}

test_runner_checks() {
	begin runner-checks
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	for file in image writer recovery; do
		mkdir -p "$RUN"
		cp "$DATA/cstfw-recovery/cstfw" "$DATA/cstfw-recovery/cstfw-run.sh" "$RUN/"
		cp "$CANDIDATE" "$RUN/image.bin"
		cp "$P/manifest" "$RUN/manifest"
		chmod +x "$RUN/cstfw"
		echo "test-$file" > "$RUN/id"
		case $file in
		image) cp "$SECOND" "$RUN/image.bin" ;;
		writer) echo >> "$RUN/cstfw" ;;
		recovery) echo x >> "$DATA/cstfw-recovery/image.bin" ;;
		esac
		(
			exec 9>> "$P/tmp/cstfw.alive"
			flock -n 9
			sh "$RUN/cstfw-run.sh" run candidate "$VENDOR_CHECKSUM" "$(digest "$CANDIDATE")" "$(cat "$T/pin")"
		)
		check "the runner started with a changed $file" [ "$(cat "$RUN/rc")" = 2 ]
		cp "$RUN/log" "$P/out"
		case $file in
		image) says "the image does not have its sha256" ;;
		writer) says "the writer does not have its sha256" ;;
		recovery) says "are not intact" ;;
		esac
		check "a refused start did not restore normal operation" normal
		check "a refused start left marks" no_marks
		rm -rf "$RUN"
	done
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
}

test_limits() {
	begin limits
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "0x99630e41 0x42098f28" "$PATCHED" 0x42098f28 1
	expect 0 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 tool return "$P/manifest" --erase-and-program
	expect 2 tool flash "$P/manifest" 0x42098f28 --erase-and-program
	says "no approved write of candidate first is left"
	echo "fail 60 100000" > "$P/faults"
	expect 1 tool recover "$VENDOR" --erase-and-program
	expect 1 tool recover "$VENDOR" --erase-and-program
	before=$(transfers)
	expect 2 tool recover "$VENDOR" --erase-and-program
	says "--override-limit"
	check "a stopped recover touched the chip" [ "$(transfers)" = "$before" ]
	expect 1 tool recover "$VENDOR" --erase-and-program --override-limit
	: > "$P/faults"
	expect 0 tool recover "$VENDOR" --erase-and-program --override-limit
	check "recover did not write the vendor image" chip_holds "$VENDOR"
	echo no-loader > "$P/faults"
	for try in 1 2 3; do expect 5 tool recover "$VENDOR" --erase-and-program; done
	expect 2 tool recover "$VENDOR" --erase-and-program
	says "power-cycle"
	for try in 4 5; do expect 5 tool recover "$VENDOR" --erase-and-program --override-limit; done
	expect 2 tool recover "$VENDOR" --erase-and-program
	says "the boot loader was not reached in 5 runs: get an independent review"
	: > "$P/faults"
	expect 0 tool recover "$VENDOR" --erase-and-program --override-limit
	recovers
	expect 0 tool session-end
}

test_rehearsals() {
	begin rehearsals
	for way in "fail 1" "die 98"; do
		expect "${way#* }" tool rehearse "${way% *}"
		check "the rehearsal did not keep the panel blocked" blocked
		expect 2 tool session-end
		expect 2 tool touch-lost
		expect 0 tool rehearse clear
		check "clearing the rehearsal did not restore normal operation" normal
	done
	expect 0 on_panel rehearse hang
	check "the hanging writer did not start" wait_for [ -s "$RUN/writer" ]
	expect 5 tool state
	says "kill -9 $(cat "$RUN/writer")"
	expect 75 tool recover "$VENDOR" --erase-and-program
	expect 75 tool rehearse clear
	kill -9 "$(cat "$RUN/writer")"
	check "no result after the hang was ended" wait_for [ -s "$RUN/rc" ]
	check "the chip was touched by a rehearsal" [ "$(transfers)" = 0 ]
	check "a writer is in the run directory of a rehearsal" [ ! -e "$RUN/cstfw" ]
	recovers
	expect 0 tool session-end
	begin_candidate rehearsal-refused
	expect 2 tool rehearse fail
	says "no rehearsal"
}

test_live_writer() {
	begin live-writer
	echo "hang 60" > "$P/faults"
	expect 0 on_panel flash-vendor "$VENDOR_CHECKSUM"
	check "the writer did not start" wait_for [ -s "$RUN/writer" ]
	echo 14500 > "$P/run/wallview/no-reboot"
	echo "14000.00 0" > "$P/proc/uptime"
	check "the hold lapsed during a write" wait_for held
	expect 75 tool recover "$VENDOR" --erase-and-program
	says "the chip is in use"
	kill -9 "$(cat "$RUN/pid")"
	expect 75 tool recover "$VENDOR" --erase-and-program
	expect 75 tool session-end
	expect 5 tool state
	kill -9 "$(cat "$RUN/writer")"
	check "the writer is still alive" wait_for no_writer
	check "a dead run lost the lock" held
	expect 98 tool follow
	: > "$P/faults"
	recovers
}

test_locks() {
	new_panel locks
	mkdir "$LOCK"
	echo "someone else · other work" > "$LOCK/owner"
	expect 75 tool session-begin "$VENDOR"
	expect 75 tool recover "$VENDOR" --erase-and-program
	says "someone else"
	check "a foreign lock was changed" grep -q "someone else" "$LOCK/owner"
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
	rm "$LOCK/owner"
	recovers
	WALLVIEW_AGENT=another expect 75 tool session-end
	echo "touch controller flash (cstfw-run)" > "$LOCK/owner"
	recovers
	expect 0 tool session-end
	check "session-end kept the lock" free
}

test_reboot() {
	begin reboot-in-write
	echo "hang 60" > "$P/faults"
	expect 0 on_panel flash-vendor "$VENDOR_CHECKSUM"
	check "the writer did not start" wait_for [ -s "$RUN/writer" ]
	stop_panel_run
	reboot_panel
	: > "$P/faults"
	expect 1 tool state
	expect 0 tool session-begin "$VENDOR"
	check "a session after a failed write left the driver bound" blocked
	recovers
	begin_candidate reboot-with-candidate
	reboot_panel
	expect 4 tool state
	expect 0 tool session-begin "$VENDOR"
	check "a session with a candidate left the driver bound" blocked
	reboot_panel
	recovers
	expect 0 tool session-end
}

stop_panel_run() {
	kill -9 "$(cat "$RUN/pid")" "$(cat "$RUN/writer")"
	check "the writer is still alive" wait_for no_writer
}

test_slot_write() {
	begin slot-write
	echo 1600 > "$P/run/wallview/no-reboot"
	expect 2 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	says "is running: wait until it has finished"
	expect 2 tool release
	recovers
	says "WARNING: an update or a slot write"
	expect 2 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 tool session-end
	check "session-end gave up the hold of the slot write" [ "$(cat "$P/run/wallview/no-reboot")" = 1600 ]
	begin slot-write-over
	echo 1600 > "$P/run/wallview/no-reboot"
	recovers
	echo "1700.00 0" > "$P/proc/uptime"
	expect 0 tool session-end
	check "session-end kept the hold after the slot write" [ ! -e "$P/run/wallview/no-reboot" ]
	begin own-hold-ends
	echo "14800.00 0" > "$P/proc/uptime"
	check "our own hold does not have 600 s left" [ $(($(cat "$P/run/wallview/no-reboot") - 14800)) = 600 ]
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 tool session-end
	begin update-starts
	echo 'touch "$P/data/wallview/update-pending"' > "$P/on-pause"
	expect 2 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	says "an update or a slot write has started"
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
	check "the refused write did not restore normal operation" normal
	recovers
}

broken_data() {
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	check "a candidate was written without its marks" chip_holds "$VENDOR"
	check "a refused candidate did not restore normal operation" normal
	dd if="$CANDIDATE" of="$P/chip" bs=512 count=3 conv=notrunc 2> /dev/null
	recovers
	says "using $P/tmp/cstfw.in"
	"$1"
	recovers
	expect 0 tool session-end
	check "marks are left" no_marks
}

test_data_read_only() {
	begin data-read-only
	chmod -R a-w "$P/data"
	data_writable() { chmod -R u+w "$P/data"; }
	broken_data data_writable
	begin_candidate data-read-only-candidate
	chmod -R a-w "$P/data"
	recovers
	expect 0 tool session-end
	check "session-end kept the lock" free
	chmod -R u+w "$P/data"
}

test_log_unwritable() {
	begin_candidate log-unwritable
	rm "$DATA/cstfw-writes.log"
	mkdir "$DATA/cstfw-writes.log"
	expect 2 tool return "$P/manifest" --erase-and-program
	check "an own image was written without a log" chip_holds "$CANDIDATE"
	recovers
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 tool session-end
}

test_data_full() {
	if [ "$(uname)" != Linux ] || ! sudo -n true 2> /dev/null; then
		echo "skipped: a full /data needs Linux and sudo"
		return
	fi
	new_panel data-full
	sudo mount -t tmpfs -o "size=1m,uid=$(id -u)" tmpfs "$P/data"
	mkdir -p "$DATA"
	expect 0 tool session-begin "$VENDOR"
	dd if=/dev/zero of="$P/data/filler" bs=1024 count=2048 2> /dev/null
	data_free() { rm "$P/data/filler"; }
	broken_data data_free
	sudo umount "$P/data"
}

test_tools_absent() {
	begin tools-absent
	mv "$T/local/cstfw" "$T/local/hidden"
	expect 2 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	says "build"
	recovers
	says "using $DATA/cstfw-recovery"
	mv "$T/local/hidden" "$T/local/cstfw"
	reboot_panel
	expect 0 on_panel recover
	check "recover by hand did not end" wait_for [ -s "$RUN/rc" ]
	check "recover by hand failed" [ "$(cat "$RUN/rc")" = 0 ]
	mv "$DATA/cstfw-recovery" "$DATA/cstfw-recovery.old"
	expect 0 on_panel recover
	check "recover by hand did not end" wait_for [ -s "$RUN/rc" ]
	check "the build machine was used" [ ! -e "$T/limactl-called" ]
	expect 1 "$TOOL" build
	check "build does not use the build machine" [ -e "$T/limactl-called" ]
	check "build does not use the usual compiler" grep -qx build/br/host/bin/aarch64-none-linux-gnu-gcc "$T/limactl-called"
	rm "$T/limactl-called"
	export WALLVIEW_TOUCHFW_CC=other/gcc
	expect 1 "$TOOL" build
	unset WALLVIEW_TOUCHFW_CC
	check "build ignores WALLVIEW_TOUCHFW_CC" grep -qx other/gcc "$T/limactl-called"
	rm "$T/limactl-called"
}

test_touch_lost() {
	begin touch-lost
	expect 2 tool touch-lost
	echo "fail 60 100000" > "$P/faults"
	expect 1 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 2 tool touch-lost
	says "recover first"
	expect 1 tool recover "$VENDOR" --erase-and-program
	expect 0 tool touch-lost
	check "touch-lost kept the lock" free
	check "touch-lost kept the hold" [ ! -e "$P/run/wallview/no-reboot" ]
	check "touch-lost left the driver bound or the agent paused" lost
	check "touch-lost dropped the mark" grep -q "TOUCH LOST" "$DATA/cstfw-failed"
	: > "$P/faults"
	recovers
	expect 0 tool session-end
	check "marks are left" no_marks
	begin_candidate touch-lost-candidate
	expect 2 tool touch-lost
	echo no-loader > "$P/faults"
	expect 5 tool recover "$VENDOR" --erase-and-program
	expect 0 tool touch-lost
	check "touch-lost left the driver bound or the agent paused" lost
	check "touch-lost dropped the mark" grep -q "TOUCH LOST.*first" "$DATA/cstfw-failed"
	: > "$P/faults"
	recovers
	echo no-loader > "$P/faults"
	expect 5 tool recover "$VENDOR" --erase-and-program
	expect 2 tool touch-lost
	says "no failed write and no candidate"
	: > "$P/faults"
	expect 0 tool session-end
}

lost() {
	! bound && ! paused
}

test_unproven_chip() {
	begin unproven-chip
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	cp "$CANDIDATE" "$P/chip"
	expect 2 tool session-end
	says "recover first"
	echo "silent 0x11111111" > "$P/faults"
	expect 2 tool session-end
	check "a session ended with an unproven chip" held
}

test_release_other() {
	begin_candidate release-other
	cp "$SECOND" "$P/chip"
	expect 2 tool release
	says "not the candidate"
	check "release bound the driver to an unknown image" blocked
}

test_wrong_uploads() {
	begin wrong-uploads
	mkdir "$P/tmp/cstfw.in.test"
	cp "$T/local/cstfw" "$RUNNER" "$P/tmp/cstfw.in.test/"
	cp "$CANDIDATE" "$P/tmp/cstfw.in.test/image.bin"
	(cd "$P/tmp/cstfw.in.test" && sha256sum cstfw cstfw-run.sh image.bin > SHA256SUMS)
	mv "$DATA/cstfw-recovery" "$P/hidden"
	expect 2 on_panel recover "$P/tmp/cstfw.in.test"
	mv "$P/hidden" "$DATA/cstfw-recovery"
	expect 0 on_panel recover "$P/tmp/cstfw.in.test"
	says "using $DATA/cstfw-recovery"
	expect 0 on_panel follow
	check "recover wrote another image" chip_holds "$VENDOR"
}

test_silent_success() {
	new_panel silent-success
	mkdir "$P/local"
	printf '#!/bin/sh\n[ $# -gt 0 ] || { echo "usage: cstfw"; exit 2; }\n' > "$P/local/cstfw"
	chmod +x "$P/local/cstfw"
	digest "$P/local/cstfw" > "$P/pin"
	(
		WALLVIEW_TOUCHFW_DIR=$P/local
		WALLVIEW_TOUCHFW_PIN=$P/pin
		expect 6 tool recover "$VENDOR" --erase-and-program
	)
	check "an unproven write did not keep the panel blocked" blocked
	recovers
}

test_unwritten_session() {
	new_panel unwritten-session
	cp "$PATCHED" "$P/chip"
	expect 0 tool session-begin "$VENDOR"
	expect 3 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	check "a refused write did not restore normal operation" normal
	expect 0 tool session-end
	begin_candidate unwritten-after-return
	expect 0 tool return "$P/manifest" --erase-and-program
	expect 1 tool rehearse fail
	expect 0 tool rehearse clear
	expect 3 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 tool session-end
	check "the session did not end" free
}

end_as_shown() {
	shown=$(sed -n 's/.*: \(kill -9 [0-9][0-9 ]*\) on the panel, then .*/\1/p' "$P/out")
	check "state shows no command to end it" [ -n "$shown" ]
	for pid in ${shown#kill -9 }; do
		check "state shows a process that is not alive" kill -0 "$pid"
	done
	$shown
	check "the shown command did not end everything" wait_for no_writer
}

in_use() {
	pidof cstfw > /dev/null
}

upload_candidate() {
	mkdir -p "$P/tmp/cstfw.in.test"
	cp "$P/manifest" "$P/tmp/cstfw.in.test/manifest"
	cp "$CANDIDATE" "$P/tmp/cstfw.in.test/image.bin"
}

test_by_hand() {
	begin by-hand
	check "the stored writer is not executable" [ -x "$DATA/cstfw-recovery/cstfw" ]
	chmod 644 "$DATA/cstfw-recovery/cstfw"
	expect 0 tool state
	says "the writer is not executable"
	expect 0 tool session-begin "$VENDOR"
	check "session-begin did not repair the stored writer" [ -x "$DATA/cstfw-recovery/cstfw" ]
	chmod 644 "$DATA/cstfw-recovery/cstfw"
	recovers
	check "recover did not repair the stored writer" [ -x "$DATA/cstfw-recovery/cstfw" ]
	chmod 644 "$DATA/cstfw-recovery/cstfw"
	expect 0 on_panel recover
	expect 0 on_panel follow
	check "recover by hand did not repair the stored writer" [ -x "$DATA/cstfw-recovery/cstfw" ]
	expect 0 tool session-end
	cp "$CANDIDATE" "$P/chip"
	awk '/^pidof cstfw/ { block = 1 } /^```/ { block = 0 } block { print } block && /unbind$/ { print "rm /sys/bus/i2c/drivers/Hynitron-TS/1-005a" }' \
		"$REPO/docs/touch-controller.md" |
		sed "s|/tmp/|$P/tmp/|g; s|/data/wallview|$P/data/wallview|g; s|/sys/bus|$P/sys/bus|g" > "$P/by-hand.sh"
	check "the documented commands were not found" [ "$(grep -c . "$P/by-hand.sh")" -ge 7 ]
	sh "$P/by-hand.sh" > "$P/out" 2>&1
	check "the documented commands did not recover" wait_for grep -q "^cstfw: done and verified" "$P/tmp/recover.log"
	check "the documented commands did not write the vendor image" chip_holds "$VENDOR"
	check "the documented commands did not pause and hold" blocked_by_hand
}

blocked_by_hand() {
	! bound && paused && held && [ "$(cat "$P/sys/bus/i2c/drivers/Hynitron-TS/unbind")" = 1-005a ]
}

test_hung_read() {
	begin hung-read
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	old=$(cat "$RUN/writer")
	for result in kept lost; do
		[ "$result" = kept ] || rm "$RUN/rc"
		echo "hang 3" > "$P/faults"
		sh "$RUNNER" boot-checksum > "$P/read" 2>&1 &
		check "the read did not start" wait_for in_use
		expect 5 tool state
		says "chip in use"
		check "state shows the writer of an old run" shows_no "$old"
		expect 75 tool recover "$VENDOR" --erase-and-program
		expect 5 tool state
		end_as_shown
		wait $!
		: > "$P/faults"
		check "the ended read left the driver unbound" bound
	done
	touch "$P/stuck"
	sh "$RUNNER" session-end > "$P/read" 2>&1 &
	"$SLEEP" 0.5
	expect 5 tool state
	says "chip in use"
	check "state shows the writer of an old run" shows_no "$old"
	end_as_shown
	wait $! 2> /dev/null
	check "a stuck process is left behind" nothing_stuck
	rm "$P/stuck"
	recovers
}

shows_no() {
	! grep -qw -- "kill -9.* $1" "$P/out"
}

test_stuck_runner() {
	begin stuck-runner
	touch "$P/stuck"
	expect 0 on_panel flash-vendor "$VENDOR_CHECKSUM"
	check "the runner did not start" wait_for [ -s "$RUN/pid" ]
	"$SLEEP" 0.3
	expect 5 tool state
	says "write in progress"
	expect 75 tool recover "$VENDOR" --erase-and-program
	expect 5 tool state
	end_as_shown
	check "a stuck process is left behind" nothing_stuck
	rm "$P/stuck"
	recovers
}

test_hung_writer() {
	begin hung-writer
	echo "hang 60" > "$P/faults"
	expect 0 on_panel flash-vendor "$VENDOR_CHECKSUM"
	check "the writer did not start" wait_for [ -s "$RUN/writer" ]
	touch -t 202601010000 "$RUN/log"
	expect 5 tool state
	says "write in progress"
	check "state does not show that the log stopped" grep -qE "last grew [0-9]{5,} s ago" "$P/out"
	end_as_shown
	expect 137 tool follow
	: > "$P/faults"
	recovers
}

test_writer_without_runner() {
	begin writer-without-runner
	mkdir "$RUN"
	cp "$T/local/cstfw" "$VENDOR" "$RUN/"
	echo "hang 60" > "$P/faults"
	rm "$CHIP_DRIVER"
	"$RUN/cstfw" flash "$RUN/vendor.img" --recover --erase-and-program > /dev/null 2>&1 &
	check "the writer did not start" wait_for in_use
	expect 75 tool recover "$VENDOR" --erase-and-program
	expect 5 tool state
	end_as_shown
	wait $!
	: > "$P/faults"
	recovers
}

test_return_approval() {
	begin return-approval
	manifest "$P/first" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM 0x42098f28" "$PATCHED" 0x42098f28 1
	manifest "$P/second" second "$SECOND" 0x22222222 "$VENDOR_CHECKSUM 0x42098f28" "$CANDIDATE" 0x11111111 3 2
	expect 2 tool return "$P/second" --erase-and-program
	says "was never written"
	expect 0 tool flash "$P/first" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 tool return "$P/first" --erase-and-program
	expect 2 tool flash "$P/first" 0x42098f28 --erase-and-program
	says "1 of 1 approved writes used"
	expect 2 tool return "$P/second" --erase-and-program
	says "was never written"
	check "return wrote an image without its candidate" chip_holds "$PATCHED"
	sed "s/^return_approved_writes=.*/return_approved_writes=1/" "$P/second" > "$P/none-left"
	expect 2 tool flash "$P/none-left" 0x42098f28 --erase-and-program
	says "no approved write of the return image is left"
	recovers
	expect 2 tool return "$P/none-left" --erase-and-program
	says "no approved write of the return image is left"
	expect 0 tool return "$P/second" --erase-and-program
	says "1 of 2 approved writes used"
	check "the return image is not on the chip" chip_holds "$CANDIDATE"
	recovers
	expect 2 tool return "$P/second" --erase-and-program
	says "2 of 2 approved writes used"
	expect 0 tool session-end
}

test_interrupted_runs() {
	begin interrupted-runs
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM" "$PATCHED" 0x42098f28 1
	upload_candidate
	echo "hang 200" > "$P/faults"
	expect 0 on_panel flash-candidate "$P/tmp/cstfw.in.test" "$VENDOR_CHECKSUM"
	check "the writer did not start" wait_for [ -s "$RUN/writer" ]
	stop_panel_run
	: > "$P/faults"
	recovers
	expect 2 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	says "1 of 1 approved writes used"
	echo "hang 60" > "$P/faults"
	for try in 1 2; do
		expect 0 on_panel recover
		check "the writer did not start" wait_for [ -s "$RUN/writer" ]
		stop_panel_run
	done
	: > "$P/faults"
	expect 2 tool recover "$VENDOR" --erase-and-program
	says "2 recover runs failed"
	expect 0 tool recover "$VENDOR" --erase-and-program --override-limit
	expect 0 tool session-end
}

test_changed_pin() {
	begin changed-pin
	mkdir "$P/local"
	printf '#!/bin/sh\nexec "%s" "$@"\n' "$T/local/cstfw" > "$P/hidden"
	digest "$P/hidden" > "$P/pin"
	(
		WALLVIEW_TOUCHFW_DIR=$P/local
		WALLVIEW_TOUCHFW_PIN=$P/pin
		cp "$CANDIDATE" "$P/chip"
		recovers
		says "using $DATA/cstfw-recovery"
		expect 0 tool state
		says "another writer than the pinned one"
		mv "$P/hidden" "$P/local/cstfw"
		chmod +x "$P/local/cstfw"
		expect 2 tool info
		says "run session-begin again"
		check "something was stored" grep -q "$(cat "$T/pin")" "$DATA/cstfw-recovery/SHA256SUMS"
		expect 0 tool session-begin "$VENDOR"
		expect 0 tool info
		expect 0 tool session-end
	)
}

test_warnings() {
	begin warnings
	touch "$P/on-trial"
	(WALLVIEW_AGENT=another; recovers)
	says "WARNING: this slot is on trial"
	says "taking over the session of: touch controller flash · tester"
	check "the takeover is not logged" grep -q "takeover.*from=touch controller flash · tester" "$DATA/cstfw-writes.log"
	expect 75 tool session-end
	(WALLVIEW_AGENT=another; expect 0 tool session-end)
}

test_agent_list_lost() {
	begin agent-list-lost
	mkdir "$P/tmp/cstfw.agent-pids"
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	check "the agent stays paused when its list was not saved" normal
}

test_failed_bind() {
	begin failed-bind
	touch "$P/no-bind"
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 1 tool session-end
	says "could not be bound"
	check "a session without a driver gave up the lock" held
	expect 1 tool rehearse fail
	expect 1 tool rehearse clear
	check "a failed bind cleared the rehearsal" grep -q REHEARSAL "$DATA/cstfw-failed"
	rm "$P/no-bind"
	expect 0 tool rehearse clear
	expect 0 tool session-end
	check "session-end did not restore normal operation" normal
	begin_candidate failed-release
	touch "$P/no-bind"
	expect 1 tool release
}

test_rehearsal_reboot() {
	begin rehearsal-reboot
	expect 0 on_panel rehearse hang
	check "the hanging writer did not start" wait_for [ -s "$RUN/writer" ]
	stop_panel_run
	reboot_panel
	expect 1 tool state
	says "next: session-begin <vendor image>, then rehearse clear"
	expect 2 tool rehearse clear
	expect 0 tool session-begin "$VENDOR"
	expect 0 tool rehearse clear
	expect 0 tool session-end
	check "marks are left" no_marks
	check "the chip was touched by a rehearsal" [ "$(transfers)" = 0 ]
}

test_agent_name() {
	new_panel agent-name
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	(
		WALLVIEW_AGENT=
		for words in "session-begin $VENDOR" info boot-check boot-checksum "watch 0 1" release session-end touch-lost "rehearse fail" \
			"rehearse clear" "flash $VENDOR $VENDOR_CHECKSUM --erase-and-program" "return $P/manifest --erase-and-program"; do
			expect 2 tool $words
			says "set WALLVIEW_AGENT"
		done
		check "a command without a name reached the panel" [ ! -e "$P/ssh-calls" ]
		expect 0 tool state
		expect 96 tool follow
		recovers
	)
}

test_watch() {
	new_panel watch
	expect 2 tool watch 0 1
	says "no session is open"
	expect 0 tool session-begin "$VENDOR"
	expect 0 tool watch 0 1
	says "T "
	check "watch did not bind the driver again" bound
	for words in "0 1 0xd106" "0 1 0xd109" "0 1 0xd10a" "0 1 0xd10e" "0 1 0xd101" "0 1 0xD105" "0 1 d105" "0 1 53509" "1001 1" "0 0" \
		"0 121" "0 x" "0 1 0xd105 1" "0"; do
		expect 2 tool watch $words
		expect 2 on_panel watch $words
	done
	check "a refused watch sent something" [ "$(transfers)" = 0 ]
	expect 0 tool watch 0 1 0xd105
	check "watch did not send D1 05" [ "$(grep -c "^w d1" "$P/trace")" = 1 ]
	check "watch sent another command" grep -qx "w d1 05" "$P/trace"
	check "watch bound the driver to a sleeping chip" unbound
	expect 0 tool boot-check
	check "watch changed the chip" chip_holds "$VENDOR"
	expect 0 tool session-end
	check "session-end did not restore normal operation" normal
}

unbound() {
	! bound
}

test_torn_page() {
	begin torn-page
	manifest "$P/manifest" first "$CANDIDATE" 0x11111111 "$VENDOR_CHECKSUM"
	echo "torn 7" > "$P/faults"
	expect 137 tool flash "$P/manifest" "$VENDOR_CHECKSUM" --erase-and-program
	check "a half-written page did not keep the panel blocked" blocked
	: > "$P/faults"
	expect 2 tool return "$P/manifest" --erase-and-program
	recovers
	expect 0 tool session-end
}

test_tmp_full() {
	if [ "$(uname)" != Linux ] || ! sudo -n true 2> /dev/null; then
		echo "skipped: a full /tmp needs Linux and sudo"
		return
	fi
	new_panel tmp-full
	sudo mount -t tmpfs -o "size=2m,uid=$(id -u)" tmpfs "$P/tmp"
	expect 0 tool session-begin "$VENDOR"
	dd if=/dev/zero of="$P/tmp/filler" bs=1024 count=4096 2> /dev/null
	expect 2 tool recover "$VENDOR" --erase-and-program
	says "free some space"
	check "something was sent to the chip" [ "$(transfers)" = 0 ]
	rm "$P/tmp/filler"
	recovers
	fill='dd if=/dev/zero of="$P/tmp/filler" bs=1024 count=4096 2> /dev/null'
	echo "$fill" > "$P/on-pause"
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	check "a full /tmp left the agent paused after a good write" normal
	rm "$P/tmp/filler"
	log=$RUN/log
	{
		echo "head -c \$((4096 - \$(wc -c < '$log'))) /dev/zero >> '$log'"
		echo "$fill"
	} > "$P/on-pause"
	expect 6 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	check "a write without its success line restored normal operation" blocked
	rm "$P/on-pause" "$P/tmp/filler"
	recovers
	expect 0 tool session-end
	check "session-end left the agent paused" normal
	stop_panel
	sudo umount "$P/tmp"
}

probe() {
	"$T/repo/tools/perf/panel-touchprobe.sh" root@panel 1 "$1" > "$P/out" 2>&1
}

test_touchprobe() {
	mkdir -p "$T/repo/tools/perf"
	cp "$REPO/tools/perf/panel-touchprobe.sh" "$T/repo/tools/perf/"
	cp "$REPO/tools/panel-lock.sh" "$T/repo/tools/"
	echo 'print("parsed")' > "$T/repo/tools/perf/touchprobe.py"
	new_panel touchprobe
	printf '#!/bin/sh\necho probed\n' > "$P/probe"
	expect 0 probe free
	check "the probe kept the lock" free
	expect 0 tool session-begin "$VENDOR"
	(WALLVIEW_AGENT=another; expect 75 probe foreign)
	(unset WALLVIEW_AGENT; expect 75 probe nameless)
	expect 0 probe session
	expect 0 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 0 probe after-write
	check "the probe gave up the session" held
	(
		exec 9>> "$P/tmp/cstfw.alive"
		flock -n 9
		expect 2 probe busy
	)
	echo "fail 60 100000" > "$P/faults"
	expect 1 tool flash "$VENDOR" "$VENDOR_CHECKSUM" --erase-and-program
	expect 2 probe failed
	: > "$P/faults"
	recovers
	expect 0 tool session-end
	expect 0 probe afterwards
	check "the probe kept the lock" free
}

build_tools
for name in ${TESTS:-session session_refusals candidate second_candidate silent_candidate failing_return manifests runner_checks limits rehearsals live_writer locks reboot slot_write data_read_only log_unwritable data_full tools_absent touch_lost unproven_chip unwritten_session wrong_uploads silent_success release_other by_hand hung_read stuck_runner hung_writer writer_without_runner return_approval interrupted_runs changed_pin warnings agent_list_lost failed_bind rehearsal_reboot agent_name watch torn_page tmp_full touchprobe}; do
	"test_$name"
done
finish "touch flash tool: all checks passed"
