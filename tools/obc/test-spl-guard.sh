#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
patches=$repo/bootloader/u-boot/patches
cc=${CC:-cc}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

for p in "$patches"/0003-*.patch "$patches"/0004-*.patch "$patches"/0007-*.patch; do
	(cd "$tmp" && git apply --include='board/itead/nspanel_pro_86/boot_guard.*' "$p")
done

src=$tmp/board/itead/nspanel_pro_86
cat >"$tmp/test.c" <<'EOF'
#include <stdio.h>
#include "boot_guard.h"

static int failures;
static int checks;

static void check_decide(unsigned int os_reg7, unsigned int marker, int ok,
			 enum wv_action action, enum wv_reason reason)
{
	enum wv_reason got_reason;
	enum wv_action got = wv_guard_decide(os_reg7, marker, ok, &got_reason);

	checks++;
	if (got != action || got_reason != reason) {
		failures++;
		printf("FAIL decide os_reg7=%08x marker=%08x ok=%d: action %d reason %d, want %d %d\n",
		       os_reg7, marker, ok, got, got_reason, action, reason);
	}
}

static void check_value(const char *what, unsigned int in, unsigned int got,
			unsigned int want)
{
	checks++;
	if (got != want) {
		failures++;
		printf("FAIL %s(%08x) = %08x, want %08x\n", what, in, got, want);
	}
}

int main(void)
{
	static const unsigned int noise[] = {
		0x00000000, 0x00000004, 0xffffffff, 0x12345604, 0x57565300,
		0x56565404, 0x57565504, 0x57564704, 0x57564703,
		0x54565704, 0xc0030000, 0x90005b65,
	};
	static const unsigned int markers[] = {
		0x00000000, 0xffffffff, 0x4c495253, 0x59525456, 0x54524c49,
		0x57545259, 0x00000001,
	};
	unsigned int n, i, j;

	check_value("TRIL", 0, WV_MARKER_TRIAL, 'T' | 'R' << 8 | 'I' << 16 | (unsigned int)'L' << 24);
	check_value("WTRY", 0, WV_MARKER_TRY, 'W' | 'T' << 8 | 'R' << 16 | (unsigned int)'Y' << 24);
	check_value("WVT", 0, WV_OS_REG7_TRIES, (unsigned int)'W' << 24 | 'V' << 16 | 'T' << 8);
	check_value("WVG", 0, WV_OS_REG7_GUARD, (unsigned int)'W' << 24 | 'V' << 16 | 'G' << 8);

	for (n = 0; n <= 0xff; n++) {
		unsigned int reg = WV_OS_REG7_TRIES | n;
		int guard = n > 3;

		check_value("wv_tries", reg, wv_tries(reg), n);
		check_value("wv_tpl_wdt_before_dram", reg, wv_tpl_wdt_before_dram(reg), !guard);
		check_value("wv_tries_next", reg, wv_tries_next(reg),
			    WV_OS_REG7_TRIES | (n < 0xff ? n + 1 : 0xff));
		check_decide(reg, 0, 1, guard ? WV_GUARD : WV_CONTINUE,
			     guard ? WV_REASON_TRIES : WV_REASON_NONE);
		check_decide(reg, 0, 0, guard ? WV_GUARD : WV_CONTINUE,
			     guard ? WV_REASON_TRIES : WV_REASON_NONE);
		check_decide(reg, WV_MARKER_TRIAL, 1, guard ? WV_GUARD : WV_MARK_TRY,
			     guard ? WV_REASON_TRIES : WV_REASON_NONE);
		check_decide(reg, WV_MARKER_TRY, 1, WV_GUARD,
			     guard ? WV_REASON_TRIES : WV_REASON_MARKER);
		check_decide(reg, WV_MARKER_TRIAL, 0, guard ? WV_GUARD : WV_CONTINUE,
			     guard ? WV_REASON_TRIES : WV_REASON_NONE);
		check_decide(reg, WV_MARKER_TRY, 0, guard ? WV_GUARD : WV_CONTINUE,
			     guard ? WV_REASON_TRIES : WV_REASON_NONE);
		for (j = 0; j < sizeof(markers) / sizeof(markers[0]); j++)
			check_decide(reg, markers[j], 1, guard ? WV_GUARD : WV_CONTINUE,
				     guard ? WV_REASON_TRIES : WV_REASON_NONE);
	}

	for (i = 0; i < sizeof(noise) / sizeof(noise[0]); i++) {
		check_value("wv_tries", noise[i], wv_tries(noise[i]), 0);
		check_value("wv_tpl_wdt_before_dram", noise[i], wv_tpl_wdt_before_dram(noise[i]), 1);
		check_value("wv_tries_next", noise[i], wv_tries_next(noise[i]),
			    WV_OS_REG7_TRIES | 1);
		check_decide(noise[i], 0, 1, WV_CONTINUE, WV_REASON_NONE);
		check_decide(noise[i], 0, 0, WV_CONTINUE, WV_REASON_NONE);
		check_decide(noise[i], WV_MARKER_TRIAL, 1, WV_MARK_TRY, WV_REASON_NONE);
		check_decide(noise[i], WV_MARKER_TRY, 1, WV_GUARD, WV_REASON_MARKER);
		check_decide(noise[i], WV_MARKER_TRIAL, 0, WV_CONTINUE, WV_REASON_NONE);
		check_decide(noise[i], WV_MARKER_TRY, 0, WV_CONTINUE, WV_REASON_NONE);
		for (j = 0; j < sizeof(markers) / sizeof(markers[0]); j++)
			check_decide(noise[i], markers[j], 1, WV_CONTINUE, WV_REASON_NONE);
	}

	check_value("wv_marker_is_set TRIL", WV_MARKER_TRIAL, wv_marker_is_set(WV_MARKER_TRIAL, 1), 1);
	check_value("wv_marker_is_set WTRY", WV_MARKER_TRY, wv_marker_is_set(WV_MARKER_TRY, 1), 1);
	check_value("wv_marker_is_set TRIL unread", WV_MARKER_TRIAL, wv_marker_is_set(WV_MARKER_TRIAL, 0), 0);
	check_value("wv_marker_is_set WTRY unread", WV_MARKER_TRY, wv_marker_is_set(WV_MARKER_TRY, 0), 0);
	for (j = 0; j < sizeof(markers) / sizeof(markers[0]); j++)
		check_value("wv_marker_is_set", markers[j], wv_marker_is_set(markers[j], 1), 0);

	check_value("wv_guard_os_reg7", WV_REASON_TRIES, wv_guard_os_reg7(WV_REASON_TRIES), 0x57564701);
	check_value("wv_guard_os_reg7", WV_REASON_MARKER, wv_guard_os_reg7(WV_REASON_MARKER), 0x57564702);
	check_value("wv_guard_os_reg7", WV_REASON_LOAD, wv_guard_os_reg7(WV_REASON_LOAD), 0x57564703);
	check_value("wv_tries after guard", 0x57564701, wv_tries(wv_guard_os_reg7(WV_REASON_TRIES)), 0);

	printf("%d checks, %d failures\n", checks, failures);

	return failures != 0;
}
EOF

"$cc" -std=c99 -Wall -Wextra -Werror -I"$src" -o "$tmp/test" "$tmp/test.c" "$src/boot_guard.c"
"$tmp/test"
