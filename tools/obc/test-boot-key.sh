#!/bin/sh
set -eu

usage() {
	echo "usage: $0 [UBOOT_TREE]" >&2
	exit 2
}

[ $# -le 1 ] || usage
tree=${1:-}
if [ -n "$tree" ] && [ ! -f "$tree/arch/arm/mach-rockchip/boot_mode.c" ]; then
	echo "no arch/arm/mach-rockchip/boot_mode.c in $tree" >&2
	exit 2
fi

repo=$(cd "$(dirname "$0")/../.." && pwd)
patches=$repo/bootloader/u-boot/patches
cc=${CC:-cc}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

for p in "$patches"/0003-*.patch "$patches"/0013-*.patch "$patches"/0014-*.patch; do
	[ -e "$p" ] || continue
	(cd "$tmp" && git apply --include='board/itead/nspanel_pro_86/boot_regs.h' \
		--include='board/itead/nspanel_pro_86/boot_key.*' "$p")
done

inc=$tmp/include
mkdir -p "$inc/asm/arch-rockchip" "$inc/linux" "$inc/dm"
cat >"$inc/asm/io.h" <<'EOF'
#ifndef FAKE_ASM_IO_H
#define FAKE_ASM_IO_H

unsigned int fake_readl(unsigned long addr);
void fake_writel(unsigned int value, unsigned long addr);

#define readl(addr) fake_readl((unsigned long)(addr))
#define writel(value, addr) fake_writel((value), (unsigned long)(addr))

#endif
EOF
cat >"$inc/adc.h" <<'EOF'
#ifndef FAKE_ADC_H
#define FAKE_ADC_H

int adc_channel_single_shot(const char *name, int channel, unsigned int *data);

#endif
EOF
cat >"$inc/linux/delay.h" <<'EOF'
#ifndef FAKE_DELAY_H
#define FAKE_DELAY_H

void mdelay(unsigned long ms);

#endif
EOF
cat >"$inc/linux/kernel.h" <<'EOF'
#ifndef FAKE_KERNEL_H
#define FAKE_KERNEL_H

#include <stdbool.h>

#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define min(a, b) ((a) < (b) ? (a) : (b))

#endif
EOF
cat >"$inc/time.h" <<'EOF'
#ifndef FAKE_TIME_H
#define FAKE_TIME_H

unsigned long get_timer(unsigned long base);

#endif
EOF

cat >"$tmp/sim.h" <<'EOF'
#ifndef SIM_H
#define SIM_H

#define SIM_UNTOUCHED 0xcafef00du
#define SIM_FIRST_MS 1234

struct sim_segment {
	unsigned long until_ms;
	unsigned int raw;
	int ret;
};

extern unsigned int sim_os_reg0, sim_os_reg7, sim_os_reg8, sim_os_reg9, sim_rst_st, sim_status_at_read;
extern unsigned int sim_trace_at_first_read;
extern unsigned long sim_first_ms, sim_probe_ms;
extern unsigned long sim_ms, sim_cost_ms, sim_samples, sim_stray, sim_resets;
extern const char *sim_bad_name;
extern int sim_bad_channel;

void sim_reset(unsigned int rst_st, unsigned int os_reg7, const struct sim_segment *seg);

#endif
EOF

cat >"$tmp/sim.c" <<'EOF'
#include <string.h>
#include "sim.h"

#define OS_REG0 0xff010200UL
#define OS_REG7 0xff01021cUL
#define OS_REG8 0xff010220UL
#define OS_REG9 0xff010224UL
#define RST_ST 0xff2b00b4UL

unsigned int sim_os_reg0, sim_os_reg7, sim_os_reg8, sim_os_reg9, sim_rst_st, sim_status_at_read;
unsigned int sim_trace_at_first_read;
unsigned long sim_first_ms = SIM_FIRST_MS, sim_probe_ms;
unsigned long sim_ms, sim_cost_ms, sim_samples, sim_stray, sim_resets;
const char *sim_bad_name;
int sim_bad_channel;
static const struct sim_segment *segments;

void sim_reset(unsigned int rst_st, unsigned int os_reg7, const struct sim_segment *seg)
{
	sim_rst_st = rst_st;
	sim_os_reg7 = os_reg7;
	sim_os_reg0 = 0;
	sim_os_reg8 = SIM_UNTOUCHED;
	sim_os_reg9 = SIM_UNTOUCHED;
	sim_status_at_read = 0;
	sim_trace_at_first_read = SIM_UNTOUCHED;
	sim_ms = 0;
	sim_samples = 0;
	sim_stray = 0;
	sim_resets = 0;
	sim_bad_name = 0;
	sim_bad_channel = 0;
	segments = seg;
}

unsigned int fake_readl(unsigned long addr)
{
	if (addr == OS_REG7)
		return sim_os_reg7;
	if (addr == RST_ST)
		return sim_rst_st;
	if (addr == OS_REG0)
		return sim_os_reg0;
	sim_stray++;
	return 0;
}

void fake_writel(unsigned int value, unsigned long addr)
{
	if (addr == OS_REG0)
		sim_os_reg0 = value;
	else if (addr == OS_REG8)
		sim_os_reg8 = value;
	else if (addr == OS_REG9)
		sim_os_reg9 = value;
	else
		sim_stray++;
}

void mdelay(unsigned long ms)
{
	sim_ms += ms;
}

unsigned long get_timer(unsigned long base)
{
	return sim_first_ms + sim_ms - base;
}

int adc_channel_single_shot(const char *name, int channel, unsigned int *data)
{
	const struct sim_segment *s = segments;

	if (sim_samples++ == 0) {
		sim_trace_at_first_read = sim_os_reg9;
		sim_ms += sim_probe_ms;
	}
	sim_status_at_read = sim_os_reg8;
	if (strcmp(name, "saradc@ff288000"))
		sim_bad_name = name;
	if (channel != 2)
		sim_bad_channel = channel;
	sim_ms += sim_cost_ms;
	while (s && s->until_ms && sim_ms >= s->until_ms)
		s++;
	if (!s) {
		*data = 1021;
		return 0;
	}
	if (s->ret)
		return s->ret;
	*data = s->raw;
	return 0;
}
EOF

cat >"$tmp/test.c" <<'EOF'
#include <stdio.h>
#include <stdlib.h>
#include "sim.h"
#include "boot_key.h"

int rockchip_dnl_key_pressed(void);

static int failures;
static int checks;

#define FIRST 0x57565401u
#define UP 1021
#define DOWN 2
#define END 0

#define STARTED 0x574b0000u
#define NOT_HELD(raw) (0x574b1000u | (raw))
#define ADC_ERROR(raw) (0x574b2000u | (raw))
#define WINDOW_OVER(raw) (0x574b3000u | (raw))
#define DOWNLOAD(raw) (0x574b4000u | (raw))
#define PRESSED_AGAIN(raw) (0x574b5000u | (raw))
#define SKIPPED SIM_UNTOUCHED

static void check(int ok, const char *name)
{
	checks++;
	if (!ok) {
		failures++;
		printf("FAIL %s\n", name);
	}
}

static void expect(const char *name, unsigned int rst_st, unsigned int os_reg7,
		   const struct sim_segment *seg, int pressed, unsigned int status,
		   unsigned long max_samples, unsigned long max_ms)
{
	unsigned int first_ms = sim_first_ms > 0xffff ? 0xffff : sim_first_ms;
	int got;

	sim_reset(rst_st, os_reg7, seg);
	got = rockchip_dnl_key_pressed();
	check(got == pressed, name);
	check(sim_samples <= max_samples, name);
	check(sim_ms <= max_ms, name);
	check(sim_stray == 0, name);
	check(sim_os_reg0 == 0, name);
	check(sim_bad_name == 0 && sim_bad_channel == 0, name);
	check(sim_os_reg8 == status, name);
	check(sim_samples == 0 || sim_status_at_read == STARTED, name);
	check(sim_trace_at_first_read == (sim_samples ? first_ms : SIM_UNTOUCHED), name);
	check(sim_samples ? (sim_os_reg9 & 0xffff) == first_ms : sim_os_reg9 == SIM_UNTOUCHED, name);
	if (got != pressed || sim_samples > max_samples || sim_ms > max_ms || sim_os_reg8 != status)
		printf("  %s: pressed %d, %lu samples, %lu ms, status 0x%08x\n",
		       name, got, sim_samples, sim_ms, sim_os_reg8);
}

static void steps(const char *name, unsigned long hold, unsigned long up, unsigned long down,
		  unsigned long rest, int pressed, unsigned int status)
{
	const struct sim_segment seg[] = {
		{ hold + 10, DOWN, 0 },
		{ hold + up + 20, UP, 0 },
		{ hold + up + down + 30, DOWN, 0 },
		{ hold + up + down + rest + 40, UP, 0 },
		{ hold + up + down + rest + 60, DOWN, 0 },
		{ END, UP, 0 },
	};

	expect(name, 0, FIRST, seg, pressed, status, 800, 8000);
}

static void chatter(struct sim_segment *seg, unsigned long half_ms, unsigned long hold_ms)
{
	unsigned long at = hold_ms ? hold_ms : half_ms;
	int i;

	for (i = 0; at < 9000; i++) {
		seg[i].until_ms = at;
		seg[i].raw = i % 2 ? UP : DOWN;
		seg[i].ret = 0;
		at += half_ms;
	}
	seg[i].until_ms = END;
	seg[i].raw = DOWN;
	seg[i].ret = 0;
}

int main(void)
{
	static struct sim_segment contact[1000];
	const unsigned long half_ms[] = { 10, 20, 50, 60, 100, 250, 500, 900, 990 };
	unsigned int i;
	const struct sim_segment released[] = { { END, UP, 0 } };
	const struct sim_segment stuck[] = { { END, DOWN, 0 } };
	const struct sim_segment zero[] = { { END, 0, 0 } };
	const struct sim_segment fault[] = { { END, 0, -110 } };
	const struct sim_segment middle[] = { { END, 570, 0 } };
	const struct sim_segment gesture[] = {
		{ 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment hold_release[] = {
		{ 3000, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment late_click[] = {
		{ 2000, DOWN, 0 }, { 6900, UP, 0 }, { 7200, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment last_click[] = {
		{ 5000, DOWN, 0 }, { 6500, UP, 0 }, { 6900, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment bounce[] = {
		{ 2000, DOWN, 0 }, { 2020, UP, 0 }, { 2030, DOWN, 0 }, { 3000, UP, 0 },
		{ 3020, DOWN, 0 }, { 3300, UP, 0 }, { 3600, DOWN, 0 }, { 3620, UP, 0 },
		{ 3630, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment short_first[] = {
		{ 900, DOWN, 0 }, { 1000, UP, 0 }, { 1300, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment fault_late[] = {
		{ 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { END, 0, -110 },
	};
	const struct sim_segment ramp[] = {
		{ 1500, 0, 0 }, { 2000, 100, 0 }, { 3000, 300, 0 }, { 4000, 600, 0 },
		{ 5000, 800, 0 }, { END, 1000, 0 },
	};
	const struct sim_segment between[] = {
		{ 2000, DOWN, 0 }, { 3000, 600, 0 }, { 3300, DOWN, 0 }, { END, 700, 0 },
	};
	const struct sim_segment third_press[] = {
		{ 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { 4000, UP, 0 },
		{ END, DOWN, 0 },
	};
	const struct sim_segment brief_third_press[] = {
		{ 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { 4000, UP, 0 },
		{ 4060, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment third_press_through_middle[] = {
		{ 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { 4000, UP, 0 },
		{ 4010, 400, 0 }, { 4060, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment middle_in_rest[] = {
		{ 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { 4000, UP, 0 },
		{ 4010, 400, 0 }, { END, UP, 0 },
	};
	const struct sim_segment dying_chatter[] = {
		{ 1500, DOWN, 0 }, { 1520, UP, 0 }, { 1540, DOWN, 0 }, { 1600, UP, 0 },
		{ 1660, DOWN, 0 }, { 1680, UP, 0 }, { 1700, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment dying_chatter_again[] = {
		{ 1500, DOWN, 0 }, { 1600, UP, 0 }, { 1700, DOWN, 0 }, { 1800, UP, 0 },
		{ 1900, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment short_after_probe[] = {
		{ 1500, DOWN, 0 }, { 2000, UP, 0 }, { 2300, DOWN, 0 }, { END, UP, 0 },
	};
	const struct sim_segment long_after_probe[] = {
		{ 2100, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { END, UP, 0 },
	};
	const unsigned long first_ms[] = { 0, 0xffff, 0x10000, 0x12345, ~0UL - 500, ~0UL - 3000 };
	const struct sim_segment first_up[] = {
		{ 10, UP, 0 }, { 2000, DOWN, 0 }, { 3000, UP, 0 }, { 3300, DOWN, 0 }, { END, UP, 0 },
	};

	expect("released key: one sample, no delay", 0, FIRST, released, 0, NOT_HELD(UP), 1, 0);
	expect("stuck key: normal boot after the window", 0, FIRST, stuck, 0, WINDOW_OVER(DOWN), 800, 8000);
	expect("ADC reads 0: normal boot after the window", 0, FIRST, zero, 0, WINDOW_OVER(0), 800, 8000);
	expect("ADC error: normal boot at once", 0, FIRST, fault, 0, ADC_ERROR(0), 1, 0);
	expect("ADC mid-scale (floating): normal boot at once", 0, FIRST, middle, 0, NOT_HELD(570), 1, 0);
	expect("gesture: download", 0, FIRST, gesture, 1, DOWNLOAD(DOWN), 450, 4400);
	expect("gesture with bounces: download", 0, FIRST, bounce, 1, DOWNLOAD(DOWN), 480, 4700);
	expect("gesture completed at the end of the window: download", 0, FIRST, last_click, 1, DOWNLOAD(DOWN), 800, 8000);
	expect("gesture completed after the window: normal boot", 0, FIRST, late_click, 0, WINDOW_OVER(DOWN), 800, 8000);
	expect("hold then release only: normal boot", 0, FIRST, hold_release, 0, WINDOW_OVER(DOWN), 800, 8000);
	expect("first press shorter than the hold: normal boot", 0, FIRST, short_first, 0, NOT_HELD(DOWN), 91, 900);
	expect("ADC error during the gesture: normal boot", 0, FIRST, fault_late, 0, ADC_ERROR(DOWN), 400, 4000);
	expect("slow drift 0 to 1000: normal boot", 0, FIRST, ramp, 0, WINDOW_OVER(0), 800, 8000);
	expect("release only to mid-scale: normal boot", 0, FIRST, between, 0, WINDOW_OVER(DOWN), 800, 8000);
	expect("key released at the first sample: normal boot", 0, FIRST, first_up, 0, NOT_HELD(UP), 1, 0);

	steps("every step at its limit: download", 1000, 50, 50, 1000, 1, DOWNLOAD(DOWN));
	steps("hold 10 ms too short: normal boot", 990, 50, 50, 1000, 0, NOT_HELD(DOWN));
	steps("release 10 ms too short: normal boot", 1000, 40, 50, 1000, 0, WINDOW_OVER(DOWN));
	steps("second press 10 ms too short: normal boot", 1000, 50, 40, 1000, 0, WINDOW_OVER(DOWN));
	steps("last release 10 ms too short: normal boot", 1000, 50, 50, 990, 0, PRESSED_AGAIN(DOWN));
	steps("third press after 50 ms of release: normal boot", 1000, 50, 50, 50, 0, PRESSED_AGAIN(DOWN));
	steps("bounce after 40 ms of release: download", 1000, 50, 50, 40, 1, DOWNLOAD(DOWN));

	for (i = 0; i < 6; i++)
		expect("any reset status bit: key not read", 1u << i, FIRST, gesture, 0, SKIPPED, 0, 0);
	expect("reset status upper bits ignored", 0x00ff0000, FIRST, gesture, 1, DOWNLOAD(DOWN), 450, 4400);
	expect("second start: key not read", 0, 0x57565402, gesture, 0, SKIPPED, 0, 0);
	expect("start after the guard: key not read", 0, 0x57564702, gesture, 0, SKIPPED, 0, 0);
	expect("OS_REG7 zero: key not read", 0, 0, gesture, 0, SKIPPED, 0, 0);

	expect("third press, held: normal boot", 0, FIRST, third_press, 0,
	       PRESSED_AGAIN(DOWN), 401, 4000);
	expect("third press, brief: normal boot", 0, FIRST, brief_third_press, 0,
	       PRESSED_AGAIN(DOWN), 401, 4000);
	expect("third press through mid-scale: normal boot", 0, FIRST, third_press_through_middle, 0,
	       PRESSED_AGAIN(DOWN), 402, 4010);
	expect("mid-scale sample in the last release: download", 0, FIRST, middle_in_rest, 1,
	       DOWNLOAD(DOWN), 550, 5100);
	expect("dying chatter with two long presses: normal boot", 0, FIRST, dying_chatter_again, 0,
	       PRESSED_AGAIN(DOWN), 200, 1800);
	expect("residual fault, dying chatter with one long press: download", 0, FIRST, dying_chatter, 1,
	       DOWNLOAD(DOWN), 300, 2800);
	for (i = 0; i < sizeof(half_ms) / sizeof(half_ms[0]); i++) {
		chatter(contact, half_ms[i], 0);
		expect("chattering contact, low first: normal boot", 0, FIRST, contact, 0,
		       NOT_HELD(DOWN), 100, 1000);
		chatter(contact, half_ms[i], 3000);
		if (half_ms[i] <= WV_KEY_DEBOUNCE_MS)
			expect("held, then chattering fast: normal boot", 0, FIRST, contact, 0,
			       WINDOW_OVER(DOWN), 800, 8000);
		else
			expect("held, then chattering slowly: normal boot", 0, FIRST, contact, 0,
			       PRESSED_AGAIN(DOWN), 800, 3000 + 3 * half_ms[i]);
	}

	sim_cost_ms = 7;
	expect("stuck key, slow samples: same window", 0, FIRST, stuck, 0, WINDOW_OVER(DOWN), 480, 8020);
	expect("released key, slow sample: one sample", 0, FIRST, released, 0, NOT_HELD(UP), 1, 7);
	expect("gesture, slow samples: download", 0, FIRST, gesture, 1, DOWNLOAD(DOWN), 300, 4500);
	sim_cost_ms = 0;

	sim_probe_ms = 1000;
	expect("slow first read does not count as hold time: normal boot", 0, FIRST, short_after_probe, 0,
	       NOT_HELD(DOWN), 60, 1500);
	expect("slow first read, then the whole gesture: download", 0, FIRST, long_after_probe, 1,
	       DOWNLOAD(DOWN), 400, 4400);
	expect("slow first read, stuck key: same window", 0, FIRST, stuck, 0, WINDOW_OVER(DOWN), 700, 8000);
	sim_probe_ms = 0;

	for (i = 0; i < sizeof(first_ms) / sizeof(first_ms[0]); i++) {
		sim_first_ms = first_ms[i];
		expect("first timer value, gesture: download", 0, FIRST, gesture, 1, DOWNLOAD(DOWN), 450, 4400);
		check(sim_os_reg9 >> 16 == 4, "OS_REG9 step 4 and no error for any first timer value");
		expect("first timer value, stuck key: same window", 0, FIRST, stuck, 0, WINDOW_OVER(DOWN), 800, 8000);
		check(sim_os_reg9 >> 16 == 1, "OS_REG9 step 1 and no error for any first timer value");
	}
	sim_first_ms = SIM_FIRST_MS;

	expect("trace of an error in the last step", 0, FIRST, fault_late, 0, ADC_ERROR(DOWN), 400, 4000);
	check(sim_os_reg9 == (110u << 24 | 3u << 16 | SIM_FIRST_MS), "OS_REG9 error, step and time");
	expect("trace of a stuck key", 0, FIRST, stuck, 0, WINDOW_OVER(DOWN), 800, 8000);
	check(sim_os_reg9 == (1u << 16 | SIM_FIRST_MS), "OS_REG9 step 1 for a stuck key");

	check(wv_key_level(0, 30) == WV_KEY_DOWN, "level 30 is down");
	check(wv_key_level(0, 31) == WV_KEY_BETWEEN, "level 31 is between");
	check(wv_key_level(0, 767) == WV_KEY_BETWEEN, "level 767 is between");
	check(wv_key_level(0, 768) == WV_KEY_UP, "level 768 is up");
	check(wv_key_level(-5, 1021) == WV_KEY_FAULT, "an error is a fault");

	printf("%d of %d checks passed\n", checks - failures, checks);
	return failures ? 1 : 0;
}
EOF

src=$tmp/board/itead/nspanel_pro_86
"$cc" -std=gnu11 -Wall -Wextra -Werror -I"$inc" -I"$src" -I"$tmp" \
	-o "$tmp/test" "$tmp/test.c" "$tmp/sim.c" "$src/boot_key.c"
"$tmp/test"

[ -n "$tree" ] || exit 0

dtb=$tree/u-boot.dtb
value() {
	sed -n "s/^#define $1[[:space:]]*//p" "$src/boot_key.h" | tr -d '"'
}
adc=/$(value WV_KEY_ADC)
full_uv=$(fdtget "$dtb" /adc-keys keyup-threshold-microvolt)
down_uv=$(($(value WV_KEY_DOWN_MAX) * full_uv / 1024))
up_uv=$(($(value WV_KEY_UP_MIN) * full_uv / 1024))
[ "$(fdtget "$dtb" "$adc" status)" = okay ]
[ -n "$(fdtget "$dtb" "$adc" vref-supply)" ]
[ "$(fdtget "$dtb" /adc-keys io-channels)" = "$(fdtget "$dtb" "$adc" phandle) $(value WV_KEY_CHANNEL)" ]
[ "$(fdtget "$dtb" /adc-keys/vol-up-key press-threshold-microvolt)" -lt "$down_uv" ]
for key in vol-down-key home-key menu-key esc-key; do
	uv=$(fdtget "$dtb" "/adc-keys/$key" press-threshold-microvolt)
	[ "$uv" -gt "$down_uv" ]
	[ "$uv" -lt "$up_uv" ]
done
echo "device tree checks passed"

cp "$tree/arch/arm/include/asm/arch-rockchip/boot_mode.h" "$inc/asm/arch-rockchip/"
for h in command.h env.h log.h linux/printk.h dm/device.h dm/uclass.h; do
	: >"$inc/$h"
done
cat >"$inc/log.h" <<'EOF'
#ifndef FAKE_LOG_H
#define FAKE_LOG_H

#include <stdbool.h>
#include <stdio.h>

#define __weak __attribute__((weak))
#define CONFIG_IS_ENABLED(x) 0
#define debug(...) do { } while (0)

struct cmd_tbl;
int do_reset(struct cmd_tbl *cmdtp, int flag, int argc, char *const argv[]);
int env_set(const char *name, const char *value);

#endif
EOF

cat >"$tmp/flow.c" <<'EOF'
#include <setjmp.h>
#include <stdio.h>
#include <asm/arch-rockchip/boot_mode.h>
#include "sim.h"

int setup_boot_mode(void);

static jmp_buf reset_jmp;
static int failures;
static int checks;
static int env_sets;

#define FIRST 0x57565401u

int do_reset(struct cmd_tbl *cmdtp, int flag, int argc, char *const argv[])
{
	(void)cmdtp;
	(void)flag;
	(void)argc;
	(void)argv;
	sim_resets++;
	longjmp(reset_jmp, 1);
}

int env_set(const char *name, const char *value)
{
	(void)name;
	(void)value;
	env_sets++;
	return 0;
}

static void check(int ok, const char *name)
{
	checks++;
	if (!ok) {
		failures++;
		printf("FAIL %s (OS_REG0 0x%08x, resets %lu, %lu samples, %lu ms)\n",
		       name, sim_os_reg0, sim_resets, sim_samples, sim_ms);
	}
}

static int boot(unsigned int os_reg0, unsigned int rst_st, const struct sim_segment *seg)
{
	sim_reset(rst_st, FIRST, seg);
	sim_os_reg0 = os_reg0;
	env_sets = 0;
	if (setjmp(reset_jmp))
		return 0;
	setup_boot_mode();
	return 1;
}

int main(void)
{
	const struct sim_segment released[] = { { 0, 1021, 0 } };
	const struct sim_segment stuck[] = { { 0, 2, 0 } };
	const struct sim_segment fault[] = { { 0, 0, -110 } };
	const unsigned int stale[] = { BOOT_BROM_DOWNLOAD, BOOT_FASTBOOT, BOOT_UMS, 0xffffffff };
	unsigned int i;
	const struct sim_segment gesture[] = {
		{ 2000, 2, 0 }, { 3000, 1021, 0 }, { 3300, 2, 0 }, { 0, 1021, 0 },
	};
	int on;

	on = boot(0, 0, released);
	check(on && sim_resets == 0 && sim_os_reg0 == BOOT_NORMAL && env_sets == 0,
	      "released key: boots on, OS_REG0 normal");

	on = boot(0, 0, stuck);
	check(on && sim_resets == 0 && sim_os_reg0 == BOOT_NORMAL && env_sets == 0,
	      "stuck key: boots on after the window, OS_REG0 normal");

	on = boot(0, 0x08, stuck);
	check(on && sim_resets == 0 && sim_samples == 0 && sim_os_reg0 == BOOT_NORMAL,
	      "stuck key on a watchdog reset start: boots on, key not read");

	on = boot(0, 0, gesture);
	check(!on && sim_resets == 1 && sim_os_reg0 == BOOT_BROM_DOWNLOAD,
	      "gesture: OS_REG0 BootROM download, then reset");

	on = boot(0, 0, fault);
	check(on && sim_resets == 0 && sim_os_reg0 == BOOT_NORMAL && env_sets == 0,
	      "ADC error: boots on, OS_REG0 normal");

	for (i = 0; i < sizeof(stale) / sizeof(stale[0]); i++) {
		on = boot(stale[i], 0, released);
		check(on && sim_resets == 0 && sim_os_reg0 == BOOT_NORMAL,
		      "stale OS_REG0, released key: boots on, OS_REG0 normal");
		on = boot(stale[i], 0, fault);
		check(on && sim_resets == 0 && sim_os_reg0 == BOOT_NORMAL,
		      "stale OS_REG0, ADC error: boots on, OS_REG0 normal");
	}

	check(sim_stray == 0, "no other register touched");

	printf("%d of %d flow checks passed\n", checks - failures, checks);
	return failures ? 1 : 0;
}
EOF

"$cc" -std=gnu11 -Wall -Wextra -Werror -Wno-unused-parameter \
	-DCONFIG_ROCKCHIP_BOOT_MODE_REG=0xff010200 \
	-include "$inc/log.h" -I"$inc" -I"$src" -I"$tmp" \
	-o "$tmp/flow" "$tmp/flow.c" "$tmp/sim.c" "$src/boot_key.c" \
	"$tree/arch/arm/mach-rockchip/boot_mode.c"
"$tmp/flow"
