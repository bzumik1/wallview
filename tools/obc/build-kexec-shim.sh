#!/bin/sh
set -eu
[ $# -eq 1 ] || { echo "usage: $0 OUT.bin" >&2; exit 2; }
cross=${CROSS_COMPILE-aarch64-linux-gnu-}
src=$(cd "$(dirname "$0")" && pwd)/kexec-shim.S
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
"${cross}as" -o "$work/shim.o" "$src"
"${cross}ld" -Ttext=0 -e _start --build-id=none -o "$work/shim.elf" "$work/shim.o"
"${cross}objcopy" -O binary -j .text "$work/shim.elf" "$1"
"${cross}objdump" -D -b binary -m aarch64 "$1" > "$1.dis"
sha256sum "$1"
