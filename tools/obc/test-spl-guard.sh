#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
patches=$repo/bootloader/u-boot/patches
cc=${CC:-cc}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

for p in "$patches"/0003-*.patch "$patches"/0004-*.patch "$patches"/0007-*.patch "$patches"/0008-*.patch "$patches"/0010-*.patch; do
	(cd "$tmp" && git apply --include='board/itead/nspanel_pro_86/boot_guard.*' \
		--include='board/itead/nspanel_pro_86/boot_regs.h' \
		--include='board/itead/nspanel_pro_86/spl_guard.c' \
		--include='board/itead/nspanel_pro_86/tpl_watchdog.c' "$p")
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

src=$tmp/board/itead/nspanel_pro_86
cat >"$tmp/test.c" <<'EOF'
#include <stdio.h>
#include "boot_guard.h"
#include "boot_regs.h"

void tpl_board_init(void);
void tpl_board_dram_done(int ret);

static int failures;
static int checks;
static unsigned int sim_os_reg7, glb_rst_con, wdt_cr, wdt_torr;
static unsigned int wdt_restarts, writes, stray;
static unsigned int glb_at, torr_at, cr_at, restart_at;

unsigned int fake_readl(unsigned long addr)
{
	if (addr == WV_OS_REG7)
		return sim_os_reg7;
	stray++;
	return 0;
}

void fake_writel(unsigned int value, unsigned long addr)
{
	writes++;
	if (addr == WV_OS_REG7) {
		sim_os_reg7 = value;
	} else if (addr == WV_CRU_GLB_RST_CON) {
		glb_rst_con = value;
		glb_at = writes;
	} else if (addr == WV_WDT_CR) {
		wdt_cr = value;
		cr_at = writes;
	} else if (addr == WV_WDT_TORR) {
		wdt_torr = value;
		torr_at = writes;
	} else if (addr == WV_WDT_CRR && value == WV_WDT_CRR_RESTART) {
		wdt_restarts++;
		restart_at = writes;
	} else {
		stray++;
	}
}

static int wdt_armed(void)
{
	return wdt_cr == WV_WDT_CR_RESET_MODE && wdt_torr == WV_WDT_TORR_LONGEST &&
	       wdt_restarts > 0 && torr_at < cr_at && cr_at < restart_at &&
	       glb_rst_con == WV_GLB_RST_CON_WDT_SND && glb_at < cr_at;
}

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

static void tpl_start(unsigned int start)
{
	sim_os_reg7 = start;
	glb_rst_con = 0;
	wdt_cr = 0;
	wdt_torr = 0;
	wdt_restarts = 0;
	writes = 0;
	stray = 0;
	glb_at = 0;
	torr_at = 0;
	cr_at = 0;
	restart_at = 0;
	tpl_board_init();
}

static void check_tpl(unsigned int start, unsigned int counted, int armed_before)
{
	unsigned int after_init;

	tpl_start(start);
	check_value("tpl OS_REG7", start, sim_os_reg7, counted);
	check_value("tpl CRU_GLB_RST_CON", start, glb_rst_con, WV_GLB_RST_CON_WDT_SND);
	check_value("tpl watchdog before DRAM", start, wdt_armed(), armed_before);
	if (!armed_before) {
		check_value("tpl WDT_CR writes before DRAM", start, cr_at, 0);
		check_value("tpl WDT_TORR writes before DRAM", start, torr_at, 0);
		check_value("tpl watchdog restarts before DRAM", start, restart_at, 0);
	}
	after_init = writes;
	tpl_board_dram_done(-1);
	check_value("tpl writes after a failed DRAM init", start, writes - after_init, 0);
	check_value("tpl watchdog after a failed DRAM init", start, wdt_armed(), armed_before);
	check_value("tpl stray accesses", start, stray, 0);

	tpl_start(start);
	tpl_board_dram_done(0);
	check_value("tpl watchdog after DRAM init", start, wdt_armed(), 1);
	check_value("tpl OS_REG7 after DRAM init", start, sim_os_reg7, counted);
	check_value("tpl stray accesses", start, stray, 0);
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
		check_tpl(reg, WV_OS_REG7_TRIES | (n < 0xff ? n + 1 : 0xff), n < 3);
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
		check_tpl(noise[i], WV_OS_REG7_TRIES | 1, 1);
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
	check_value("wv_guard_write_failed_dnl", WV_REASON_NONE, wv_guard_write_failed_dnl(WV_REASON_NONE), 0);
	check_value("wv_guard_write_failed_dnl", WV_REASON_TRIES, wv_guard_write_failed_dnl(WV_REASON_TRIES), 1);
	check_value("wv_guard_write_failed_dnl", WV_REASON_MARKER, wv_guard_write_failed_dnl(WV_REASON_MARKER), 0);
	check_value("wv_guard_write_failed_dnl", WV_REASON_LOAD, wv_guard_write_failed_dnl(WV_REASON_LOAD), 0);

	printf("%d checks, %d failures\n", checks, failures);

	return failures != 0;
}
EOF

