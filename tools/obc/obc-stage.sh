#!/bin/sh
set -eu

DISK=${OBC_DISK:-/dev/mmcblk0}
LOCK_DIR=${OBC_LOCK_DIR:-/tmp/wallview-panel.lock}
REGS=${OBC_REGS:-yes}
DEVMEM=${OBC_DEVMEM:-devmem}
BOOT_TOOL=${OBC_BOOT_TOOL:-wallview-boot}
NO_REBOOT=${OBC_NO_REBOOT:-/run/wallview/no-reboot}
HOLD_SECONDS=900
IDB_PINS=${OBC_IDB_PIN:-6c00ce4e850e9de623603bc56028df12aa6b7d31af34d326ab9545fbf2e18b6f 7952d03aeec66387d2a93462e2d7e02d06c01278b6b7a36ad7fc43863984954b 6c9de3f4712a0edd65ab5d1b894d15310a3a14cf6110c7a74fdc0fb7a22564ec}
ITB_PIN=${OBC_ITB_PIN:-7239bcde182e3f456c96467d3b8918bc911a052f42e94a292f4ec858085da904}
SMATEK_START=5850112
SMATEK_SECTORS=32768
MARKER_SECTOR=$((SMATEK_START + SMATEK_SECTORS - 1))
HEADER=64
COPY2=1088
COPY1_SECTORS=$((COPY2 - HEADER))
BACKUP_SECTORS=16384
KEY_ITB_PIN=${OBC_KEY_ITB_PIN:-cbc9332a75665ce3411e6841dfdeb1bf11648b356a1b5c0e7f17421a998f9b32}
FALLBACK_IDB=${OBC_FALLBACK_IDB:-6c9de3f4712a0edd65ab5d1b894d15310a3a14cf6110c7a74fdc0fb7a22564ec}
IDB_MAGIC=267430485
OS_REG7=0xff01021c
OS_REG7_TRIES4=0x57565404
CRU_GLB_RST_CON=0xff2b00c0
CRU_GLB_RST_ST=0xff2b00b4
RK809_REGISTERS=/sys/kernel/debug/regmap/0-0020/registers

WRITE=no
SYNC=yes
OWNER=
HELD=no
PRIOR_HOLD=no
COPY2_ADVICE="Do not reboot. If the marker is not zero, run disarm; if sector $HEADER holds a valid header, run copy2 BACKUP SHA256, otherwise tell Jakub"

usage() {
	cat >&2 <<EOF
usage: $0 [--no-sync] [--write --lock 'LOCK OWNER TEXT'] COMMAND [ARGS]
  state [IDBLOADER SHA256]            read-only report of the boot areas
  verify BACKUP SHA256 IDBLOADER SHA256 ITB SHA256
                                      read-only comparison of sectors 0-$((BACKUP_SECTORS - 1)) with the backup and of smatek with u-boot.itb
  s1 BACKUP SHA256                    zero sector $HEADER (the header of ID block copy 1)
  s2 BACKUP SHA256 IDBLOADER SHA256 ITB SHA256
                                      needs sector $HEADER zero: u-boot.itb to smatek, marker WTRY, idbloader body, then its header
  arm BACKUP SHA256 IDBLOADER SHA256 ITB SHA256
                                      needs the body and u-boot.itb on disk: marker TRIL, then the idbloader header to sector $HEADER
  smatek BACKUP SHA256 IDBLOADER SHA256 ITB SHA256
                                      needs sector $HEADER zero and the body on disk: u-boot.itb to smatek, nothing else; arm follows
  rearm BACKUP SHA256                 marker TRIL
  disarm                              marker zero
  tries4 BACKUP SHA256                OS_REG7 = $OS_REG7_TRIES4 (volatile)
  way-back BACKUP SHA256              sector $HEADER zero, marker zero, sectors $((HEADER + 1))-$((COPY2 - 1)), then sector $HEADER from the backup
  copy2 BACKUP SHA256                 needs a valid header in sector $HEADER and the marker zero: sectors $COPY2-$((COPY2 + COPY1_SECTORS - 1)) from copy 1 of the backup
IDBLOADER and ITB must be the pinned production images (idbloader.img one of $IDB_PINS, u-boot.itb $ITB_PIN).
s1, s2, arm, rearm, tries4 and way-back stop unless ID block copy 2 (sectors $COPY2-$((COPY2 + COPY1_SECTORS - 1))) has a valid header and equals copy 1 of the backup.
smatek stops on the same copy 2 check. It, arm and verify also take the u-boot.itb with the BOOT key ($KEY_ITB_PIN); s2 takes that one only if smatek holds it already.
s2 and arm take the idbloader.img $FALLBACK_IDB, which trains at 666 MHz on every start, only with that u-boot.itb: the other one lacks the fallback to 333 MHz.
BACKUP is sectors 0-$((BACKUP_SECTORS - 1)) of the eMMC. Without --write every command only checks and prints what it would write.
With --write, reboots by $BOOT_TOOL and the health supervisor are held for at least $HOLD_SECONDS s. The hold is released when the command succeeds,
unless a hold was already pending before it or the command is disarm. state and verify are read-only and refuse --write.
--no-sync is for DRAM that cannot be trusted: state, verify, s1 and disarm then never flush the mounted file systems.
EOF
	exit 2
}

