#!/bin/sh

HERE=$(cd "$(dirname "$0")" && pwd)
SOURCE=${1:-$HERE/../../tools/touchfw/cstfw.c}
SOURCE=$(cd "$(dirname "$SOURCE")" && pwd)/$(basename "$SOURCE")
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

python3 -B "$HERE/images.py" "$WORK" || exit 1
${CC:-cc} -O2 -Wall -Wextra -Werror ${CFLAGS:-} "-DSOURCE=\"$SOURCE\"" -o "$WORK/chip" "$HERE/chip.c" || exit 1
"$WORK/chip" sweep "$WORK/vendor.img" "$WORK/candidate.img" > "$WORK/sweep"
rc=$?
[ -z "${SWEEP_OUTPUT:-}" ] || cp "$WORK/sweep" "$SWEEP_OUTPUT"
grep FAIL "$WORK/sweep" | head -n 20
if [ "$rc" != 0 ]; then
	echo "the writer broke a rule in the simulation (rc $rc)"
	exit 1
fi
expected=$(cat "$HERE/bus-traces.sha256")
actual=$(sha256sum "$WORK/sweep" | cut -d' ' -f1)
if [ "$actual" != "$expected" ]; then
	grep ' none ' "$WORK/sweep"
	echo "the bus traffic, the delays or an exit code changed: $actual, expected $expected"
	exit 1
fi
echo "writer: $(wc -l < "$WORK/sweep" | tr -d ' ') simulated runs passed, bus traffic and delays unchanged"
