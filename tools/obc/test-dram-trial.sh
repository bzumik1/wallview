#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
patches=$repo/bootloader/u-boot/patches
cc=${CC:-cc}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

for p in "$patches"/0003-*.patch "$patches"/0004-*.patch "$patches"/0013-*.patch; do
	(cd "$tmp" && git apply --include='board/itead/nspanel_pro_86/boot_guard.*' \
		--include='board/itead/nspanel_pro_86/boot_regs.h' \
		--include='board/itead/nspanel_pro_86/dram_trial.*' "$p")
done
mkdir -p "$tmp/include/asm"
cat >"$tmp/include/asm/io.h" <<'EOF'
#ifndef FAKE_ASM_IO_H
#define FAKE_ASM_IO_H

unsigned int fake_readl(unsigned long addr);
void fake_writel(unsigned int value, unsigned long addr);

#define readl(addr) fake_readl((unsigned long)(addr))
#define writel(value, addr) fake_writel((value), (unsigned long)(addr))

#endif
EOF

src=$tmp/board/itead/nspanel_pro_86
cat >"$tmp/test.c" <<'EOF'
#include <stdio.h>
#include <stdlib.h>
#include "boot_guard.h"
#include "boot_regs.h"
#include "dram_trial.h"
#include "dram_trial.c"

#define PAGES 32
#define DRAM_TOP 0xff000000ul
#define WALKED 30
#define WORDS (WV_DRAM_TEST_SIZE / 4)

static int failures;
static int checks;
static unsigned int r4, r5, r6, r7, rst, r2, r3;
static unsigned int reads, writes, stray, r5_writes, r6_writes;
static unsigned long mem_reads, mem_writes;

static unsigned long page_hi[PAGES];
static unsigned int *page_mem[PAGES];
static int pages;

static unsigned long alias_clear, alias_set;
static unsigned int stuck_mask, stuck_value;
static long stuck_addr;
static long flip_addr;
static unsigned int flip_mask;

static const unsigned int gate_raw[4] = { 0xabcd0033, 0x00000134, 0xffffff35, 0x12345636 };

static int walked(unsigned long addr)
{
	return addr < DRAM_TOP && !(addr & 3) && !(addr & (addr - 1));
}

static int in_window(unsigned long addr)
{
	int w;

	for (w = 0; w < WV_DRAM_TEST_WINDOWS; w++)
		if (addr >= wv_dram_window(w) &&
		    addr < wv_dram_window(w) + WV_DRAM_TEST_SIZE)
			return 1;
	return walked(addr);
}

static unsigned int *cell(unsigned long addr)
{
	unsigned long phys = (addr & ~alias_clear) | alias_set;
	unsigned long hi = phys / WV_DRAM_TEST_SIZE;
	int i;

	for (i = 0; i < pages; i++)
		if (page_hi[i] == hi)
			return &page_mem[i][(phys % WV_DRAM_TEST_SIZE) / 4];
	if (pages == PAGES) {
		printf("FAIL fake dram out of pages\n");
		exit(2);
	}
	page_hi[pages] = hi;
	page_mem[pages] = calloc(WORDS, 4);
	if (!page_mem[pages])
		exit(2);
	return &page_mem[pages++][(phys % WV_DRAM_TEST_SIZE) / 4];
}

static void reset_mem(void)
{
	int i;

	for (i = 0; i < pages; i++)
		free(page_mem[i]);
	pages = 0;
	alias_clear = alias_set = 0;
	stuck_mask = stuck_value = 0;
	stuck_addr = -1;
	flip_addr = -1;
	flip_mask = 0;
	mem_reads = mem_writes = 0;
}