die() {
	echo "STOP: $*" >&2
	exit 1
}

say() {
	echo "$*"
}

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

file_sha() {
	sha256sum "$1" | cut -d' ' -f1
}

file_sectors() {
	local size
	size=$(wc -c < "$1")
	[ $((size % 512)) -eq 0 ] || die "${2:-$1} is $size bytes, not a whole number of sectors"
	echo $((size / 512))
}

take() {
	[ -f "$1" ] || die "no file $1"
	cat "$1" > "$TMP/$3" || die "cannot copy $1 to $TMP"
	[ "$(file_sha "$TMP/$3")" = "$2" ] || die "sha256 of $1 is not $2"
}

drop_caches() {
	[ "$SYNC" = yes ] || return 0
	sync
	echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true
}

read_disk() {
	dd if="$DISK" of="$3" bs=512 skip="$1" count="$2" iflag=direct 2>/dev/null ||
		die "direct read of $2 sectors at $1 failed"
	[ "$(wc -c < "$3")" -eq $(($2 * 512)) ] || die "short direct read of $2 sectors at $1"
}

slice() {
	dd if="$1" of="$4" bs=512 skip="$2" count="$3" 2>/dev/null || die "cannot read $3 sectors at $2 of $1"
	[ "$(wc -c < "$4")" -eq $(($3 * 512)) ] || die "$1 has fewer than $(($2 + $3)) sectors"
}

disk_sha() {
	drop_caches
	read_disk "$1" "$2" "$TMP/readback"
	file_sha "$TMP/readback"
}

is_zero() {
	dd if=/dev/zero of="$TMP/zero" bs=512 count=1 2>/dev/null || die "cannot create zero sector"
	[ "$(wc -c < "$TMP/zero")" -eq 512 ] && [ "$(wc -c < "$1")" -eq 512 ] || die "wrong zero comparison length"
	cmp -s "$1" "$TMP/zero" && return 0
	[ "$?" = 1 ] || die "zero comparison failed"
	return 1
}

word_sector() {
	dd if=/dev/zero of="$2" bs=512 count=1 2>/dev/null
	[ -z "$1" ] || printf '%s' "$1" | dd of="$2" conv=notrunc 2>/dev/null
}

write_disk() {
	local src=$1 skip=$2 seek=$3 count=$4 what=$5 want
	if [ "$WRITE" != yes ]; then
		say "dry run: would write $what: $count sectors to $seek-$((seek + count - 1))"
		return
	fi
	slice "$src" "$skip" "$count" "$TMP/part"
	want=$(file_sha "$TMP/part")
	dd if="$TMP/part" of="$DISK" bs=512 seek="$seek" count="$count" conv=fsync,notrunc 2>/dev/null ||
		die "write of $what failed, read the state before anything else"
	[ "$(disk_sha "$seek" "$count")" = "$want" ] || die "read-back of $what differs, read the state before anything else"
	say "wrote $what: $count sectors to $seek-$((seek + count - 1)), read back"
}

write_word() {
	word_sector "$2" "$TMP/word"
	write_disk "$TMP/word" 0 "$1" 1 "$3"
}

