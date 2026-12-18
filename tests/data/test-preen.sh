#!/bin/sh

overlay=$(cd "$(dirname "$0")/../../buildroot/board/wallview/rootfs-overlay" && pwd)
export WALLVIEW_STORAGE_LIB=$overlay/usr/lib/wallview/storage
work=$(mktemp -d) || exit 1
trap 'rm -rf "$work"' EXIT
export WALLVIEW_DATA_RUN=$work WALLVIEW_USERDATA_RUN=$work WALLVIEW_DATA_KMSG=$work/log WALLVIEW_USERDATA_KMSG=$work/log
export WALLVIEW_MOUNTS=$work/mounts
echo 'root / ext4 ro 0 0' > "$WALLVIEW_MOUNTS"
export PATH=$work:$PATH
cat > "$work/e2fsck" <<'CHECK'
#!/bin/sh
echo checked >> "$WALLVIEW_DATA_RUN/calls"
echo "$diagnostic"
exit "$status"
CHECK
chmod +x "$work/e2fsck"
fail() { echo "$script: $*" >&2; exit 1; }
for script in "$overlay"/etc/init.d/S05wallview-data "$overlay"/etc/init.d/S08wallview-userdata; do
	(
		. "$script"
		LOOP=/dev/fixture
		DEVICE=$LOOP
		MOUNT=/fixture
		mountpoint() { return 1; }
		timeout() { shift; "$@"; }
		bounded() { shift; "$@"; }
		export status=1 diagnostic=
		check() {
			case $LABEL in
			wallview-data) run_fsck -p ;;
			*) try_fsck -p ;;
			esac
		}
		case $LABEL in
		wallview-data) latch=$RUN/storage-restart ;;
		*) latch=$RUN/userdata-restart ;;
		esac
		real_out=$FSCK_OUT
		FSCK_OUT=$work/missing/log
		check && fail "accepted unopened log"
		[ ! -e "$work/calls" ] || fail "ran without a writable log"
		FSCK_OUT=$real_out
		rm -rf "$latch"
		mkdir "$latch"
		check && fail "preexisting interlock ignored"
		[ ! -e "$work/calls" ] || fail "ran without reservation"
		rmdir "$latch"
		(mkdir() { return 1; }; check) && fail "failed interlock ignored"
		[ ! -e "$work/calls" ] || fail "ran on full run directory"
		(grep() { return 2; }; check) && fail "failed log scan accepted"
		rm -rf "$latch"
		(timeout() { return 1; }; bounded() { return 1; }; check) && fail "wrapper failure accepted"
		[ -d "$latch" ] || fail "interrupted check unlocked"
		check && fail "same boot retry allowed"
		rm -rf "$latch"
		for status in 2 3; do
			diagnostic="Input/output error"
			check
			[ "$?" = 1 ] && [ -d "$latch" ] || fail "restart lost after diagnostic"
			diagnostic=
			check && fail "service restart unlocked"
			rm -rf "$latch"
		done
		status=0
		check || fail "fresh boot check failed"
		status=1
		check || fail "corrected volume rejected"
		for reset in orderly power-loss watchdog; do
			status=2
			check
			[ "$?" = 1 ] || fail "no restart before $reset"
			RUN=$(mktemp -d "$work/$reset.XXXXXX") || exit 1
			latch=$RUN/${latch##*/}
			FSCK_OUT=$RUN/check.log
			status=8
			check && fail "$reset bypassed fresh preen"
			status=0
			check || fail "fresh preen rejected after $reset"
		done
		if [ "$LABEL" = wallview-user ]; then
			(userdata_mounted() { return 0; }; mv() { return 1; }; publish_ready) && fail "publication failure ignored"
			(userdata_mounted() { return 1; }; publish_ready) && fail "late remount accepted"
		fi
		rm -f "$work/calls"
		(WALLVIEW_MOUNTS=$work/missing; check) && fail "unreadable mounts accepted"
		[ ! -e "$work/calls" ] || fail "checked with unknown mounts"
		(
			WALLVIEW_MOUNTS=$work/missing
			attach() { return 0; }
			area_extent_ok() { return 0; }
			checking_pid() { return 1; }
			make_file_system() { touch "$work/erased"; }
			format_userdata() { touch "$work/erased"; }
			MOUNT=$work
			STORAGE_READY=$work/ready
			touch "$STORAGE_READY"
			format --yes-erase-data
		) && fail "erase accepted unknown mount table"
		[ ! -e "$work/erased" ] || fail "erase attempted"
	) > "$work/result" 2>&1 || { cat "$work/result"; exit 1; }
done
echo "Preen interlocks passed"
