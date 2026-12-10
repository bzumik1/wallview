#!/bin/sh
set -eu

[ $# -eq 2 ] || { echo "usage: sudo $0 IDBLOADER ITB   (as test-obc-stage.sh)" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp "$here/test-obc-stage.sh" "$tmp/"
original=$here/obc-stage.sh
mutated=$tmp/obc-stage.sh
idb=$(readlink -f "$1")
itb=$(readlink -f "$2")

mutant() {
	awk -v fn="$2" '$0 == fn "() {" { inside = 1 } { print (inside ? "@" : " ") $0 } $0 == "}" { inside = 0 }' "$original" |
		sed -e "/^@/{" -e "$3" -e "}" | sed 's/^[@ ]//' > "$mutated"
	if cmp -s "$original" "$mutated"; then
		echo "FAIL $1: the mutation changes nothing"
		exit 1
	fi
	sh -n "$mutated" || { echo "FAIL $1: the mutant does not parse"; exit 1; }
	if sh "$tmp/test-obc-stage.sh" "$idb" "$itb" > "$tmp/log" 2>&1; then
		echo "FAIL $1: the test passes"
		exit 1
	fi
	if ! grep -q "^ok .*$4" "$tmp/log" || ! grep -q '^FAIL: ' "$tmp/log"; then
		echo "FAIL $1: the test stopped somewhere else"
		tail -20 "$tmp/log"
		exit 1
	fi
	echo "caught $1: $(grep '^FAIL: ' "$tmp/log" | head -1)"
}

before="s1, s2\|way-back restores"
mutant "smatek under a live header" cmd_smatek 's/need_header_zero/:/' "$before"
mutant "smatek without the copy 2 check" cmd_smatek 's/check_copy2/:/' "$before"
mutant "smatek without the backup check" cmd_smatek 's/check_backup "$1" "$2"/slice "$1" "$HEADER" "$COPY1_SECTORS" "$TMP\/bcopy1"/' "$before"
mutant "smatek without the body check" cmd_smatek 's/on_disk_or_stop .*/:/' "$before"
mutant "smatek without the idbloader pin" cmd_smatek 's/check_idb "$1" "$2"/take "$1" "$2" idb; IDB_SECTORS=$(file_sectors "$1")/' "$before"
mutant "smatek writes the marker" cmd_smatek 's/^@\(	write_disk .*\)/@\1; write_word "$MARKER_SECTOR" TRIL "marker TRIL"/' "$before"
mutant "smatek clears the marker" cmd_smatek 's/^@\(	write_disk .*\)/@\1; write_word "$MARKER_SECTOR" "" "zero to the marker"/' "$before"
mutant "smatek writes the header" cmd_smatek 's/^@\(	write_disk .*\)/@\1; write_disk "$1" 0 "$HEADER" 1 "idbloader header"/' "$before"
mutant "smatek writes one sector less" cmd_smatek 's/write_disk "$TMP\/itb" 0 "$SMATEK_START" "$ITB_SECTORS"/write_disk "$TMP\/itb" 0 "$SMATEK_START" $((ITB_SECTORS - 1))/' "$before"
mutant "smatek skips a file that starts right" cmd_smatek 's/disk_is "$SMATEK_START" "$ITB_SECTORS" "$TMP\/itb"; then/slice "$TMP\/itb" 0 1 "$TMP\/one"; disk_is "$SMATEK_START" 1 "$TMP\/one"; then say "smatek before: this u-boot.itb"; return/' "$before"
mutant "smatek hides a cut write" cmd_smatek 's/NOT this u-boot.itb/this u-boot.itb/' "$before"
mutant "s2 brings the new u-boot.itb" cmd_s2 's/disk_is "$SMATEK_START" "$ITB_SECTORS" "$TMP\/itb"/true/' "$before"
mutant "s2 checks only the first sector of u-boot.itb" cmd_s2 's/disk_is "$SMATEK_START" "$ITB_SECTORS" "$TMP\/itb"/{ slice "$TMP\/itb" 0 1 "$TMP\/one"; disk_is "$SMATEK_START" 1 "$TMP\/one"; }/' "$before"
pairs="ways back after smatek"
mutant "s2 takes the 666 MHz idbloader without the fallback" cmd_s2 's/check_pair .*/:/' "$pairs"
mutant "arm takes the 666 MHz idbloader without the fallback" cmd_arm 's/check_pair .*/:/' "s2 takes the 666 MHz idbloader only"
mutant "the pair check takes any u-boot.itb" check_pair 's/\[ "$2" = "$KEY_ITB_PIN" \]/true/' "$pairs"
mutant "the pair check only warns" check_pair 's/die/echo/' "$pairs"
mutant "the pair check refuses the older idbloader too" check_pair 's/\[ "$1" != "$FALLBACK_IDB" \]/false/' "state of the vendor layout"
mutant "the pair check asks for the proven u-boot.itb" check_pair 's/"$KEY_ITB_PIN" \]/"$ITB_PIN" ]/' "$pairs"
mutant "a hook for the idbloader of the pair on the eMMC" check_hooks 's/${OBC_FALLBACK_IDB+x}//' "bad disk"
mutant "any u-boot.itb is taken" check_itb 's/^@	\*) die .*/@	*) ;;/' "bad itb"
mutant "arm without the u-boot.itb check" cmd_arm 's/on_disk_or_stop "$SMATEK_START".*/:/' "arm stops on a bad copy 2"
mutant "arm checks only the first sector of u-boot.itb" cmd_arm 's/on_disk_or_stop "$SMATEK_START" "$ITB_SECTORS" "$TMP\/itb"/slice "$TMP\/itb" 0 1 "$TMP\/one"; on_disk_or_stop "$SMATEK_START" 1 "$TMP\/one"/' "$before"
mutant "arm writes the header before the marker" cmd_arm 's/^@	write_word .*/@	write_disk "$1" 0 "$HEADER" 1 "idbloader header"; write_word "$MARKER_SECTOR" TRIL "marker TRIL"/' "$before"
mutant "a failed write goes on" write_disk 's/die "write of $what failed, read the state before anything else"/:/' "$before"
mutant "no read-back" write_disk 's/^@	\[ "$(disk_sha .*/@	:/' "$before"
mutant "no flush" write_disk 's/conv=fsync,notrunc/conv=notrunc/' "$before"
mutant "a hook for the new pin on the eMMC" check_hooks 's/${OBC_KEY_ITB_PIN+x}//' "bad disk"
raced="tries4: needs the registers"
mutant "the file is hashed, not the copy" take 's/file_sha "$TMP\/$3"/file_sha "$1"/' "a file that changes after its hash"
mutant "the copy is made after the hash" take 's/^@	cat .*/@	:/; s/^@	\[ "$(file_sha "$TMP\/$3")" \(.*\)/@	[ "$(file_sha "$1")" \1; cat "$1" > "$TMP\/$3"/' "$raced"
mutant "check_idb reads the header from the file" check_idb 's/header_fields "$TMP\/idb"/header_fields "$1"/' "$raced"
mutant "check_itb pads the file" check_itb 's/if="$TMP\/itb.raw"/if="$1"/' "$raced"
mutant "check_backup slices the file" check_backup 's/slice "$TMP\/backup"/slice "$1"/' "$raced"
mutant "state compares with the file" cmd_state 's/slice "$TMP\/idb"/slice "$1"/' "$raced"
mutant "verify compares with the idbloader file" cmd_verify 's/slice "$TMP\/idb"/slice "$3"/' "$raced"
mutant "verify compares with the backup file" cmd_verify 's/slice "$TMP\/backup"/slice "$1"/' "$raced"
mutant "verify compares the header with the idbloader file" cmd_verify 's/slice "$TMP\/idb" 0 1/slice "$3" 0 1/' "$raced"
mutant "verify compares the header with the backup file" cmd_verify 's/slice "$TMP\/backup" "$HEADER" 1/slice "$1" "$HEADER" 1/' "$raced"
mutant "verify compares the body with the backup file" cmd_verify 's/slice "$TMP\/backup" $((HEADER + 1))/slice "$1" $((HEADER + 1))/' "$raced"
mutant "s2 writes from the idbloader file" cmd_s2 's/write_disk "$TMP\/idb"/write_disk "$1"/' "$raced"
mutant "smatek compares the body with the file" cmd_smatek 's/slice "$TMP\/idb"/slice "$1"/' "$raced"
mutant "arm compares the body with the file" cmd_arm 's/slice "$TMP\/idb"/slice "$1"/' "$raced"
mutant "arm writes the header from the file" cmd_arm 's/write_disk "$TMP\/idb"/write_disk "$1"/' "$raced"
mutant "way-back writes from the backup file" cmd_way_back 's/write_disk "$TMP\/backup"/write_disk "$1"/' "$raced"