marker_of() {
	read_disk "$MARKER_SECTOR" 1 "$TMP/marker"
	if is_zero "$TMP/marker"; then
		echo zero
		return
	fi
	word_sector TRIL "$TMP/tril"
	word_sector WTRY "$TMP/wtry"
	if cmp -s "$TMP/marker" "$TMP/tril"; then
		echo TRIL
	elif cmp -s "$TMP/marker" "$TMP/wtry"; then
		echo WTRY
	else
		echo other
	fi
}

header_fields() {
	od -An -v -tu1 -N512 "$1" | awk '
	BEGIN {
		split("124 78 3 4 85 5 9 7 45 44 123 56 23 13 23 17", k, " ")
		for (i = 0; i < 256; i++)
			s[i] = i
		j = 0
		for (i = 0; i < 256; i++) {
			j = (j + s[i] + k[i % 16 + 1]) % 256
			t = s[i]; s[i] = s[j]; s[j] = t
		}
		n = 0
	}
	{
		for (f = 1; f <= NF; f++)
			b[n++] = $f
	}
	END {
		i = 0; j = 0
		for (x = 0; x < n; x++) {
			i = (i + 1) % 256
			j = (j + s[i]) % 256
			t = s[i]; s[i] = s[j]; s[j] = t
			p[x] = xor(b[x], s[(s[i] + s[j]) % 256])
		}
		printf "%d %d %d %d\n", p[0] + 256 * p[1] + 65536 * p[2] + 16777216 * p[3], p[12] + 256 * p[13], p[506] + 256 * p[507], p[508] + 256 * p[509]
	}'
}

header_valid() {
	local fields
	fields=$(header_fields "$1")
	set -- $fields
	[ "$1" = "$IDB_MAGIC" ] && [ "$2" -eq 4 ] && [ "$3" -gt 0 ] && [ "$3" -lt "$4" ] && [ $(($2 + $4)) -le "$COPY1_SECTORS" ]
}

check_idb() {
	local magic offset init boot n fields file=$1 sha=$2
	take "$1" "$2" idb
	n=$(file_sectors "$TMP/idb" "$1")
	[ "$n" -ge 8 ] && [ $((HEADER + n)) -le "$COPY2" ] || die "$1 has $n sectors, it must fit sectors $HEADER-$((COPY2 - 1))"
	fields=$(header_fields "$TMP/idb")
	set -- $fields
	magic=$1 offset=$2 init=$3 boot=$4
	[ "$magic" = "$IDB_MAGIC" ] || die "header0 magic is wrong"
	[ "$offset" -eq 4 ] || die "header0 init_offset is $offset, not 4"
	[ "$init" -gt 0 ] && [ "$init" -lt "$boot" ] || die "header0 init_size $init and init_boot_size $boot are inconsistent"
	[ $((offset + boot)) -eq "$n" ] || die "header0 init_offset $offset + init_boot_size $boot is not the file's $n sectors"
	case " $IDB_PINS " in
	*" $sha "*) ;;
	*) die "sha256 of $file is not the pinned idbloader.img $IDB_PINS" ;;
	esac
	IDB_SECTORS=$n
}

check_itb() {
	local n
	take "$1" "$2" itb.raw
	[ "$(od -An -tx1 -N4 "$TMP/itb.raw" | tr -d ' \n')" = d00dfeed ] || die "$1 is not a FIT"
	dd if="$TMP/itb.raw" of="$TMP/itb" bs=512 conv=sync 2>/dev/null || die "cannot pad the copy of $1"
	n=$(file_sectors "$TMP/itb")
	[ "$n" -lt "$SMATEK_SECTORS" ] || die "$1 does not fit smatek before the marker"
	case $2 in
	"$ITB_PIN" | "$KEY_ITB_PIN") ;;
	*) die "sha256 of $1 is not the pinned u-boot.itb $ITB_PIN or $KEY_ITB_PIN" ;;
	esac
	ITB_SECTORS=$n
}

check_pair() {
	[ "$1" != "$FALLBACK_IDB" ] || [ "$2" = "$KEY_ITB_PIN" ] ||
		die "the idbloader.img $1 trains at 666 MHz on every start and needs the fallback in the u-boot.itb $KEY_ITB_PIN; $2 lacks it"
}

