#ifndef WV_DRAM_MODEL_H
#define WV_DRAM_MODEL_H

#include <stddef.h>
#include <stdint.h>

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
typedef uint64_t u64;
typedef int32_t s32;
typedef unsigned long ulong;
typedef unsigned int uint;
typedef u64 phys_addr_t;
typedef u64 phys_size_t;

#define ETIMEDOUT 110
#define EINVAL 22
#define __iomem
#define __weak __attribute__((weak))
#define __packed __attribute__((packed))
#define ARRAY_SIZE(x) (sizeof(x) / sizeof((x)[0]))
#define check_member(structure, member, offset) \
	_Static_assert(offsetof(struct structure, member) == (offset), #member)
#define BIT(n) (1UL << (n))
#define MHz 1000000
#define CFG_SYS_SDRAM_BASE 0
#define IS_ENABLED(option) WV_MODEL_##option
#define CONFIG_IS_ENABLED(option) 1
#define WV_MODEL_CONFIG_RAM_ROCKCHIP_DDR4 0
#define WV_MODEL_CONFIG_RAM_ROCKCHIP_LPDDR2 0
#define WV_MODEL_CONFIG_RAM_ROCKCHIP_LPDDR3 0

struct udevice;
struct ram_info {
	phys_addr_t base;
	size_t size;
};

unsigned int model_readl(unsigned long addr);
void model_writel(unsigned int value, unsigned long addr);
void model_rmw(unsigned long addr, unsigned int clear, unsigned int set);
void printascii(const char *s);

#define readl(addr) model_readl((unsigned long)(addr))
#define writel(value, addr) model_writel((unsigned int)(value), (unsigned long)(addr))
#define setbits_le32(addr, set) model_rmw((unsigned long)(addr), 0, (unsigned int)(set))
#define clrbits_le32(addr, clear) model_rmw((unsigned long)(addr), (unsigned int)(clear), 0)
#define clrsetbits_le32(addr, clear, set) \
	model_rmw((unsigned long)(addr), (unsigned int)(clear), (unsigned int)(set))
#define rk_clrsetreg(addr, clear, set) \
	writel(((clear) | (set)) << 16 | (set), addr)
#define udelay(us) ((void)(us))

#endif