"$cc" -std=c99 -Wall -Wextra -Werror -I"$tmp/include" -I"$src" -o "$tmp/test" \
	"$tmp/test.c" "$src/boot_guard.c" "$src/tpl_watchdog.c"
"$tmp/test"

cat >"$tmp/include/blk.h" <<'EOF'
#ifndef FAKE_BLK_H
#define FAKE_BLK_H

typedef unsigned char u8;
typedef unsigned long lbaint_t;

struct blk_desc {
	unsigned long blksz;
};

unsigned long blk_dread(struct blk_desc *desc, lbaint_t start, unsigned long count, void *buf);
unsigned long blk_dwrite(struct blk_desc *desc, lbaint_t start, unsigned long count, const void *buf);
int blk_dselect_hwpart(struct blk_desc *desc, int hwpart);

#endif
EOF
cat >"$tmp/include/memalign.h" <<'EOF'
#define ALLOC_CACHE_ALIGN_BUFFER(type, name, size) type name[size] __attribute__((aligned(64)))
EOF
cat >"$tmp/include/mmc.h" <<'EOF'
struct mmc;
int mmc_init_device(int num);
struct mmc *find_mmc_device(int dev_num);
int mmc_init(struct mmc *mmc);
struct blk_desc *mmc_get_blk_desc(struct mmc *mmc);
EOF
cat >"$tmp/include/spl.h" <<'EOF'
void spl_board_init(void);
void board_spl_boot_failed(void);
void spl_board_prepare_for_boot(void);
EOF
cat >"$tmp/include/asm/arch-rockchip/bootrom.h" <<'EOF'
#define BROM_BOOT_NEXTSTAGE 1
#define BROM_BOOT_ENTER_DNL 2
void back_to_bootrom(int brom_cmd);
EOF
cat >"$tmp/include/asm/byteorder.h" <<'EOF'
typedef unsigned int __le32;
#define le32_to_cpup(p) (*(const unsigned int *)(p))
#define cpu_to_le32(x) ((__le32)(x))
EOF
echo '#define EIO 5' >"$tmp/include/linux/errno.h"
echo '#include <string.h>' >"$tmp/include/linux/string.h"

cat >"$tmp/spl.c" <<'EOF'
#include <setjmp.h>
#include <stdio.h>
#include <string.h>
#include <blk.h>
#include <spl.h>
#include <asm/arch-rockchip/bootrom.h>
#include "boot_guard.h"
#include "boot_regs.h"

#define SECTOR_ID 64UL
#define SECTOR_MARKER 0x59c3ffUL
#define ID_VALID 0x0ff0aa55u

enum outcome { BOOTS_ON, GUARD_WAIT, DOWNLOAD };

static const char *const outcome_name[] = { "boots on", "guard wait", "download mode" };

static struct blk_desc emmc_desc = { 512 };
static int emmc_ok, marker_read_ok, id_write_ok, marker_write_ok;
static unsigned int os_reg7, id_word, marker_word, glb_rst_con;
static unsigned int wdt_restarts, stray, id_writes, marker_writes, nonzero_tail;
static unsigned int write_seq, id_seq, marker_seq;
static unsigned int ops_since_kick, unkicked_ops;
static int brom_cmd, caches_off, dnl_kicked;
static jmp_buf out;
static int failures;
static int checks;

unsigned int fake_readl(unsigned long addr)
{
	if (addr == WV_OS_REG7)
		return os_reg7;
	stray++;
	return 0;
}

void fake_writel(unsigned int value, unsigned long addr)
{
	if (addr == WV_OS_REG7) {
		os_reg7 = value;
		if ((value & WV_OS_REG7_MAGIC_MASK) == WV_OS_REG7_GUARD)
			longjmp(out, 1 + GUARD_WAIT);
	} else if (addr == WV_CRU_GLB_RST_CON) {
		glb_rst_con = value;
	} else if (addr == WV_WDT_CRR && value == WV_WDT_CRR_RESTART) {
		wdt_restarts++;
		ops_since_kick = 0;
	} else {
		stray++;
	}
}

static void emmc_op(void)
{
	ops_since_kick++;
	if (!wdt_restarts)
		unkicked_ops++;
}

void spl_board_prepare_for_boot(void)
{
	caches_off = 1;
}