check_backup() {
	take "$1" "$2" backup
	[ "$(file_sectors "$TMP/backup" "$1")" -eq "$BACKUP_SECTORS" ] || die "$1 is not sectors 0-$((BACKUP_SECTORS - 1))"
	slice "$TMP/backup" "$HEADER" "$COPY1_SECTORS" "$TMP/bcopy1"
	slice "$TMP/backup" "$COPY2" "$COPY1_SECTORS" "$TMP/bcopy2"
	header_valid "$TMP/bcopy1" || die "the backup has no valid header at $HEADER"
	cmp -s "$TMP/bcopy1" "$TMP/bcopy2" || die "copies 1 and 2 of the backup differ"
}

check_copy2() {
	drop_caches
	read_disk "$COPY2" "$COPY1_SECTORS" "$TMP/copy2"
	header_valid "$TMP/copy2" || die "ID block copy 2 on disk has no valid header; nothing written. $COPY2_ADVICE"
	cmp -s "$TMP/copy2" "$TMP/bcopy1" || die "ID block copy 2 on disk differs from copy 1 of the backup; nothing written. $COPY2_ADVICE"
}

check_disk() {
	local base part
	[ -b "$DISK" ] || die "$DISK is not a block device"
	base=$(basename "$DISK")
	part=/sys/class/block/${base}p16
	[ -d "$part" ] || die "no ${base}p16"
	[ "$(cat "$part/start")" -eq "$SMATEK_START" ] || die "${base}p16 does not start at $SMATEK_START"
	[ "$(cat "$part/size")" -eq "$SMATEK_SECTORS" ] || die "${base}p16 is not $SMATEK_SECTORS sectors"
	grep -qx 'PARTNAME=smatek' "$part/uevent" || die "${base}p16 is not named smatek"
}

check_lock() {
	[ "$WRITE" = yes ] || return 0
	[ -n "$OWNER" ] || die "--write needs --lock"
	[ "$(cat "$LOCK_DIR/owner" 2>/dev/null)" = "$OWNER" ] || die "the panel lock is not held by \"$OWNER\""
}

uptime_seconds() {
	local up rest
	read -r up rest < /proc/uptime
	echo "${up%%.*}"
}

pending_hold() {
	local until
	[ -f "$NO_REBOOT" ] || return 1
	until=
	read -r until < "$NO_REBOOT" || true
	case $until in
	'' | *[!0-9]*) return 1 ;;
	esac
	[ "$(uptime_seconds)" -lt "$until" ] || return 1
	echo "$until"
}

hold_reboots() {
	local until
	command -v "$BOOT_TOOL" >/dev/null 2>&1 || die "no $BOOT_TOOL to hold reboots; nothing written"
	[ "$WRITE" = yes ] || { say "dry run: would hold reboots for $HOLD_SECONDS s ($BOOT_TOOL hold)"; return; }
	if until=$(pending_hold); then
		PRIOR_HOLD=yes
		say "reboots are already held until uptime $until s; this command does not release them"
		[ "$until" -lt $(($(uptime_seconds) + HOLD_SECONDS)) ] || return 0
	fi
	"$BOOT_TOOL" hold "$HOLD_SECONDS" || die "$BOOT_TOOL hold $HOLD_SECONDS failed; nothing written"
	HELD=yes
}

release_reboots() {
	[ "$HELD" = yes ] && [ "$PRIOR_HOLD" = no ] || return 0
	if [ "$cmd" = disarm ]; then
		say "disarm keeps the reboot hold; it ends by itself within $HOLD_SECONDS s"
		return 0
	fi
	"$BOOT_TOOL" release || say "WARNING: $BOOT_TOOL release failed; the hold ends by itself within $HOLD_SECONDS s"
}

header_state() {
	read_disk "$HEADER" 1 "$TMP/h"
	if is_zero "$TMP/h"; then
		echo zero
	elif [ -n "${1:-}" ] && cmp -s "$TMP/h" "$1"; then
		echo idbloader
	elif header_valid "$TMP/h"; then
		echo other-valid
	else
		echo invalid
	fi
}

