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
#include "boot_guard.h"
#include "boot_regs.h"
#include "dram_trial.h"

int px30_sdram_use_666(void);
int tpl_board_dram_check(int ret);

static int failures;
static int checks;
static unsigned int r4, r5, r7, rst, r2, r3;
static unsigned int reads, writes, stray, r5_writes;

unsigned int fake_readl(unsigned long addr)
{
	reads++;
	if (addr == WV_OS_REG4)
		return r4;
	if (addr == WV_OS_REG5)
		return r5;
	if (addr == WV_OS_REG7)
		return r7;
	if (addr == WV_CRU_GLB_RST_ST)
		return rst;
	if (addr == WV_OS_REG2)
		return r2;
	if (addr == WV_OS_REG3)
		return r3;
	stray++;
	return 0;
}

void fake_writel(unsigned int value, unsigned long addr)
{
	writes++;
	if (addr == WV_OS_REG4) {
		r4 = value;
	} else if (addr == WV_OS_REG5) {
		r5 = value;
		r5_writes++;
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
	r7 = os_reg7;
	rst = st;
	r2 = WV_DRAM_OS_REG2;
	r3 = WV_DRAM_OS_REG3;
	reads = writes = stray = r5_writes = 0;
}

static const unsigned int requests[] = {
	0, WV_DRAM_REQUEST_666, 0x57563637, 0x36365657, 0xffffffff, 0x57565401, 0x1,
};
static const unsigned int resets[] = {
	0, 0x00550000, 0x00330000, 0xffc00000, 0x1, 0x8, 0x20, 0x3f, 0x00ff0001, 0x00550008,
};

static unsigned int expect_status(unsigned int req, unsigned int os_reg7, unsigned int st)
{
	if (!req)
		return WV_DRAM_NONE;
	if (req != WV_DRAM_REQUEST_666)
		return WV_DRAM_REFUSED_REQUEST;
	if ((os_reg7 & WV_OS_REG7_MAGIC_MASK) != WV_OS_REG7_TRIES || (os_reg7 & 0xff) != 1)
		return WV_DRAM_REFUSED_TRIES;
	if (!(st & 0x3f))
		return WV_DRAM_REFUSED_COLD;
	return WV_DRAM_ATTEMPT;
}

static void one_start(unsigned int req, unsigned int os_reg7, unsigned int st)
{
	unsigned int want = expect_status(req, os_reg7, st);
	int use;
	int ret;

	check("wv_dram_decide", wv_dram_decide(req, os_reg7, st), want, req ^ os_reg7 ^ st);

	reset_sim(req, os_reg7, st);
	use = px30_sdram_use_666();
	check("use_666", use, want == WV_DRAM_ATTEMPT, req ^ os_reg7 ^ st);
	check("request consumed", r4, 0, req);
	check("os_reg7 untouched", r7, os_reg7, os_reg7);
	check("stray", stray, 0, req ^ os_reg7 ^ st);
	check("os_reg5", r5, want == WV_DRAM_NONE ? 0xdeadbeef : wv_dram_result(want), req ^ os_reg7 ^ st);
	check("os_reg5 writes", r5_writes, want != WV_DRAM_NONE, req ^ os_reg7 ^ st);
	check("writes", writes, (req != 0) + (want != WV_DRAM_NONE), req ^ os_reg7 ^ st);

	reads = writes = r5_writes = 0;
	use = px30_sdram_use_666();
	check("second call refuses", use, 0, req);

	reset_sim(req, os_reg7, st);
	use = px30_sdram_use_666();
	reads = writes = r5_writes = 0;
	r5 = 0x12345678;
	ret = tpl_board_dram_check(-1);
	if (use) {
		check("init failed ret", (unsigned int)ret, (unsigned int)-1, st);
		check("init failed os_reg5", r5, wv_dram_result(WV_DRAM_INIT_FAILED), st);
	} else {
		check("no trial ret", (unsigned int)ret, (unsigned int)-1, st);
		check("no trial no access", reads + writes, 0, st);
		check("no trial os_reg5", r5, 0x12345678, st);
	}
}

static void geometry(unsigned int a, unsigned int b, int ok)
{
	int ret;

	reset_sim(WV_DRAM_REQUEST_666, WV_OS_REG7_TRIES | 1, 0x8);
	check("geometry use", px30_sdram_use_666(), 1, a);
	check("geometry attempt written", r5, wv_dram_result(WV_DRAM_ATTEMPT), a);
	r2 = a;
	r3 = b;
	ret = tpl_board_dram_check(0);
	check("geometry ret", (unsigned int)ret, ok ? 0 : (unsigned int)-1, a ^ b);
	check("geometry os_reg5", r5, wv_dram_result(ok ? WV_DRAM_TRAINED : WV_DRAM_GEOMETRY), a ^ b);
	check("geometry stray", stray, 0, a ^ b);
}

int main(void)
{
	unsigned int i, j, n;
	static const unsigned int noise[] = { 0, 0x1, 0xffffffff, 0x57564701, 0x57564702, 0x57564703, 0x575654ff + 1, 0x00575401, 0x57565301 };

	check("request is WV66", WV_DRAM_REQUEST_666, (unsigned int)'W' << 24 | 'V' << 16 | '6' << 8 | '6', 0);
	check("result is WDM", WV_DRAM_RESULT_MAGIC, (unsigned int)'W' << 24 | 'D' << 16 | 'M' << 8, 0);
	check("result trained", wv_dram_result(WV_DRAM_TRAINED), 0x57444d02, 0);
	check("result attempt", wv_dram_result(WV_DRAM_ATTEMPT), 0x57444d01, 0);
	check("result is not a tries value", wv_tries(wv_dram_result(WV_DRAM_TRAINED)), 0, 0);
	check("request is not a tries value", wv_tries(WV_DRAM_REQUEST_666), 0, 0);
	check("geometry os_reg2 as read after S3", WV_DRAM_OS_REG2, 0x10006aa1, 0);
	check("geometry os_reg3 as read after S3", WV_DRAM_OS_REG3, 0x20000001, 0);

	for (i = 0; i < sizeof(requests) / sizeof(requests[0]); i++)
		for (j = 0; j < sizeof(resets) / sizeof(resets[0]); j++) {
			for (n = 0; n <= 0xff; n++)
				one_start(requests[i], WV_OS_REG7_TRIES | n, resets[j]);
			for (n = 0; n < sizeof(noise) / sizeof(noise[0]); n++)
				one_start(requests[i], noise[n], resets[j]);
		}

	for (i = 0; i < 32; i++) {
		geometry(WV_DRAM_OS_REG2 ^ (1u << i), WV_DRAM_OS_REG3, 0);
		geometry(WV_DRAM_OS_REG2, WV_DRAM_OS_REG3 ^ (1u << i), 0);
	}
	geometry(WV_DRAM_OS_REG2, WV_DRAM_OS_REG3, 1);
	geometry(0, 0, 0);

	printf("%d checks, %d failures\n", checks, failures);

	return failures != 0;
}
EOF

"$cc" -std=c99 -Wall -Wextra -Werror -I"$tmp/include" -I"$src" -o "$tmp/test" \
	"$tmp/test.c" "$src/boot_guard.c" "$src/dram_trial.c"
"$tmp/test"

python3 -I "$repo/tools/obc/check-dram-666.py" "$patches/0012-ram-rockchip-px30-ddr3-666-mhz-parameters.patch" \
	"$repo/kernel/patches/0005-soc-rockchip-px30-dram-rate.patch"