unsigned int fake_readl(unsigned long addr)
{
	unsigned int v;

	if (in_window(addr)) {
		mem_reads++;
		v = *cell(addr);
		if (stuck_mask && (stuck_addr < 0 || (unsigned long)stuck_addr == addr))
			v = (v & ~stuck_mask) | (stuck_value & stuck_mask);
		if (flip_addr >= 0 && (unsigned long)flip_addr == addr) {
			v ^= flip_mask;
			flip_addr = -1;
		}
		return v;
	}
	reads++;
	if (addr == WV_OS_REG4)
		return r4;
	if (addr == WV_OS_REG5)
		return r5;
	if (addr == WV_OS_REG6)
		return r6;
	if (addr == WV_OS_REG7)
		return r7;
	if (addr == WV_CRU_GLB_RST_ST)
		return rst;
	if (addr == WV_OS_REG2)
		return r2;
	if (addr == WV_OS_REG3)
		return r3;
	if (addr >= WV_PHY_GATE && addr <= WV_PHY_GATE + 12 && !(addr & 3))
		return gate_raw[(addr - WV_PHY_GATE) / 4];
	stray++;
	return 0;
}

void fake_writel(unsigned int value, unsigned long addr)
{
	if (in_window(addr)) {
		mem_writes++;
		*cell(addr) = value;
		return;
	}
	writes++;
	if (addr == WV_OS_REG4) {
		r4 = value;
	} else if (addr == WV_OS_REG5) {
		r5 = value;
		r5_writes++;
	} else if (addr == WV_OS_REG6) {
		r6 = value;
		r6_writes++;
	} else {
		stray++;
	}
}

static void check(const char *what, unsigned int a, unsigned int b, unsigned int ctx)
{
	checks++;
	if (a != b) {
		failures++;
		printf("FAIL %s: got 0x%08x want 0x%08x (ctx 0x%08x)\n", what, a, b, ctx);
	}
}

static void reset_sim(unsigned int req, unsigned int os_reg7, unsigned int st)
{
	r4 = req;
	r5 = 0xdeadbeef;
	r6 = 0xcafef00d;
	r7 = os_reg7;
	rst = st;
	r2 = WV_DRAM_OS_REG2;
	r3 = WV_DRAM_OS_REG3;
	reads = writes = stray = r5_writes = r6_writes = 0;
	reset_mem();
}

static const unsigned int requests[] = {
	0, WV_DRAM_REQUEST_666, WV_DRAM_REQUEST_TRAIN, 0x57563637, 0x57563655, 0x36365657,
	0x54363657, 0xffffffff, 0x57565401, 0x1,
};
static const unsigned int resets[] = {
	0, 0x00550000, 0x00330000, 0xffc00000, 0x1, 0x8, 0x20, 0x3f, 0x00ff0001, 0x00550008,
};

static int is_attempt(unsigned int status)
{
	return status == WV_DRAM_ATTEMPT || status == WV_DRAM_ATTEMPT_TRAIN;
}

static unsigned int expect_status(unsigned int req, unsigned int os_reg7, unsigned int st)
{
	if (!req)
		return WV_DRAM_NONE;
	if (req != WV_DRAM_REQUEST_666 && req != WV_DRAM_REQUEST_TRAIN)
		return WV_DRAM_REFUSED_REQUEST;
	if ((os_reg7 & WV_OS_REG7_MAGIC_MASK) != WV_OS_REG7_TRIES || (os_reg7 & 0xff) != 1)
		return WV_DRAM_REFUSED_TRIES;
	if (!(st & 0x8))
		return WV_DRAM_REFUSED_COLD;
	return req == WV_DRAM_REQUEST_TRAIN ? WV_DRAM_ATTEMPT_TRAIN : WV_DRAM_ATTEMPT;
}