need_header_zero() {
	local h
	drop_caches
	h=$(header_state)
	[ "$h" = zero ] && return
	[ "$WRITE" = yes ] || { say "dry run: sector $HEADER is $h, not zero; with --write this stops here (run s1 first)"; return; }
	die "sector $HEADER is $h, not zero; run s1 first"
}

zero_header() {
	write_word "$HEADER" "" "zero to sector $HEADER"
}

reg() {
	if [ "$REGS" = yes ]; then
		"$DEVMEM" "$1" 32
	else
		echo n/a
	fi
}

cmd_state() {
	local h c2 buck marker
	drop_caches
	if [ $# -eq 2 ]; then
		check_idb "$1" "$2"
		slice "$TMP/idb" 0 1 "$TMP/idbh"
		h=$(header_state "$TMP/idbh")
	else
		h=$(header_state)
	fi
	read_disk "$COPY2" 1 "$TMP/c2"
	if header_valid "$TMP/c2"; then c2=valid; else c2=INVALID; fi
	buck=n/a
	[ "$REGS" != yes ] || buck=$(sed -n 's/^c6: //p' "$RK809_REGISTERS" 2>/dev/null || echo n/a)
	say "header (sector $HEADER): $h"
	say "copy 2 header (sector $COPY2): $c2"
	marker=$(marker_of) || die "cannot determine marker"
	say "marker (sector $MARKER_SECTOR): $marker"
	say "OS_REG7: $(reg $OS_REG7)"
	say "CRU_GLB_RST_CON: $(reg $CRU_GLB_RST_CON)"
	say "CRU_GLB_RST_ST: $(reg $CRU_GLB_RST_ST)"
	say "RK809 BUCK4_CMIN: $buck"
	case $h in
	zero) say "next start: vendor chain from copy 2" ;;
	idbloader) say "next start: open chain from copy 1" ;;
	other-valid) say "next start: copy 1 as it is (vendor if this is the backup)" ;;
	invalid) say "next start: UNKNOWN, copy 1 header is neither zero nor valid" ;;
	esac
}

disk_is() {
	[ "$(disk_sha "$1" "$2")" = "$(file_sha "$3")" ]
}

cmd_verify() {
	local h body tail rest marker
	check_backup "$1" "$2"
	check_idb "$3" "$4"
	check_itb "$5" "$6"
	slice "$TMP/idb" 0 1 "$TMP/idbh"
	slice "$TMP/idb" 1 $((IDB_SECTORS - 1)) "$TMP/body"
	slice "$TMP/backup" "$HEADER" 1 "$TMP/bh"
	slice "$TMP/backup" $((HEADER + 1)) $((IDB_SECTORS - 1)) "$TMP/bbody"
	slice "$TMP/backup" 0 "$HEADER" "$TMP/b0"
	slice "$TMP/backup" $((HEADER + IDB_SECTORS)) $((COPY2 - HEADER - IDB_SECTORS)) "$TMP/btail"
	slice "$TMP/backup" "$COPY2" $((BACKUP_SECTORS - COPY2)) "$TMP/brest"
	if disk_is "$HEADER" 1 "$TMP/bh"; then h=backup
	elif disk_is "$HEADER" 1 "$TMP/idbh"; then h=idbloader
	else h=$(header_state); fi
	if disk_is $((HEADER + 1)) $((IDB_SECTORS - 1)) "$TMP/body"; then body=idbloader
	elif disk_is $((HEADER + 1)) $((IDB_SECTORS - 1)) "$TMP/bbody"; then body=backup
	else body=other; fi
	tail=backup
	disk_is 0 "$HEADER" "$TMP/b0" && disk_is $((HEADER + IDB_SECTORS)) $((COPY2 - HEADER - IDB_SECTORS)) "$TMP/btail" || tail=DIFFERS
	rest=backup
	disk_is "$COPY2" $((BACKUP_SECTORS - COPY2)) "$TMP/brest" || rest=DIFFERS
	say "sector $HEADER: $h"
	say "sectors $((HEADER + 1))-$((HEADER + IDB_SECTORS - 1)): $body"
	say "sectors 0-$((HEADER - 1)) and $((HEADER + IDB_SECTORS))-$((COPY2 - 1)): $tail"
	say "sectors $COPY2-$((BACKUP_SECTORS - 1)): $rest"
	if disk_is "$SMATEK_START" "$ITB_SECTORS" "$TMP/itb"; then say "smatek: u-boot.itb"; else say "smatek: NOT u-boot.itb"; fi
	marker=$(marker_of) || die "cannot determine marker"
	say "marker (sector $MARKER_SECTOR): $marker"
}

