#!/bin/sh
set -eu
PANEL=${1:-}
OFFSET=${2:-}
VALUE=${3:-}
SECONDS_RUN=${4:-20}
usage() {
	echo "usage: $0 root@<panel> <file offset, e.g. 0x166a> <value[:u16]|vendor> [seconds 1-120]" >&2
	echo "       $0 root@<panel> file <prepared image> [seconds 1-120]" >&2
	echo "  flashes the vendor image with one field changed (cfg[0xae] kept at 0 unless the field itself is 0x16b2)," >&2
	echo "  from the checksum the chip reports now, then records <seconds> of frame counter and INT data" >&2
	exit 2
}
[ -n "$PANEL" ] && [ -n "$OFFSET" ] && [ -n "$VALUE" ] || usage
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
FW=${FW:-$HOME/WallView/local/firmware/hynitron}
VENDOR=$FW/cst226se-vendor-0x03000001.bin
OUT=$REPO/local/touchfw-sweep
mkdir -p "$OUT"
SSH="ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10"

current=$($SSH "$PANEL" 'cat /data/wallview/cstfw-current 2>/dev/null' || true)
[ -n "$current" ] || { echo "unknown current checksum: write it to /data/wallview/cstfw-current on the panel first" >&2; exit 2; }

if [ "$VALUE" = vendor ]; then
	image=$VENDOR
	name=vendor
elif [ "$OFFSET" = file ]; then
	image=$VALUE
	name=$(basename "$VALUE" .bin)
else
	name="$(echo "$OFFSET" | tr -d x)-$(echo "$VALUE" | tr ':' '-')"
	set -- "$OFFSET=$VALUE"
	for extra in ${EXTRA:-}; do
		set -- "$@" "$extra"
		name="${name}_$(echo "$extra" | tr -d x | tr '=:' '--')"
	done
	image=$FW/sweep-$name.bin
	[ "$OFFSET" = 0x16b2 ] || set -- "$@" 0x16b2=0:u16
	[ -s "$image" ] || python3 "$HERE/cstimg.py" set "$VENDOR" "$image" "$@" > /dev/null
fi
target=$(python3 "$HERE/cstimg.py" show "$image" | sed -n 's/.*checksum \(0x[0-9a-f]*\).*/\1/p' | head -n 1)
case "$target" in 0x????????) ;; *) echo "no checksum for $image" >&2; exit 2 ;; esac
echo "image $name checksum $target, chip now $current"

if [ "$target" != "$current" ]; then
	"$HERE/panel-cstfw.sh" "$PANEL" flash "$image" "$current" --erase-and-program > "$OUT/$name-flash.log" 2>&1 && rc=0 || rc=$?
	grep -E "checksum 0x|flash done|refused|FAILED" "$OUT/$name-flash.log" || true
	if [ "$rc" != 0 ]; then
		echo "flash rc $rc: stop here. rc 255 or a lost connection: run '$HERE/panel-cstfw.sh $PANEL follow' or 'boot-checksum' and correct /data/wallview/cstfw-current; rc 3: nothing written, '$HERE/panel-cstfw.sh $PANEL recover $VENDOR --erase-and-program', then write 0x99630e41 to /data/wallview/cstfw-current" >&2
		exit "$rc"
	fi
	$SSH "$PANEL" "echo $target > /data/wallview/cstfw-current"
	echo "$(date -u +%FT%TZ) $name $target rc 0" >> "$OUT/flashes.txt"
fi
"$HERE/panel-cstfw.sh" "$PANEL" info > "$OUT/$name-info.txt" 2>&1 || { echo "info failed, see $OUT/$name-info.txt" >&2; exit 5; }
grep -q "d20c" "$OUT/$name-info.txt" && grep "d20c" "$OUT/$name-info.txt"

idle=$($SSH "$PANEL" 'n() { grep "Hynitron Touch Int" /proc/interrupts | awk "{ s = 0; for (i = 2; i <= 5; i++) s += \$i; print s }"; }; a=$(n); sleep '"${IDLE_SECONDS:-10}"'; b=$(n); [ -n "$a" ] && [ -n "$b" ] && echo $((b - a)) || echo none')
[ "$idle" != none ] || { echo "touch interrupt line not found in /proc/interrupts" >&2; exit 4; }
echo "idle interrupts in ${IDLE_SECONDS:-10} s: $idle"
[ "$idle" -le 2 ] || { echo "reports without a finger: stop, go back to the vendor image" >&2; exit 4; }

capture=sweep-$name-$(date +%H%M%S)
"$REPO/tools/perf/panel-touchprobe.sh" "$PANEL" "$SECONDS_RUN" "$capture" counter200 > "$OUT/$capture.summary" 2>&1 || true
if [ -n "${MODE:-}" ]; then
	printf '{"name": "%s", "label": "%s", "mode": "%s", "seconds": %d}\n' "$name" "${LABEL:-$name}" "$MODE" "${FINGER_SECONDS:-90}" > "$OUT/next.json"
else
	printf '{"name": "%s", "label": "%s"}\n' "$name" "${LABEL:-$name}" > "$OUT/next.json"
fi
python3 "$HERE/sweep-summary.py" "$REPO/local/touchprobe/$capture.txt" "$name" | tee -a "$OUT/results.txt"
