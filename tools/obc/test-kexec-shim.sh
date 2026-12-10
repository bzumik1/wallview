#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cross=${CROSS_COMPILE-aarch64-linux-gnu-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
sh "$here/build-kexec-shim.sh" "$work/shim.bin"
python3 -I "$here/kexec-shim-check.py" "$work/shim.bin" "$work/shim.bin.dis"
failed=0

mutate() {
	python3 -I -c '
import struct
import sys

data = bytearray(open(sys.argv[1], "rb").read())
offset, word = sys.argv[3].split(":")
offset = int(offset, 0)
old = struct.unpack_from("<I", data, offset)[0]
new = old + int(word[1:]) if word.startswith("+") else int(word, 0)
struct.pack_into("<I", data, offset, new)
open(sys.argv[2], "wb").write(data)
' "$work/shim.bin" "$work/bad.bin" "$1"
	"${cross}objdump" -D -b binary -m aarch64 "$work/bad.bin" > "$work/bad.dis"
}

expect_reject() {
	if python3 -I "$here/kexec-shim-check.py" "$2" "$3" >"$work/bad.out"; then
		echo "NOT REJECTED: $1"
		failed=1
	elif [ -n "$4" ] && ! grep -q "$4" "$work/bad.out"; then
		echo "REJECTED FOR ANOTHER REASON: $1: $(cat "$work/bad.out")"
		failed=1
	else
		echo "rejected $1: $(cat "$work/bad.out")"
	fi
}

for mutation in 0x4c:0xd503201f 0x50:0xb9000949 0x9c:0xd2800000 0xa0:+32 0xa8:0xd503201f 0x38:0x00000000 0x40:0xd2a00009 0x08:0x00080000 0x10:0x00100000 0x18:0x00000002 0x4c:0xf9000149; do
	mutate "$mutation"
	expect_reject "mutation $mutation" "$work/bad.bin" "$work/bad.dis" ""
done
mutate 0x40:0x52bffffd
expect_reject "mutation 0x40:0x52bffffd" "$work/bad.bin" "$work/bad.dis" "writes w29"
expect_reject "disassembly of another binary" "$work/bad.bin" "$work/shim.bin.dis" "is not the word in the binary"
[ "$failed" = 0 ] || exit 1
echo "kexec shim tests passed"
