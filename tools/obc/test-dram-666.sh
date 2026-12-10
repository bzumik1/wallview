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
		--include='board/itead/nspanel_pro_86/dram_666.*' "$p")
done
mkdir -p "$tmp/include/asm/arch-rockchip" "$tmp/include/linux"
cat >"$tmp/include/asm/io.h" <<'EOF'
#ifndef FAKE_ASM_IO_H
#define FAKE_ASM_IO_H

unsigned int fake_readl(unsigned long addr);
void fake_writel(unsigned int value, unsigned long addr);

#define readl(addr) fake_readl((unsigned long)(addr))
#define writel(value, addr) fake_writel((value), (unsigned long)(addr))

#endif
EOF
cat >"$tmp/include/linux/delay.h" <<'EOF'
void udelay(unsigned long usec);
EOF
cat >"$tmp/include/asm/arch-rockchip/i2c.h" <<'EOF'
#define I2C_CON_EN		(1 << 0)
#define I2C_CON_MOD(mod)	((mod) << 1)
#define I2C_MODE_TX		0
#define I2C_MODE_TRX		1
#define I2C_CON_START		(1 << 3)
#define I2C_CON_STOP		(1 << 4)
#define I2C_CON_LASTACK		(1 << 5)
#define I2C_MRXADDR_SET(vld, addr)	(((vld) << 24) | (addr))
#define I2C_MRXRADDR_SET(vld, raddr)	(((vld) << 24) | (raddr))
#define I2C_MBTFIPD		(1 << 2)
#define I2C_MBRFIPD		(1 << 3)
#define I2C_STARTIPD		(1 << 4)
#define I2C_STOPIPD		(1 << 5)
#define I2C_NAKRCVIPD		(1 << 6)
#define I2C_IPD_ALL_CLEAN	0x7f
EOF
if [ $# -eq 1 ]; then
	real=$1/arch/arm/include/asm/arch-rockchip/i2c.h
	printf '#include <stdio.h>\n#include HEADER\nint main(void)\n{\n' >"$tmp/const.c"
	for e in I2C_CON_EN 'I2C_CON_MOD(I2C_MODE_TX)' 'I2C_CON_MOD(I2C_MODE_TRX)' I2C_CON_START I2C_CON_STOP \
		I2C_CON_LASTACK 'I2C_MRXADDR_SET(1,0x40)' 'I2C_MRXRADDR_SET(1,0xbb)' I2C_MBTFIPD I2C_MBRFIPD \
		I2C_STARTIPD I2C_STOPIPD I2C_NAKRCVIPD I2C_IPD_ALL_CLEAN; do
		printf 'printf("%%x\\n", (unsigned int)(%s));\n' "$e" >>"$tmp/const.c"
	done
	printf 'return 0;\n}\n' >>"$tmp/const.c"
	sed '/^#include/d; /^struct/,/^};/d' "$real" >"$tmp/real.h"
	"$cc" -DHEADER="\"$tmp/real.h\"" -o "$tmp/c1" "$tmp/const.c"
	"$cc" -DHEADER="\"$tmp/include/asm/arch-rockchip/i2c.h\"" -o "$tmp/c2" "$tmp/const.c"
	[ "$("$tmp/c1")" = "$("$tmp/c2")" ] || {
		echo "FAIL the fake i2c.h differs from U-Boot's" >&2
		exit 1
	}
fi

src=$tmp/board/itead/nspanel_pro_86
cat >"$tmp/test.c" <<'EOF'
#include <stdio.h>
#include <stdlib.h>
#include "boot_guard.h"
#include "boot_regs.h"
#include "dram_666.h"
#include "dram_666.c"

#define PAGES 64
#define WORDS (WV_DRAM_TEST_SIZE / 4)
#define CLKSEL_BEFORE 0x0b25u
#define GATE 0x36353433u
#define RK809_WRITE (0x20u << 1)

enum bus {
	BUS_OK, BUS_NAK, BUS_DEAD, BUS_NAK_WRITE, BUS_IGNORE_WRITE, BUS_WRONG_WRITE,
	BUS_NO_STOP, BUS_READ_BACK_NAK, BUS_MODES
};

static int failures;
static int checks;
static unsigned int r4, r5, r6, r7, rst, r2, r3;
static unsigned int stray, reg_writes, i2c_access;
static unsigned long mem_reads, mem_writes, waited;

static enum bus bus;
static unsigned int vsel, clksel, iomux, con, clkdiv, ien, raw, mrxaddr, mrxraddr, txdata, rxdata;
static unsigned int pmic_writes, pmic_reads, pmic_bad, bad_clock, started;
static unsigned long settled;

static unsigned long page_hi[PAGES];
static unsigned int *page_mem[PAGES];
static int pages;
static unsigned long alias_clear, alias_set;
static unsigned int stuck_mask, stuck_value, flip_mask;
static long stuck_addr, flip_addr;

static const unsigned int gate_raw[4] = { 0xabcd0033, 0x00000134, 0xffffff35, 0x12345636 };

void udelay(unsigned long usec)
{
	waited += usec;
	settled += usec;
}

static int in_window(unsigned long addr)
{
	int bit;

	for (bit = 2; bit <= WV_DRAM_TOP_BIT; bit++)
		if (addr >= 1ul << bit && addr < (1ul << bit) + WV_DRAM_TEST_SIZE)
			return !(addr & 3);
	return 0;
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
	stuck_mask = stuck_value = flip_mask = 0;
	stuck_addr = flip_addr = -1;
	mem_reads = mem_writes = 0;
}

static void i2c_clock_check(void)
{
	if ((clksel & 0xff) != 0x80 || clkdiv != 0x000e000e || (iomux & 0xf) != 5)
		bad_clock++;
}

static void i2c_trigger(int rx, unsigned int count)
{
	unsigned int mode = con >> 1 & 3;

	i2c_clock_check();
	if (!(con & I2C_CON_EN) || !started) {
		pmic_bad++;
		return;
	}
	if (bus == BUS_DEAD)
		return;
	if (bus == BUS_NAK) {
		raw |= I2C_NAKRCVIPD | I2C_MBRFIPD | I2C_MBTFIPD;
		rxdata = 0x32;
		return;
	}
	if (rx) {
		if (mode != I2C_MODE_TRX || count != 1 || !(con & I2C_CON_LASTACK) ||
		    mrxaddr != (1u << 24 | RK809_WRITE) || mrxraddr != (1u << 24 | 0xbb))
			pmic_bad++;
		if (bus == BUS_READ_BACK_NAK && pmic_writes) {
			raw |= I2C_NAKRCVIPD;
			return;
		}
		pmic_reads++;
		rxdata = 0xa5a5a500u | vsel;
		raw |= I2C_MBRFIPD;
		return;
	}
	if (mode != I2C_MODE_TX || count != 3 || (txdata & 0xffff) != (0xbb00 | RK809_WRITE))
		pmic_bad++;
	if (bus == BUS_NAK_WRITE) {
		raw |= I2C_NAKRCVIPD | I2C_MBTFIPD;
		return;
	}
	pmic_writes++;
	if (txdata >> 16 != 0x32)
		pmic_bad++;
	if (bus == BUS_WRONG_WRITE)
		vsel = 0x7f;
	else if (bus != BUS_IGNORE_WRITE)
		vsel = txdata >> 16 & 0xff;
	settled = 0;
	raw |= I2C_MBTFIPD;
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
	switch (addr) {
	case WV_OS_REG7:
		return r7;
	case WV_CRU_GLB_RST_ST:
		return rst;
	case WV_OS_REG2:
		return r2;
	case WV_OS_REG3:
		return r3;
	case WV_CRU_CLKSEL49:
		i2c_access++;
		return clksel;
	case WV_I2C0_IPD:
		i2c_access++;
		return raw & ien;
	case WV_I2C0_RXDATA0:
		i2c_access++;
		return rxdata;
	}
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
	reg_writes++;
	switch (addr) {
	case WV_OS_REG4:
		r4 = value;
		return;
	case WV_OS_REG5:
		r5 = value;
		return;
	case WV_OS_REG6:
		r6 = value;
		return;
	}
	i2c_access++;
	switch (addr) {
	case WV_CRU_CLKSEL49:
		clksel = (clksel & ~(value >> 16)) | (value & value >> 16);
		return;
	case WV_PMUGRF_GPIO0B_IOMUX:
		iomux = (iomux & ~(value >> 16)) | (value & value >> 16);
		return;
	case WV_I2C0_CON:
		con = value;
		if (bus == BUS_DEAD || !(value & I2C_CON_EN))
			return;
		if (value & I2C_CON_START) {
			i2c_clock_check();
			started = 1;
			txdata = 0;
			raw |= I2C_STARTIPD;
		}
		if (value & I2C_CON_STOP) {
			started = 0;
			if (bus != BUS_NO_STOP)
				raw |= I2C_STOPIPD;
		}
		return;
	case WV_I2C0_CLKDIV:
		clkdiv = value;
		return;
	case WV_I2C0_MRXADDR:
		mrxaddr = value;
		return;
	case WV_I2C0_MRXRADDR:
		mrxraddr = value;
		return;
	case WV_I2C0_MTXCNT:
		i2c_trigger(0, value);
		return;
	case WV_I2C0_MRXCNT:
		i2c_trigger(1, value);
		return;
	case WV_I2C0_IEN:
		ien = value;
		return;
	case WV_I2C0_IPD:
		raw &= ~value;
		return;
	case WV_I2C0_TXDATA0:
		txdata = value;
		return;
	}
	stray++;
}

static void check(const char *what, unsigned int a, unsigned int b, unsigned int ctx)
{
	checks++;
	if (a != b) {
		failures++;
		printf("FAIL %s: got 0x%08x want 0x%08x (ctx 0x%08x)\n", what, a, b, ctx);
		if (failures == 20)
			exit(1);
	}
}

static void reset_sim(unsigned int os_reg7, unsigned int st, enum bus mode, unsigned int v)
{
	r4 = 0x44444444;
	r5 = 0xdeadbeef;
	r6 = 0xcafef00d;
	r7 = os_reg7;
	rst = st;
	r2 = WV_DRAM_OS_REG2;
	r3 = WV_DRAM_OS_REG3;
	bus = mode;
	vsel = v;
	clksel = CLKSEL_BEFORE;
	iomux = 0;
	con = clkdiv = mrxaddr = mrxraddr = txdata = 0;
	ien = 0;
	raw = 0x7f;
	started = 0;
	pmic_writes = pmic_reads = pmic_bad = bad_clock = 0;
	stray = reg_writes = i2c_access = 0;
	waited = settled = 0;
	reset_mem();
}

static void untouched(unsigned int ctx)
{
	check("333: no register written", reg_writes, 0, ctx);
	check("333: no i2c access", i2c_access, 0, ctx);
	check("333: no dram access", mem_reads + mem_writes, 0, ctx);
	check("333: os_reg4 kept", r4, 0x44444444, ctx);
	check("333: os_reg5 kept", r5, 0xdeadbeef, ctx);
	check("333: os_reg6 kept", r6, 0xcafef00d, ctx);
	check("333: vdd_log kept", vsel, 0x28, ctx);
}

static void one_start(unsigned int os_reg7, unsigned int st)
{
	unsigned int ctx = os_reg7 ^ st;
	int want = (os_reg7 & 0xffffff00) == 0x57565400 && (os_reg7 & 0xff) == 1 && !(st & 0x3f);
	int ret;

	reset_sim(os_reg7, st, BUS_OK, 0x28);
	check("use_666", px30_sdram_use_666(), want, ctx);
	check("os_reg7 kept", r7, os_reg7, ctx);
	check("stray", stray, 0, ctx);
	check("no dram access before init", mem_reads + mem_writes, 0, ctx);
	if (!want) {
		untouched(ctx);
		check("333: init error passed on", (unsigned int)tpl_board_dram_check(-1), (unsigned int)-1, ctx);
		check("333: init success passed on", tpl_board_dram_check(0), 0, ctx);
		untouched(ctx);
		return;
	}
	check("666: attempt", r5, 0x57444d01, ctx);
	check("666: os_reg4", r4, 0x57422832, ctx);
	check("666: os_reg6 kept before init", r6, 0xcafef00d, ctx);
	ret = tpl_board_dram_check(-1);
	check("666: init failed", (unsigned int)ret, (unsigned int)-1, ctx);
	check("666: init failed os_reg5", r5, 0x57444d03, ctx);
	check("666: init failed os_reg6", r6, GATE, ctx);
	check("666: init failed no dram access", mem_reads + mem_writes, 0, ctx);
}

static int vdd_log_ok(enum bus mode, unsigned int v, unsigned int *after)
{
	int low = v < 0x32;

	*after = v;
	switch (mode) {
	case BUS_OK:
		*after = low ? 0x32 : v;
		return *after <= 0x44;
	case BUS_IGNORE_WRITE:
		return !low && v <= 0x44;
	case BUS_WRONG_WRITE:
		*after = low ? 0x7f : v;
		return *after <= 0x44;
	case BUS_NAK_WRITE:
	case BUS_READ_BACK_NAK:
		*after = low ? 0xff : v;
		return !low && v <= 0x44;
	default:
		*after = 0xff;
		return 0;
	}
}

static void voltage(enum bus mode, unsigned int v)
{
	unsigned int ctx = (unsigned int)mode << 8 | v;
	unsigned int after;
	int read_fails = mode == BUS_NAK || mode == BUS_DEAD || mode == BUS_NO_STOP;
	int want = vdd_log_ok(mode, v, &after);
	int writes = v < 0x32 && !read_fails && mode != BUS_NAK_WRITE;

	reset_sim(WV_OS_REG7_TRIES | 1, 0, mode, v);
	check("voltage: use_666", px30_sdram_use_666(), want, ctx);
	check("voltage: os_reg5", r5, want ? 0x57444d01 : 0x57444d14, ctx);
	check("voltage: os_reg4", r4, 0x57420000 | (read_fails ? 0xff : v) << 8 | after, ctx);
	check("voltage: pmic writes", pmic_writes, writes, ctx);
	check("voltage: only 0xbb = 0x32", pmic_bad, 0, ctx);
	check("voltage: 100 kHz from 24 MHz", bad_clock, 0, ctx);
	check("voltage: clksel49 restored", clksel, CLKSEL_BEFORE, ctx);
	check("voltage: pins on i2c0", iomux, 5, ctx);
	check("voltage: controller off", con | ien, 0, ctx);
	check("voltage: stray", stray, 0, ctx);
	check("voltage: waits under 100 ms", waited < 100000, 1, ctx);
	if (writes)
		check("voltage: settles 500 us", settled >= 500, 1, ctx);
	if (!writes)
		check("voltage: value kept", vsel, v, ctx);
	if (want) {
		check("voltage: at least 1.125 V", vsel >= 0x32 && vsel <= 0x44, 1, ctx);
	} else {
		reg_writes = 0;
		check("voltage: 333 init passed on", tpl_board_dram_check(0), 0, ctx);
		check("voltage: 333 error passed on", (unsigned int)tpl_board_dram_check(-1), (unsigned int)-1, ctx);
		check("voltage: 333 writes nothing more", reg_writes + mem_writes, 0, ctx);
	}
}

static void start_666(unsigned int ctx)
{
	r7 = WV_OS_REG7_TRIES | 1;
	rst = 0;
	bus = BUS_OK;
	vsel = 0x32;
	stray = 0;
	check("start at 666", px30_sdram_use_666(), 1, ctx);
}

static void geometry(unsigned int a, unsigned int b, int ok)
{
	int ret;

	reset_sim(WV_OS_REG7_TRIES | 1, 0, BUS_OK, 0x32);
	start_666(a);
	r2 = a;
	r3 = b;
	ret = tpl_board_dram_check(0);
	check("geometry ret", (unsigned int)ret, ok ? 0 : (unsigned int)-1, a ^ b);
	check("geometry os_reg5", r5, ok ? 0x57444d02 : 0x57444d04, a ^ b);
	check("geometry os_reg6", r6, GATE, a ^ b);
	check("geometry stray", stray, 0, a ^ b);
	check("geometry dram tested only when ok", mem_reads != 0, ok, a ^ b);
	if (ok) {
		check("data test writes", mem_writes, 2 * (WV_DRAM_TOP_BIT - 1) * WORDS, 0);
		check("data test reads", mem_reads, 2 * (WV_DRAM_TOP_BIT - 1) * WORDS, 0);
	}
}

static void data_fault(const char *what, int detectable, unsigned int ctx)
{
	int ret;

	start_666(ctx);
	ret = tpl_board_dram_check(0);
	check(what, r5, detectable ? 0x57444d05 : 0x57444d02, ctx);
	check(what, (unsigned int)ret, detectable ? (unsigned int)-1 : 0, ctx);
	check("fault stray", stray, 0, ctx);
	reset_mem();
}

static void data_faults(void)
{
	unsigned int bit;
	int w;

	reset_sim(WV_OS_REG7_TRIES | 1, 0, BUS_OK, 0x32);
	for (bit = 2; bit <= 30; bit++) {
		alias_clear = 1ul << bit;
		data_fault("address bit stuck at 0", 1, bit);
		alias_set = 1ul << bit;
		data_fault("address bit stuck at 1", 1, bit);
	}
	for (bit = 0; bit < 32; bit++) {
		stuck_mask = 1u << bit;
		stuck_value = 0;
		data_fault("data bit stuck at 0", 1, bit);
		stuck_mask = 1u << bit;
		stuck_value = ~0u;
		data_fault("data bit stuck at 1", 1, bit);
	}
	for (w = 12; w <= WV_DRAM_TOP_BIT; w++)
		for (bit = 0; bit < 32; bit += 7) {
			stuck_mask = 1u << bit;
			stuck_value = 0;
			stuck_addr = (long)((1ul << w) + WV_DRAM_TEST_SIZE - 4);
			data_fault("one word stuck at 0", 1, w << 8 | bit);
			stuck_mask = 1u << bit;
			stuck_value = ~0u;
			stuck_addr = (long)((1ul << w) + 0x234 * 4);
			data_fault("one word stuck at 1", 1, w << 8 | bit);
			flip_addr = (long)((1ul << w) + 0x377 * 4);
			flip_mask = 1u << bit;
			data_fault("one read flipped", 1, w << 8 | bit);
		}
	data_fault("no fault", 0, 0);
}

int main(void)
{
	static const unsigned int noise[] = {
		0, 1, 0xffffffff, 0x57564701, 0x57564702, 0x57575401, 0x00575401, 0x57565301, 0x57424d01
	};
	static const unsigned int high[] = { 0, 0x00550000, 0x00330000, 0xffc00000, 0x40, 0xffffffc0 };
	unsigned int i, j, n, ones = 0, zeroes = ~0u;

	check("geometry os_reg2 as read after S3", WV_DRAM_OS_REG2, 0x10006aa1, 0);
	check("geometry os_reg3 as read after S3", WV_DRAM_OS_REG3, 0x20000001, 0);
	check("result is WDM", WV_DRAM_RESULT_MAGIC, (unsigned int)'W' << 24 | 'D' << 16 | 'M' << 8, 0);
	check("vdd_log is WB", WV_VDD_LOG_MAGIC, (unsigned int)'W' << 24 | 'B' << 16, 0);
	check("result is not a tries value", wv_tries(0x57444d01), 0, 0);
	check("vdd_log is not a tries value", wv_tries(0x57420101), 0, 0);
	check("target 1.125 V", 500000 + 12500 * WV_VDD_LOG_TARGET, 1125000, 0);
	check("limit 1.35 V", 500000 + 12500 * WV_VDD_LOG_MAX, 1350000, 0);
	check("scl 100 kHz", 24000000 / (8 * (14 + 1 + 14 + 1)), 100000, 0);
	check("os_reg4", WV_OS_REG4, 0xff010210, 0);
	check("os_reg5", WV_OS_REG5, 0xff010214, 0);
	check("os_reg6", WV_OS_REG6, 0xff010218, 0);
	check("phy gate", WV_PHY_GATE, 0xff2a0000 + 0xfb * 4, 0);
	check("windows reach the top address bit", WV_DRAM_TOP_BIT, 30, 0);
	for (i = 2; i <= WV_DRAM_TOP_BIT; i++)
		check("windows avoid ramoops", (1ul << i) + WV_DRAM_TEST_SIZE <= 0x110000 ||
		      (1ul << i) >= 0x110000 + 0xf0000, 1, i);
	for (i = 0; i < WORDS; i++) {
		ones |= wv_dram_pattern(i * 4, 0);
		zeroes &= wv_dram_pattern(i * 4, 0);
	}
	check("every data bit is 1 in a window", ones, ~0u, 0);
	check("every data bit is 0 in a window", zeroes, 0, 0);

	for (i = 0; i < sizeof(high) / sizeof(high[0]); i++)
		for (j = 0; j < 0x40; j++) {
			for (n = 0; n <= 0xff; n++)
				one_start(WV_OS_REG7_TRIES | n, high[i] | j);
			for (n = 0; n < sizeof(noise) / sizeof(noise[0]); n++)
				one_start(noise[n], high[i] | j);
		}

	for (i = 0; i < BUS_MODES; i++)
		for (j = 0; j <= 0xff; j++)
			voltage(i, j);

	for (i = 0; i < 32; i++) {
		geometry(WV_DRAM_OS_REG2 ^ 1u << i, WV_DRAM_OS_REG3, 0);
		geometry(WV_DRAM_OS_REG2, WV_DRAM_OS_REG3 ^ 1u << i, 0);
	}
	geometry(WV_DRAM_OS_REG2, WV_DRAM_OS_REG3, 1);
	geometry(0, 0, 0);

	data_faults();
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