static void one_start(unsigned int req, unsigned int os_reg7, unsigned int st)
{
	unsigned int want = expect_status(req, os_reg7, st);
	unsigned int ctx = req ^ os_reg7 ^ st;
	int use;
	int ret;

	check("wv_dram_decide", wv_dram_decide(req, os_reg7, st), want, ctx);

	reset_sim(req, os_reg7, st);
	use = px30_sdram_use_666();
	check("use_666", use, is_attempt(want), ctx);
	check("request consumed", r4, 0, req);
	check("os_reg7 untouched", r7, os_reg7, os_reg7);
	check("os_reg6 untouched before init", r6_writes, 0, ctx);
	check("stray", stray, 0, ctx);
	check("os_reg5", r5, want == WV_DRAM_NONE ? 0xdeadbeef : wv_dram_result(want), ctx);
	check("os_reg5 writes", r5_writes, want != WV_DRAM_NONE, ctx);
	check("writes", writes, (req != 0) + (want != WV_DRAM_NONE), ctx);
	check("no dram access before init", mem_reads + mem_writes, 0, ctx);

	reads = writes = r5_writes = 0;
	use = px30_sdram_use_666();
	check("second call refuses", use, 0, req);

	reset_sim(req, os_reg7, st);
	use = px30_sdram_use_666();
	reads = writes = r5_writes = 0;
	r5 = 0x12345678;
	ret = tpl_board_dram_check(-1);
	check("init failed ret", (unsigned int)ret, (unsigned int)-1, ctx);
	check("init failed no dram access", mem_reads + mem_writes, 0, ctx);
	check("init failed stray", stray, 0, ctx);
	if (use) {
		check("init failed os_reg5", r5, wv_dram_result(WV_DRAM_INIT_FAILED), ctx);
		check("init failed os_reg6", r6, 0x36353433, ctx);
	} else {
		check("no trial no access", reads + writes, 0, ctx);
		check("no trial os_reg5", r5, 0x12345678, ctx);
		check("no trial os_reg6", r6, 0xcafef00d, ctx);
	}
}

static int run_trained(unsigned int req)
{
	reset_sim(req, WV_OS_REG7_TRIES | 1, 0x8);
	check("trained use", px30_sdram_use_666(), 1, req);
	return tpl_board_dram_check(0);
}

static void geometry(unsigned int req, unsigned int a, unsigned int b, int ok)
{
	int train = req == WV_DRAM_REQUEST_TRAIN;
	unsigned int want;
	int ret;

	reset_sim(req, WV_OS_REG7_TRIES | 1, 0x8);
	check("geometry use", px30_sdram_use_666(), 1, a);
	check("geometry attempt written", r5,
	      wv_dram_result(train ? WV_DRAM_ATTEMPT_TRAIN : WV_DRAM_ATTEMPT), a);
	r2 = a;
	r3 = b;
	ret = tpl_board_dram_check(0);
	want = !ok ? WV_DRAM_GEOMETRY : train ? WV_DRAM_TRAIN_PASSED : WV_DRAM_TRAINED;
	check("geometry ret", (unsigned int)ret, ok && !train ? 0 : (unsigned int)-1, a ^ b);
	check("geometry os_reg5", r5, wv_dram_result(want), a ^ b);
	check("geometry os_reg6", r6, 0x36353433, a ^ b);
	check("geometry stray", stray, 0, a ^ b);
	check("geometry dram tested only when ok", mem_reads != 0, ok, a ^ b);
	if (ok) {
		check("data test writes", (unsigned int)mem_writes, 2 * WV_DRAM_TEST_WINDOWS * WORDS + WALKED, req);
		check("data test reads", (unsigned int)mem_reads, 2 * WV_DRAM_TEST_WINDOWS * WORDS + WALKED, req);
	}
}

static void data_fault(const char *what, unsigned int req, int detectable, unsigned int ctx)
{
	int train = req == WV_DRAM_REQUEST_TRAIN;
	unsigned int want;
	int ret;

	r4 = req;
	r7 = WV_OS_REG7_TRIES | 1;
	rst = 0x8;
	r2 = WV_DRAM_OS_REG2;
	r3 = WV_DRAM_OS_REG3;
	stray = 0;
	check("fault use", px30_sdram_use_666(), 1, ctx);
	ret = tpl_board_dram_check(0);
	want = detectable ? WV_DRAM_DATA : train ? WV_DRAM_TRAIN_PASSED : WV_DRAM_TRAINED;
	checks++;
	if (r5 != wv_dram_result(want)) {
		failures++;
		printf("FAIL %s: os_reg5 0x%08x want 0x%08x (ctx 0x%08x)\n", what, r5,
		       wv_dram_result(want), ctx);
	}
	check(what, (unsigned int)ret, want == WV_DRAM_TRAINED ? 0 : (unsigned int)-1, ctx);
	check("fault stray", stray, 0, ctx);
	reset_mem();
}

