#ifndef HW_H
#define HW_H

#include <stdint.h>

#ifdef HOST_TEST
volatile uint8_t *host_address(uint32_t address);
#define MEM8(a) (*(volatile uint8_t *)host_address(a))
#define MEM16(a) (*(volatile uint16_t *)(volatile void *)host_address(a))
#define MEM32(a) (*(volatile uint32_t *)(volatile void *)host_address(a))
#define MEMBYTES(a) (host_address(a))
#else
#define MEM8(a) (*(volatile uint8_t *)(uintptr_t)(a))
#define MEM16(a) (*(volatile uint16_t *)(uintptr_t)(a))
#define MEM32(a) (*(volatile uint32_t *)(uintptr_t)(a))
#define MEMBYTES(a) ((volatile uint8_t *)(uintptr_t)(a))
#endif

#define SYSTEM_CONTROL MEM32(0x40000000)
#define TIMER_STATUS MEM16(0x40000202)
#define WATCHDOG_FEED MEM16(0x40000204)
#define GPIO_PORT(n) MEM8(0x40001000 + (n))
#define INT_PORT GPIO_PORT(0)
#define GPIO_WAKE_ARM GPIO_PORT(6)
#define GPIO_WAKE_CLEAR GPIO_PORT(9)
#define AFE_REG_1036 MEM8(0x40001036)
#define ANALOG_POWER_DOWN MEM8(0x40001038)
#define AFE_GAIN MEM16(0x4000106e)
#define AFE_MODE MEM16(0x40001082)
#define AFE_IRQ_STATUS MEM16(0x40001084)
#define AFE_CONVERSION_TIME MEM16(0x40001086)
#define AFE_REG_1088 MEM16(0x40001088)
#define AFE_REG_108A MEM16(0x4000108a)
#define I2C_CONTROL MEM16(0x40002002)
#define I2C_EVENT MEM16(0x40002004)
#define I2C_DATA MEM16(0x40002006)
#define SCB_AIRCR MEM32(0xE000ED0C)

#define AIRCR_SYSRESETREQ 0x05fa0004u
#define SYSTEM_CONTROL_SLEEP 0x08u
#define WAKE_GPIO_BIT 0u
#define I2C_CONTROL_IRQ_ENABLE 0x80u
#define AFE_IRQ_ACK 0x80u
#define AFE_MODE_PLAIN 0x102u
#define AFE_MODE_9C 0x122u

#ifndef HOST_TEST
static inline void wait_for_interrupt(void)
{
    __asm volatile("wfi" ::: "memory");
}

__asm(".macro pad_cycles reg, cycles\n"
      ".if \\cycles > 1019\n"
      "    pad_cycles \\reg, 1019\n"
      "    pad_cycles \\reg, (\\cycles - 1019)\n"
      ".elseif \\cycles >= 7\n"
      "    movs \\reg, #((\\cycles + 1) / 4)\n"
      "1001: subs \\reg, #1\n"
      "    bne 1001b\n"
      "    .rept \\cycles + 1 - ((\\cycles + 1) / 4) * 4\n"
      "    nop\n"
      "    .endr\n"
      ".else\n"
      "    .rept \\cycles\n"
      "    nop\n"
      "    .endr\n"
      ".endif\n"
      ".endm\n");

__asm(".macro pad_wait_straight reg, cycles\n"
      "    .rept (\\cycles) / 2\n"
      "    ldr \\reg, [sp]\n"
      "    .endr\n"
      "    .rept (\\cycles) % 2\n"
      "    nop\n"
      "    .endr\n"
      ".endm\n"
      ".macro pad_free reg, cycles\n"
      ".if \\cycles < 16\n"
      "    pad_wait_straight \\reg, (\\cycles)\n"
      ".else\n"
      "    pad_cycles \\reg, (\\cycles)\n"
      ".endif\n"
      ".endm\n"
      ".macro pad_wait reg, tmp, cycles, loads, nops\n"
      ".ifc \\reg, \\tmp\n"
      "    .error \"pad_wait: reg and tmp must differ\"\n"
      ".endif\n"
      ".if ((\\cycles) + 1) / (2 * (\\loads) + (\\nops) + 4) > 255\n"
      "    .error \"pad_wait: too many cycles for one loop\"\n"
      ".elseif ((\\cycles) + 1) / (2 * (\\loads) + (\\nops) + 4) > 0\n"
      "    movs \\reg, #(((\\cycles) + 1) / (2 * (\\loads) + (\\nops) + 4))\n"
      "1002:\n"
      "    .rept \\loads\n"
      "    ldr \\tmp, [sp]\n"
      "    .endr\n"
      "    .rept \\nops\n"
      "    nop\n"
      "    .endr\n"
      "    subs \\reg, #1\n"
      "    bne 1002b\n"
      "    pad_wait_straight \\reg, ((\\cycles) + 1 - (((\\cycles) + 1) / (2 * (\\loads) + (\\nops) + 4)) * (2 * (\\loads) + (\\nops) + 4))\n"
      ".else\n"
      "    pad_wait_straight \\reg, (\\cycles)\n"
      ".endif\n"
      ".endm\n");

#define PAD_WAIT_MIX(n, loads, nops)                                                                                  \
    do {                                                                                                              \
        uint32_t pad_count;                                                                                           \
        uint32_t pad_load;                                                                                            \
        __asm volatile("pad_wait %0, %1, %c2, %c3, %c4"                                                               \
                       : "=&l"(pad_count), "=&l"(pad_load)                                                            \
                       : "i"(n), "i"(loads), "i"(nops)                                                                \
                       : "cc");                                                                                       \
    } while (0)

#define PAD_WAIT(n) PAD_WAIT_MIX(n, 6, 8)

#define PAD_CYCLES(n)                                                                                               \
    do {                                                                                                              \
        uint32_t pad_count;                                                                                           \
        __asm volatile("pad_free %0, %c1" : "=&l"(pad_count) : "i"(n) : "cc");                                         \
    } while (0)

#define PAD_PUSH_11() __asm volatile("    push {r0-r7, lr}\n    add sp, #36\n" ::: "memory")

#define MOVS_IMM(var, n) __asm volatile("movs %0, %1" : "=l"(var) : "I"(n) : "cc")

#define PAD_NOP_LINES_1 "nop\n"
#define PAD_NOP_LINES_2 PAD_NOP_LINES_1 "nop\n"
#define PAD_NOP_LINES_3 PAD_NOP_LINES_2 "nop\n"
#define PAD_NOP_LINES_4 PAD_NOP_LINES_3 "nop\n"
#define PAD_NOP_LINES_5 PAD_NOP_LINES_4 "nop\n"
#define PAD_NOP_LINES_6 PAD_NOP_LINES_5 "nop\n"
#define PAD_NOP_LINES_7 PAD_NOP_LINES_6 "nop\n"
#define PAD_NOP_LINES_8 PAD_NOP_LINES_7 "nop\n"
#define PAD_NOP_LINES_9 PAD_NOP_LINES_8 "nop\n"
#define PAD_NOP_LINES_10 PAD_NOP_LINES_9 "nop\n"
#define PAD_NOP_LINES_11 PAD_NOP_LINES_10 "nop\n"
#define PAD_NOPS(n) __asm volatile(PAD_NOP_LINES_##n)
#else
#define PAD_CYCLES(n) ((void)0)
#define PAD_WAIT(n) ((void)0)
#define PAD_WAIT_MIX(n, loads, nops) ((void)0)
#define PAD_NOPS(n) ((void)0)
#define PAD_PUSH_11() ((void)0)
#define MOVS_IMM(var, n) ((var) = (n))
#endif

#endif