cmd_s1() {
	check_backup "$1" "$2"
	check_copy2
	zero_header
}

cmd_s2() {
	check_backup "$1" "$2"
	shift 2
	check_idb "$1" "$2"
	check_itb "$3" "$4"
	check_pair "$2" "$4"
	check_copy2
	need_header_zero
	[ "$4" = "$ITB_PIN" ] || disk_is "$SMATEK_START" "$ITB_SECTORS" "$TMP/itb" ||
		die "s2 takes the u-boot.itb $4 only if smatek holds it already; write it with smatek"
	write_disk "$TMP/itb" 0 "$SMATEK_START" "$ITB_SECTORS" "u-boot.itb to smatek"
	write_word "$MARKER_SECTOR" WTRY "marker WTRY"
	write_disk "$TMP/idb" 1 $((HEADER + 1)) $((IDB_SECTORS - 1)) "idbloader body"
	write_disk "$TMP/idb" 0 "$HEADER" 1 "idbloader header"
}

on_disk_or_stop() {
	disk_is "$1" "$2" "$3" && return
	[ "$WRITE" = yes ] || { say "dry run: $4 on disk differs; with --write this stops here"; return; }
	die "$4 on disk differs; run $5 or way-back"
}

cmd_arm() {
	check_backup "$1" "$2"
	shift 2
	check_idb "$1" "$2"
	check_itb "$3" "$4"
	check_pair "$2" "$4"
	check_copy2
	need_header_zero
	slice "$TMP/idb" 1 $((IDB_SECTORS - 1)) "$TMP/body"
	on_disk_or_stop $((HEADER + 1)) $((IDB_SECTORS - 1)) "$TMP/body" "the idbloader body" s2
	on_disk_or_stop "$SMATEK_START" "$ITB_SECTORS" "$TMP/itb" "u-boot.itb in smatek" "smatek with the file that is meant,"
	write_word "$MARKER_SECTOR" TRIL "marker TRIL"
	write_disk "$TMP/idb" 0 "$HEADER" 1 "idbloader header"
}

cmd_smatek() {
	check_backup "$1" "$2"
	shift 2
	check_idb "$1" "$2"
	check_itb "$3" "$4"
	check_copy2
	need_header_zero
	slice "$TMP/idb" 1 $((IDB_SECTORS - 1)) "$TMP/body"
	on_disk_or_stop $((HEADER + 1)) $((IDB_SECTORS - 1)) "$TMP/body" "the idbloader body" s2
	if disk_is "$SMATEK_START" "$ITB_SECTORS" "$TMP/itb"; then
		say "smatek before: this u-boot.itb"
	else
		say "smatek before: NOT this u-boot.itb (another one or a write cut off)"
	fi
	write_disk "$TMP/itb" 0 "$SMATEK_START" "$ITB_SECTORS" "u-boot.itb to smatek"
}

cmd_tries4() {
	local value
	[ "$REGS" = yes ] || die "tries4 needs the panel's registers"
	check_backup "$1" "$2"
	check_copy2
	if [ "$WRITE" != yes ]; then
		say "dry run: would write $OS_REG7_TRIES4 to OS_REG7 (now $(reg $OS_REG7))"
		return
	fi
	"$DEVMEM" "$OS_REG7" 32 "$OS_REG7_TRIES4"
	value=$(reg $OS_REG7)
	case $value in
	0x | 0x*[!0-9a-fA-F]*) die "OS_REG7 reads $value" ;;
	0x*) ;;
	*) die "OS_REG7 reads $value" ;;
	esac
	[ $((value)) -eq $((OS_REG7_TRIES4)) ] || die "OS_REG7 reads $value"
	say "OS_REG7 = $OS_REG7_TRIES4"
}

cmd_rearm() {
	check_backup "$1" "$2"
	check_copy2
	write_word "$MARKER_SECTOR" TRIL "marker TRIL"
}