static void data_faults(unsigned int req)
{
	unsigned int bit;
	int w;

	reset_mem();
	for (bit = 2; bit <= 30; bit++) {
		alias_clear = 1ul << bit;
		data_fault("address bit stuck at 0", req, 1, bit);
		alias_set = 1ul << bit;
		data_fault("address bit stuck at 1", req, 1, bit);
	}
	for (bit = 0; bit < 32; bit++) {
		stuck_mask = 1u << bit;
		stuck_value = 0;
		data_fault("data bit stuck at 0", req, 1, bit);
		stuck_mask = 1u << bit;
		stuck_value = ~0u;
		data_fault("data bit stuck at 1", req, 1, bit);
	}
	for (w = 0; w < WV_DRAM_TEST_WINDOWS; w++)
		for (bit = 0; bit < 32; bit += 7) {
			stuck_mask = 1u << bit;
			stuck_value = 0;
			stuck_addr = (long)(wv_dram_window(w) + WV_DRAM_TEST_SIZE - 4);
			data_fault("one word stuck at 0", req, 1, w << 8 | bit);
			stuck_mask = 1u << bit;
			stuck_value = ~0u;
			stuck_addr = (long)(wv_dram_window(w) + 0x1234 * 4);
			data_fault("one word stuck at 1", req, 1, w << 8 | bit);
			flip_addr = (long)(wv_dram_window(w) + 0x777 * 4);
			flip_mask = 1u << bit;
			data_fault("one read flipped", req, 1, w << 8 | bit);
		}
	data_fault("no fault", req, 0, 0);
}

