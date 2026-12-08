#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cross=${CROSS_COMPILE-aarch64-linux-gnu-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
sh "$here/build-kexec-shim.sh" "$work/shim.bin"
python3 -I "$here/kexec-shim-check.py" "$work/shim.bin" "$work/shim.bin.dis"
failed=0
for mutation in 0x4c:0xd503201f 0x50:0xb9000949 0x9c:0xd2800000 0xa0:+32 0xa8:0xd503201f 0x38:0x00000000 0x40:0xd2a00009; do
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
' "$work/shim.bin" "$work/bad.bin" "$mutation"
	"${cross}objdump" -D -b binary -m aarch64 "$work/bad.bin" > "$work/bad.dis"
	if python3 -I "$here/kexec-shim-check.py" "$work/bad.bin" "$work/bad.dis" >"$work/bad.out"; then
		echo "NOT REJECTED: mutation $mutation"
		failed=1
	else
		echo "rejected mutation $mutation: $(cat "$work/bad.out")"
	fi
done
[ "$failed" = 0 ] || exit 1
echo "kexec shim tests passed"