void back_to_bootrom(int cmd)
{
	brom_cmd = cmd;
	if (!caches_off)
		brom_cmd = -1;
	dnl_kicked = ops_since_kick == 0;
	longjmp(out, 1 + DOWNLOAD);
}

int mmc_init_device(int num)
{
	emmc_op();
	return num != 0 || !emmc_ok;
}

struct mmc *find_mmc_device(int dev_num)
{
	return dev_num == 0 ? (struct mmc *)&emmc_desc : NULL;
}

int mmc_init(struct mmc *mmc)
{
	return mmc == NULL;
}

struct blk_desc *mmc_get_blk_desc(struct mmc *mmc)
{
	return (struct blk_desc *)mmc;
}

int blk_dselect_hwpart(struct blk_desc *desc, int hwpart)
{
	return desc != &emmc_desc || hwpart != 0;
}

unsigned long blk_dread(struct blk_desc *desc, lbaint_t start, unsigned long count, void *buf)
{
	emmc_op();
	if (desc != &emmc_desc || count != 1 || start != SECTOR_MARKER || !marker_read_ok) {
		if (start != SECTOR_MARKER)
			stray++;
		return 0;
	}
	memset(buf, 0xa5, 512);
	memcpy(buf, &marker_word, 4);
	return 1;
}

unsigned long blk_dwrite(struct blk_desc *desc, lbaint_t start, unsigned long count, const void *buf)
{
	const unsigned char *b = buf;
	unsigned int word, i;

	emmc_op();
	if (desc != &emmc_desc || count != 1) {
		stray++;
		return 0;
	}
	memcpy(&word, buf, 4);
	for (i = 4; i < 512; i++)
		if (b[i])
			nonzero_tail++;
	write_seq++;
	if (start == SECTOR_ID) {
		id_writes++;
		id_seq = write_seq;
		if (!id_write_ok)
			return 0;
		id_word = word;
		return 1;
	}
	if (start == SECTOR_MARKER) {
		marker_writes++;
		marker_seq = write_seq;
		if (!marker_write_ok)
			return 0;
		marker_word = word;
		return 1;
	}
	stray++;
	return 0;
}

static void check(int ok, const char *what, const char *ctx)
{
	checks++;
	if (!ok) {
		failures++;
		printf("FAIL %s: %s\n", ctx, what);
	}
}

static void reset_sim(unsigned int reg, unsigned int marker, int emmc, int mread, int idw, int mw)
{
	os_reg7 = reg;
	marker_word = marker;
	id_word = ID_VALID;
	emmc_ok = emmc;
	marker_read_ok = mread;
	id_write_ok = idw;
	marker_write_ok = mw;
	glb_rst_con = 0;
	wdt_restarts = 0;
	stray = 0;
	id_writes = 0;
	marker_writes = 0;
	nonzero_tail = 0;
	write_seq = 0;
	id_seq = 0;
	marker_seq = 0;
	ops_since_kick = 0;
	unkicked_ops = 0;
	brom_cmd = 0;
	caches_off = 0;
	dnl_kicked = 0;
}

static void expect(enum outcome got, enum outcome want, unsigned int reg, unsigned int marker,
		   unsigned int id_want, unsigned int marker_want, unsigned int reg_want,
		   const char *ctx)
{
	char what[160];

	snprintf(what, sizeof(what), "outcome %s, want %s", outcome_name[got], outcome_name[want]);
	check(got == want, what, ctx);
	check(want != DOWNLOAD || brom_cmd == BROM_BOOT_ENTER_DNL, "download mode command with the MMU and caches off", ctx);
	check(want == DOWNLOAD || caches_off == 0, "caches off without download mode", ctx);
	check(want != DOWNLOAD || dnl_kicked, "eMMC access between the last watchdog restart and download mode", ctx);
	check(unkicked_ops == 0, "eMMC access before the first watchdog restart", ctx);
	check(marker_seq == 0 || id_seq == 0 || id_seq < marker_seq, "marker zeroed before sector 64", ctx);
	check(id_word == id_want, "sector 64", ctx);
	check(marker_word == marker_want, "marker", ctx);
	check(os_reg7 == reg_want, "OS_REG7", ctx);
	check(stray == 0, "stray access", ctx);
	check(nonzero_tail == 0, "sector tail not zero", ctx);
	(void)reg;
	(void)marker;
}