int main(void)
{
	unsigned int i, j, n;
	static const unsigned int noise[] = { 0, 0x1, 0xffffffff, 0x57564701, 0x57564702, 0x57564703, 0x575654ff + 1, 0x00575401, 0x57565301 };

	check("request is WV66", WV_DRAM_REQUEST_666, (unsigned int)'W' << 24 | 'V' << 16 | '6' << 8 | '6', 0);
	check("request is WV6T", WV_DRAM_REQUEST_TRAIN, (unsigned int)'W' << 24 | 'V' << 16 | '6' << 8 | 'T', 0);
	check("result is WDM", WV_DRAM_RESULT_MAGIC, (unsigned int)'W' << 24 | 'D' << 16 | 'M' << 8, 0);
	check("result trained", wv_dram_result(WV_DRAM_TRAINED), 0x57444d02, 0);
	check("result attempt", wv_dram_result(WV_DRAM_ATTEMPT), 0x57444d01, 0);
	check("result data", wv_dram_result(WV_DRAM_DATA), 0x57444d05, 0);
	check("result train passed", wv_dram_result(WV_DRAM_TRAIN_PASSED), 0x57444d06, 0);
	check("result train attempt", wv_dram_result(WV_DRAM_ATTEMPT_TRAIN), 0x57444d07, 0);
	check("result is not a tries value", wv_tries(wv_dram_result(WV_DRAM_TRAINED)), 0, 0);
	check("request is not a tries value", wv_tries(WV_DRAM_REQUEST_666), 0, 0);
	check("train request is not a tries value", wv_tries(WV_DRAM_REQUEST_TRAIN), 0, 0);
	check("geometry os_reg2 as read after S3", WV_DRAM_OS_REG2, 0x10006aa1, 0);
	check("geometry os_reg3 as read after S3", WV_DRAM_OS_REG3, 0x20000001, 0);
	check("os_reg6", WV_OS_REG6, 0xff010218, 0);
	check("phy gate", WV_PHY_GATE, 0xff2a0000 + 0xfb * 4, 0);
	check("window 0", wv_dram_window(0), 0x00000000, 0);
	check("window 1", wv_dram_window(1), 0x3ff00000, 0);
	check("window 2", wv_dram_window(2), 0x40000000, 0);
	check("window 3", wv_dram_window(3), 0x7ff00000, 0);
	check("window size", WV_DRAM_TEST_SIZE, 0x40000, 0);
	for (i = 0; i < WV_DRAM_TEST_WINDOWS; i++)
		check("windows avoid ramoops", wv_dram_window(i) + WV_DRAM_TEST_SIZE <= 0x110000 ||
		      wv_dram_window(i) >= 0x110000 + 0x100000, 1, i);
	for (i = 2; i <= WV_DRAM_TOP_BIT; i++)
		check("walk avoids ramoops", (1ul << i) < 0x110000 || (1ul << i) >= 0x110000 + 0xf0000, 1, i);
	check("walk reaches the top address bit", WV_DRAM_TOP_BIT, 30, 0);
	for (i = j = 0, n = ~0u; i < WORDS; i++) {
		j |= wv_dram_pattern(i * 4, 0);
		n &= wv_dram_pattern(i * 4, 0);
	}
	check("every data bit is 1 within a pass", j, ~0u, 0);
	check("every data bit is 0 within a pass", n, 0, 0);
	check("pattern distinct", wv_dram_pattern(0x40, 0) != wv_dram_pattern(0x44, 0), 1, 0);
	check("pattern inverts", wv_dram_pattern(0x40, ~0u), ~wv_dram_pattern(0x40, 0), 0);

	for (i = 0; i < sizeof(requests) / sizeof(requests[0]); i++)
		for (j = 0; j < sizeof(resets) / sizeof(resets[0]); j++) {
			for (n = 0; n <= 0xff; n++)
				one_start(requests[i], WV_OS_REG7_TRIES | n, resets[j]);
			for (n = 0; n < sizeof(noise) / sizeof(noise[0]); n++)
				one_start(requests[i], noise[n], resets[j]);
		}

	for (i = 0; i < 32; i++) {
		geometry(WV_DRAM_REQUEST_666, WV_DRAM_OS_REG2 ^ (1u << i), WV_DRAM_OS_REG3, 0);
		geometry(WV_DRAM_REQUEST_666, WV_DRAM_OS_REG2, WV_DRAM_OS_REG3 ^ (1u << i), 0);
		geometry(WV_DRAM_REQUEST_TRAIN, WV_DRAM_OS_REG2 ^ (1u << i), WV_DRAM_OS_REG3, 0);
	}
	geometry(WV_DRAM_REQUEST_666, WV_DRAM_OS_REG2, WV_DRAM_OS_REG3, 1);
	geometry(WV_DRAM_REQUEST_TRAIN, WV_DRAM_OS_REG2, WV_DRAM_OS_REG3, 1);
	geometry(WV_DRAM_REQUEST_666, 0, 0, 0);

	check("full trial boots on", (unsigned int)run_trained(WV_DRAM_REQUEST_666), 0, 0);
	check("train only never boots on", (unsigned int)run_trained(WV_DRAM_REQUEST_TRAIN), (unsigned int)-1, 0);
	check("train only os_reg5", r5, 0x57444d06, 0);

	data_faults(WV_DRAM_REQUEST_666);
	data_faults(WV_DRAM_REQUEST_TRAIN);
	reset_mem();

	printf("%d checks, %d failures\n", checks, failures);

	return failures != 0;
}
EOF

"$cc" -std=c99 -Wall -Wextra -Werror -I"$tmp/include" -I"$src" -o "$tmp/test" \
	"$tmp/test.c" "$src/boot_guard.c"
"$tmp/test"

python3 -I "$repo/tools/obc/check-dram-666.py" "$patches/0012-ram-rockchip-px30-ddr3-666-mhz-parameters.patch" \
	"$repo/kernel/patches/0005-soc-rockchip-px30-dram-rate.patch"
