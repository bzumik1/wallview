#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
name=0014-board-itead-nspanel-pro-86-boot-key-download-gesture.patch
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bootloader/u-boot" "$tmp/tools/obc"
cp -R "$repo/bootloader/u-boot/patches" "$tmp/bootloader/u-boot/"
cp "$repo/tools/obc/test-boot-key.sh" "$tmp/tools/obc/"
original=$repo/bootloader/u-boot/patches/$name
mutated=$tmp/bootloader/u-boot/patches/$name

mutant() {
	sed "$2" "$original" >"$mutated"
	if cmp -s "$original" "$mutated"; then
		echo "FAIL $1: the mutation changes nothing"
		exit 1
	fi
	if sh "$tmp/tools/obc/test-boot-key.sh" >"$tmp/log" 2>&1; then
		echo "FAIL $1: the test passes"
		exit 1
	fi
	if ! grep -q '^[0-9]* of [0-9]* checks passed$' "$tmp/log"; then
		echo "FAIL $1: the test did not run"
		cat "$tmp/log"
		exit 1
	fi
	echo "caught $1: $(tail -1 "$tmp/log")"
}

mutant "no start check" 's/^+	if (!wv_key_start_ok(.*/+	if (0)/'
mutant "short hold" 's/WV_KEY_HOLD_MS		1000/WV_KEY_HOLD_MS		50/'
mutant "short last release" 's/WV_KEY_REST_MS		1000/WV_KEY_REST_MS		50/'
mutant "no early exit" 's/if (trace->step == 0)/if (trace->step == 9)/'
mutant "longer window" 's/WV_KEY_WINDOW_MS	8000/WV_KEY_WINDOW_MS	20000/'
mutant "a level need not be unbroken" 's/^+			matching = false;$/+			;/'
mutant "channel 1" 's/WV_KEY_CHANNEL		2/WV_KEY_CHANNEL		1/'
mutant "inverted key" 's/raw <= WV_KEY_DOWN_MAX/raw >= WV_KEY_UP_MIN/'
mutant "short debounce" 's/WV_KEY_DEBOUNCE_MS	50/WV_KEY_DEBOUNCE_MS	40/'
mutant "long debounce" 's/WV_KEY_DEBOUNCE_MS	50/WV_KEY_DEBOUNCE_MS	60/'
mutant "hold 10 ms shorter" 's/WV_KEY_HOLD_MS		1000/WV_KEY_HOLD_MS		990/'
mutant "last release 10 ms shorter" 's/WV_KEY_REST_MS		1000/WV_KEY_REST_MS		990/'
mutant "start time not limited" 's/min(start_ms, 0xffffUL)/start_ms/'
mutant "third press allowed" 's/if (released && level == WV_KEY_DOWN)/if (released \&\& level == WV_KEY_FAULT)/'
mutant "release settled after 10 ms" 's/^+			   now - since >= WV_KEY_DEBOUNCE_MS) {/+			   now - since >= 10) {/'
mutant "release settled from the start" 's/^+	bool released = false;/+	bool released = true;/'
mutant "time taken before the read" 's/^+		unsigned long now;/+		unsigned long now = get_timer(0);/;s/^+		now = get_timer(0);/+		;/'
mutant "temperature reset start reads the key" 's/WV_GLB_RST_ST_MASK	0x3fu/WV_GLB_RST_ST_MASK	0x2fu/'
mutant "no start time before the read" 's/wv_key_report(WV_KEY_STARTED, start_ms/wv_key_report(WV_KEY_STARTED, 0/'
mutant "no started word" 's/^+	wv_key_report(WV_KEY_STARTED.*/+	;/'