static void run_spl(unsigned int reg, unsigned int marker, int emmc, int mread, int idw, int mw)
{
	enum outcome got, want;
	enum wv_reason reason = WV_REASON_NONE;
	unsigned int id_want = ID_VALID, marker_want = marker, reg_want = reg;
	int marker_seen = emmc && mread;
	int set = marker_seen && (marker == WV_MARKER_TRIAL || marker == WV_MARKER_TRY);
	unsigned int tries = (reg & WV_OS_REG7_MAGIC_MASK) == WV_OS_REG7_TRIES ? reg & 0xff : 0;
	char ctx[160];
	volatile int r;

	snprintf(ctx, sizeof(ctx), "spl_board_init os_reg7=%08x marker=%08x emmc=%d read=%d id_write=%d marker_write=%d",
		 reg, marker, emmc, mread, idw, mw);
	reset_sim(reg, marker, emmc, mread, idw, mw);
	r = setjmp(out);
	if (r == 0) {
		spl_board_init();
		got = BOOTS_ON;
	} else {
		got = (enum outcome)(r - 1);
	}

	want = BOOTS_ON;
	if (tries > WV_TRIES_MAX)
		reason = WV_REASON_TRIES;
	else if (marker_seen && marker == WV_MARKER_TRY)
		reason = WV_REASON_MARKER;

	if (reason != WV_REASON_NONE) {
		if (!emmc || !idw) {
			want = reason == WV_REASON_TRIES ? DOWNLOAD : BOOTS_ON;
		} else {
			id_want = 0;
			if (set && mw)
				marker_want = 0;
			reg_want = WV_OS_REG7_GUARD | reason;
			want = GUARD_WAIT;
		}
	} else if (marker_seen && marker == WV_MARKER_TRIAL && mw) {
		marker_want = WV_MARKER_TRY;
	}

	expect(got, want, reg, marker, id_want, marker_want, reg_want, ctx);
	check(glb_rst_con == WV_GLB_RST_CON_WDT_SND, "CRU_GLB_RST_CON", ctx);
	check(wdt_restarts >= 1, "watchdog restart", ctx);
	check(got != BOOTS_ON || ops_since_kick == 0, "eMMC access between the last watchdog restart and the FIT load", ctx);
	check(id_writes <= 1, "sector 64 written more than once", ctx);
	check(emmc || (id_writes == 0 && marker_writes == 0), "write without eMMC", ctx);
	check(reason != WV_REASON_NONE || id_writes == 0, "sector 64 written without guard", ctx);
}

static void run_failed(unsigned int reg, unsigned int marker, int emmc, int mread, int idw, int mw)
{
	enum outcome got, want;
	unsigned int id_want = ID_VALID, marker_want = marker, reg_want = reg;
	int set = emmc && mread && (marker == WV_MARKER_TRIAL || marker == WV_MARKER_TRY);
	char ctx[160];
	volatile int r;

	snprintf(ctx, sizeof(ctx), "board_spl_boot_failed os_reg7=%08x marker=%08x emmc=%d read=%d id_write=%d marker_write=%d",
		 reg, marker, emmc, mread, idw, mw);
	reset_sim(reg, marker, emmc, mread, idw, mw);
	r = setjmp(out);
	if (r == 0) {
		board_spl_boot_failed();
		got = BOOTS_ON;
	} else {
		got = (enum outcome)(r - 1);
	}

	want = BOOTS_ON;
	if (emmc && idw) {
		id_want = 0;
		if (set && mw)
			marker_want = 0;
		reg_want = WV_OS_REG7_GUARD | WV_REASON_LOAD;
		want = GUARD_WAIT;
	}
	expect(got, want, reg, marker, id_want, marker_want, reg_want, ctx);
	check(got != BOOTS_ON || ops_since_kick == 0, "eMMC access between the last watchdog restart and the return to download mode", ctx);
}

int main(void)
{
	static const unsigned int regs[] = {
		0x00000000, 0x57565400, 0x57565401, 0x57565402, 0x57565403, 0x57565404,
		0x57565405, 0x575654ff, 0x57564701, 0x12345604, 0xffffffff,
	};
	static const unsigned int markers[] = {
		0x00000000, WV_MARKER_TRIAL, WV_MARKER_TRY, 0x59525456, 0xffffffff,
	};
	unsigned int i, j, k;

	for (i = 0; i < sizeof(regs) / sizeof(regs[0]); i++)
		for (j = 0; j < sizeof(markers) / sizeof(markers[0]); j++)
			for (k = 0; k < 16; k++) {
				run_spl(regs[i], markers[j], k & 1, !!(k & 2), !!(k & 4), !!(k & 8));
				run_failed(regs[i], markers[j], k & 1, !!(k & 2), !!(k & 4), !!(k & 8));
			}

	printf("%d spl_guard checks, %d failures\n", checks, failures);

	return failures != 0;
}
EOF

"$cc" -std=c99 -Wall -Wextra -Werror -I"$tmp/include" -I"$src" -o "$tmp/spl" \
	"$tmp/spl.c" "$src/spl_guard.c" "$src/boot_guard.c"
"$tmp/spl"