cmd_way_back() {
	check_backup "$1" "$2"
	check_copy2
	zero_header
	write_word "$MARKER_SECTOR" "" "zero to the marker"
	write_disk "$TMP/backup" $((HEADER + 1)) $((HEADER + 1)) $((COPY1_SECTORS - 1)) "backup body of copy 1"
	write_disk "$TMP/backup" "$HEADER" "$HEADER" 1 "backup header of copy 1"
}

cmd_copy2() {
	local marker
	check_backup "$1" "$2"
	drop_caches
	read_disk "$HEADER" 1 "$TMP/h"
	header_valid "$TMP/h" || die "sector $HEADER holds no valid header, so copy 2 is the only ID block; nothing written. Do not reboot, tell Jakub"
	marker=$(marker_of)
	if [ "$marker" != zero ]; then
		[ "$WRITE" = yes ] || { say "dry run: the marker is $marker, not zero; with --write this stops here (run disarm first)"; return; }
		die "the marker is $marker, not zero; nothing written. Do not reboot, run disarm first"
	fi
	write_disk "$TMP/bcopy1" 0 "$COPY2" "$COPY1_SECTORS" "copy 1 of the backup to ID block copy 2"
	[ "$WRITE" = yes ] || return 0
	check_copy2
	say "ID block copy 2 equals copy 1 of the backup"
}

is_emmc() {
	local target id
	target=$(readlink -f "$1" 2>/dev/null) || target=$1
	[ "$target" != /dev/mmcblk0 ] || return 0
	[ -b "$target" ] || return 1
	id=$(stat -L -c '%t:%T' "$target")
	[ "$id" = b3:0 ] && return 0
	[ -b /dev/mmcblk0 ] && [ "$id" = "$(stat -L -c '%t:%T' /dev/mmcblk0)" ]
}

check_hooks() {
	[ -n "${OBC_LOCK_DIR+x}${OBC_REGS+x}${OBC_DEVMEM+x}${OBC_IDB_PIN+x}${OBC_ITB_PIN+x}${OBC_KEY_ITB_PIN+x}${OBC_FALLBACK_IDB+x}${OBC_BOOT_TOOL+x}${OBC_NO_REBOOT+x}" ] || return 0
	! is_emmc "$DISK" || die "OBC_LOCK_DIR, OBC_REGS, OBC_DEVMEM, OBC_IDB_PIN, OBC_ITB_PIN, OBC_KEY_ITB_PIN, OBC_FALLBACK_IDB, OBC_BOOT_TOOL or OBC_NO_REBOOT set with $DISK, the eMMC; they are for tests only"
}

while [ $# -gt 0 ]; do
	case $1 in
	--write) WRITE=yes; shift ;;
	--no-sync) SYNC=no; shift ;;
	--lock) [ $# -ge 2 ] || usage; OWNER=$2; shift 2 ;;
	*) break ;;
	esac
done
[ $# -ge 1 ] || usage
cmd=$1
shift
case $cmd in
state) [ $# -eq 0 ] || [ $# -eq 2 ] || usage ;;
verify | s2 | arm | smatek) [ $# -eq 6 ] || usage ;;
s1 | rearm | tries4 | way-back | copy2) [ $# -eq 2 ] || usage ;;
disarm) [ $# -eq 0 ] || usage ;;
*) usage ;;
esac
case $cmd in
state | verify | s1 | disarm) ;;
*) [ "$SYNC" = yes ] || die "$cmd does not take --no-sync" ;;
esac
case $cmd in
state | verify) [ "$WRITE" = no ] || die "$cmd is read-only; run it without --write" ;;
esac
check_hooks
check_disk
check_lock
case $cmd in
state | verify) ;;
*) hold_reboots ;;
esac

case $cmd in
state) cmd_state "$@" ;;
verify) cmd_verify "$@" ;;
s1) cmd_s1 "$@" ;;
s2) cmd_s2 "$@" ;;
arm) cmd_arm "$@" ;;
smatek) cmd_smatek "$@" ;;
rearm) cmd_rearm "$@" ;;
disarm) write_word "$MARKER_SECTOR" "" "zero to the marker" ;;
tries4) cmd_tries4 "$@" ;;
way-back) cmd_way_back "$@" ;;
copy2) cmd_copy2 "$@" ;;
esac
release_reboots
