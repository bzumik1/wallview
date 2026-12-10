#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "model.h"

#define DRAM_TOP	0xff000000UL
#define CELLS		4096
#define REGS		4096

#define PMUGRF		0xff010000UL
#define CRU		0xff2b0000UL
#define PCTL		0xff600000UL
#define PHY		0xff2a0000UL
#define MSCH		0xff530000UL
#define DDRGRF		0xff630000UL
#define GRF		0xff140000UL

struct reg {
	unsigned long addr;
	unsigned int value;
	unsigned int known;
};

static struct reg regs[REGS];
static int nregs;

static struct {
	unsigned long long key;
	unsigned int value;
} cells[CELLS];
static int ncells;

static int rate;

static const int real_col = 10;
static const int real_bank = 3;
static const int real_row = 15;

static struct reg *find(unsigned long addr)
{
	int i;

	for (i = 0; i < nregs; i++)
		if (regs[i].addr == addr)
			return &regs[i];
	if (nregs == REGS)
		abort();
	regs[nregs].addr = addr;
	return &regs[nregs++];
}

static unsigned int raw(unsigned long addr)
{
	return find(addr)->value;
}

static int field(unsigned int map, int shift, unsigned int off)
{
	unsigned int v = map >> shift & 0x1f;

	return v == off || (off == 0xf && v == 0x1f) ? -1 : (int)v;
}

static int mapped(unsigned long hif, int base, int pos)
{
	return pos < 0 ? 0 : (int)(hif >> (base + pos) & 1);
}

static unsigned int *cell(unsigned long addr)
{
	unsigned int lanes = raw(PHY) >> 4 & 0xf;
	int bw = lanes == 0xf ? 2 : lanes == 0x3 ? 1 : 0;
	unsigned long hif = addr >> 2, chif = addr >> bw;
	unsigned int map0 = raw(PCTL + 0x200), map1 = raw(PCTL + 0x204);
	unsigned int map2 = raw(PCTL + 0x208), map3 = raw(PCTL + 0x20c);
	unsigned int map4 = raw(PCTL + 0x210), map5 = raw(PCTL + 0x214);
	unsigned int map6 = raw(PCTL + 0x218), map7 = raw(PCTL + 0x21c);
	unsigned long long key;
	unsigned long col = chif & 3, row = 0, bank = 0, cs = 0;
	int i, p;

	for (i = 0; i < 4; i++)
		col |= (unsigned long)mapped(chif, 2 + i, field(map2, 8 * i, 0xf)) << (2 + i);
	for (i = 0; i < 4; i++)
		col |= (unsigned long)mapped(chif, 6 + i, field(map3, 8 * i, 0xf)) << (6 + i);
	for (i = 0; i < 2; i++)
		col |= (unsigned long)mapped(chif, 10 + i, field(map4, 8 * i, 0xf)) << (10 + i);
	for (i = 0; i < 3; i++)
		bank |= (unsigned long)mapped(hif, 2 + i, map1 >> (8 * i) & 0x3f) << i;
	for (i = 0; i < 18; i++) {
		if (i < 2)
			p = map5 >> (8 * i) & 0xf;
		else if (i < 11)
			p = map5 >> 16 & 0xf;
		else if (i == 11)
			p = map5 >> 24 & 0xf;
		else if (i < 16)
			p = map6 >> (8 * (i - 12)) & 0xf;
		else
			p = map7 >> (8 * (i - 16)) & 0xf;
		row |= (unsigned long)mapped(hif, 6 + i, p == 0xf ? -1 : p) << i;
	}
	if ((map0 & 0x1f) != 0x1f)
		cs = mapped(hif, 6, map0 & 0x1f);
	col &= (1UL << real_col) - 1;
	bank &= (1UL << real_bank) - 1;
	row &= (1UL << real_row) - 1;
	key = ((unsigned long long)cs << 60) | ((unsigned long long)row << 32) | bank << 24 | col << 4 | (addr & ((1UL << bw) - 1));

	for (i = 0; i < ncells; i++)
		if (cells[i].key == key)
			return &cells[i].value;
	if (ncells == CELLS)
		abort();
	cells[ncells].key = key;
	cells[ncells].value = 0xdeadbeef;
	return &cells[ncells++].value;
}

unsigned int model_readl(unsigned long addr)
{
	if (addr < DRAM_TOP) {
		return *cell(addr);
	}
	if (addr == PCTL + 0x004)
		return 1;
	if (addr == PCTL + 0x010)
		return raw(addr) & ~(1u << 31);
	if (addr == PCTL + 0x018)
		return 0;
	if (addr == PHY + 0xff * 4)
		return raw(PHY) >> 4 & 0xf;
	if (addr >= PHY + 0xfb * 4 && addr <= PHY + 0xfe * 4)
		return 0x34;
	if (addr == CRU + 0x24)
		return raw(addr) | 1u << 10;
	return raw(addr);
}

void model_writel(unsigned int value, unsigned long addr)
{
	struct reg *r;

	if (addr < DRAM_TOP) {
		*cell(addr) = value;
		return;
	}
	r = find(addr);
	r->value = value;
	r->known = 0xffffffff;
}

void model_rmw(unsigned long addr, unsigned int clear, unsigned int set)
{
	struct reg *r = find(addr);
	unsigned int known = r->known | clear | set;

	model_writel((model_readl(addr) & ~clear) | set, addr);
	r->known = known;
}

int px30_sdram_use_666(void)
{
	return rate == 666;
}

void printascii(const char *s)
{
	fprintf(stderr, "%s", s);
}

static int by_addr(const void *a, const void *b)
{
	unsigned long x = ((const struct reg *)a)->addr, y = ((const struct reg *)b)->addr;

	return x < y ? -1 : x > y;
}

static const char *block(unsigned long *addr)
{
	static const struct {
		unsigned long base;
		const char *name;
	} blocks[] = {
		{ PCTL, "pctl" }, { PHY, "phy" }, { MSCH, "msch" }, { DDRGRF, "ddrgrf" },
		{ PMUGRF, "pmugrf" }, { CRU, "cru" }, { GRF, "grf" },
	};
	size_t i;

	for (i = 0; i < sizeof(blocks) / sizeof(blocks[0]); i++)
		if (*addr >= blocks[i].base && *addr < blocks[i].base + 0x10000) {
			*addr -= blocks[i].base;
			return blocks[i].name;
		}
	return "other";
}

int sdram_init(void);

int main(int argc, char **argv)
{
	int i;

	if (argc != 2)
		return 2;
	rate = atoi(argv[1]);
	if (rate != 333 && rate != 666)
		return 2;
	if (sdram_init()) {
		fprintf(stderr, "sdram_init failed\n");
		return 1;
	}
	qsort(regs, nregs, sizeof(regs[0]), by_addr);
	for (i = 0; i < nregs; i++) {
		unsigned long off = regs[i].addr;
		const char *name = block(&off);

		if (regs[i].known)
			printf("%s 0x%lx 0x%08X 0x%08X\n", name, off, regs[i].value, regs[i].known);
	}
	return 0;
}
