#include <stdint.h>

#define R8(a) (*(volatile uint8_t *)(a))
#define R16(a) (*(volatile uint16_t *)(a))
#define R32(a) (*(volatile uint32_t *)(a))

#define MODE R32(0x20000400)
#define BOOTS R32(0x20000404)
#define PROBE R32(0x20000408)
#define RES ((volatile uint32_t *)0x20000300)
#define LOGN R32(0x2000037C)
#define LOG ((volatile uint8_t *)0x20000380)
#define WINDOW ((volatile uint8_t *)0x20000500)
#define I2C_INDEX R32(0x20000600)
#define I2C_COUNT R32(0x20000604)
#define I2C_FIRST R32(0x20000608)
#define I2C_VMODE R32(0x2000060C)
#define TWDT R16(0x40000204)

#define RESF ((volatile uint32_t *)0x20000340)
#define DELAYS ((volatile uint32_t *)0x20000700)
#define ISER R32(0xE000E100)
#define ICER R32(0xE000E180)
#define ISPR R32(0xE000E200)
#define ICPR R32(0xE000E280)
#define IPR0 R32(0xE000E400)
#define IPR1 R32(0xE000E404)
#define AIRCR R32(0xE000ED0C)
#define SCR R32(0xE000ED10)

#define TCTRL R16(0x40000200)
#define TSTAT R16(0x40000202)
#define TRELOAD R16(0x4000020A)
#define GPIO R8(0x40001000)
#define GPIO_WAKE R8(0x40001006)
#define DRIVE R8(0x4000103C)
#define AFECTRL R16(0x40001080)
#define AFESTAT R16(0x40001084)
#define AFELEN R16(0x40001086)
#define I2C_OWN R16(0x40002000)
#define I2C_CTRL R16(0x40002002)
#define I2C_STAT R16(0x40002004)
#define I2C_DATA R16(0x40002006)

#define DONE 0xD0E
#define INT_BIT 4
#ifndef HIDDEN
#define HIDDEN 0x100
#endif
#ifndef PULSE
#define PULSE 50
#endif
#ifndef EXTRA
#define EXTRA 0
#endif

static const volatile uint32_t extra_pulse = EXTRA;

__attribute__((noinline)) static void log_event(uint8_t e)
{
    uint32_t n = LOGN;
    if (n < 64) {
        LOG[n] = e;
        LOGN = n + 1;
    }
}

static void wait_irq(void)
{
    __asm__ volatile("wfi");
}

static void irq_unused(void)
{
    for (;;) {
    }
}

__attribute__((naked)) static void irq_return(void)
{
    __asm__ volatile("bx lr");
}

__attribute__((naked)) static void irq_frame(void)
{
    __asm__ volatile(
        "ldr r0, =0x20000400\n"
        "ldr r0, [r0]\n"
        "cmp r0, #21\n"
        "bne 1f\n"
        "ldr r0, =0xFFFFFFF9\n"
        "bx r0\n"
        "1:\n"
        "mov r0, sp\n"
        "ldr r1, =0x20000340\n"
        "str r0, [r1]\n"
        "ldr r2, [r0, #28]\n"
        "str r2, [r1, #4]\n"
        "ldr r2, [r0, #20]\n"
        "str r2, [r1, #8]\n"
        "mov r2, lr\n"
        "str r2, [r1, #12]\n"
        "movs r0, #0\n"
        "movs r3, #0\n"
        "mov r12, r3\n"
        "bx lr\n"
        ".ltorg\n");
}

static void delay(uint32_t n)
{
    if (n) {
        __asm__ volatile("1: subs %0, #1\n bne 1b" : "+l"(n) : : "cc");
    }
}

static uint8_t window_byte(void)
{
    return I2C_VMODE ? 0xA5 : WINDOW[I2C_INDEX & 15];
}

static void i2c_event(uint32_t st, uint32_t d)
{
    if (st == 9) {
        I2C_COUNT = 0;
        if (!(d & 1)) {
            I2C_VMODE = 0;
        }
        if (d & 1) {
            I2C_DATA = window_byte();
            I2C_INDEX = I2C_INDEX + 1;
            I2C_STAT = 0x14;
        } else {
            I2C_STAT = 0x10;
        }
    } else if (st == 1) {
        if (I2C_COUNT == 0) {
            I2C_INDEX = d;
            I2C_FIRST = d;
        } else if (I2C_COUNT == 1 && I2C_FIRST == 0xD2 && d == 0x08 && PROBE == 0xA5A5) {
            I2C_VMODE = 1;
            I2C_INDEX = I2C_INDEX + 1;
        } else {
            WINDOW[I2C_INDEX & 15] = (uint8_t)d;
            if ((I2C_INDEX & 15) == 0 && d == 0x55) {
                GPIO = GPIO & ~INT_BIT;
            }
            I2C_INDEX = I2C_INDEX + 1;
        }
        I2C_COUNT = I2C_COUNT + 1;
        I2C_STAT = 0x10;
    } else if (st == 5) {
        I2C_DATA = window_byte();
        I2C_INDEX = I2C_INDEX + 1;
        I2C_STAT = 0x14;
    } else {
        I2C_STAT = 0;
    }
}

static void hardfault(void)
{
    RES[3] = 0xFA17;
    RES[4] = RES[4] + 1;
    for (;;) {
    }
}

static void irq1_timer(void)
{
    if (MODE == 20) {
        log_event(0x41);
        return;
    }
    if (MODE == 23) {
        RES[1] = RES[1] + 1;
        TCTRL = TCTRL;
        uint16_t s = TSTAT;
        TSTAT = s;
        return;
    }
    if (MODE == 24) {
        uint16_t s = TSTAT;
        TSTAT = s;
        TWDT = 0;
        RES[1] = RES[1] + 1;
        return;
    }
    if (MODE == 25) {
        uint16_t s = TSTAT;
        TSTAT = s;
        RES[1] = RES[1] + 1;
        return;
    }
    if (MODE == 11) {
        uint32_t n = RES[1] + 1;
        RES[1] = n;
        if (n >= 3) {
            uint16_t s = TSTAT;
            TSTAT = s;
        }
        return;
    }
    if (MODE == 14) {
        log_event(0x41);
        if (RESF[1] == 3) {
            RESF[2] = TSTAT;
            TSTAT = 0;
            RESF[3] = TSTAT;
            TSTAT = 1;
            RESF[4] = TSTAT;
            ICER = 1u << 1;
        }
        log_event(0x51);
        return;
    }
    uint16_t s = TSTAT;
    TSTAT = s;
    RES[1] = RES[1] + 1;
    if (MODE == 1) {
        log_event(0x11);
    }
}

static void irq2_wake(void)
{
    GPIO_WAKE = 0;
    TCTRL = TCTRL & ~0x20;
    RES[5] = RES[5] + 1;
}

static void irq3_afe(void)
{
    if (MODE == 20) {
        uint32_t ipsr;
        log_event(0x43);
        ISPR = 1u << 4;
        __asm__ volatile("nop\n nop" ::: "memory");
        __asm__ volatile("mrs %0, ipsr" : "=r"(ipsr));
        RESF[12] = ipsr;
        ISPR = 1u << 1;
        __asm__ volatile("cpsid i" ::: "memory");
        return;
    }
    if (MODE == 21) {
        ISPR = 1u << 6;
        __asm__ volatile("nop\n nop" ::: "memory");
        RESF[14] = 0x77;
        return;
    }
    if (MODE == 19) {
        RESF[9] = RESF[9] + 1;
        AFESTAT = AFESTAT | 0x80;
        return;
    }
    if (MODE == 18) {
        log_event(0x33);
        return;
    }
    if (MODE == 14) {
        log_event(0x43);
        log_event(0x53);
        return;
    }
    if (MODE == 1) {
        if (RES[0] == 1) {
            __asm__ volatile("movs r0, #0\n movs r1, #0\n movs r2, #0\n movs r3, #0\n mov r12, r0" ::: "r0", "r1",
                             "r2", "r3", "r12");
            log_event(0x30);
            return;
        }
        log_event(0x13);
        ISPR = 1u << 4;
        log_event(0x23);
        return;
    }
    AFESTAT = AFESTAT | 0x80;
    uint32_t row = RES[6];
    uint32_t sum = 0;
    for (uint32_t k = 0; k < 8; k++) {
        sum += R16(0x40001042 + 4 * k);
    }
    RES[8 + row] = sum;
    RES[7] = RES[7] + 1;
}

static void irq4_i2c(void)
{
    if (MODE == 1) {
        log_event(0x14);
        if (RES[0] == 2 && RES[2] == 0) {
            RES[2] = 1;
            ISPR = 1u << 1;
        }
        log_event(0x24);
        return;
    }
    if (MODE == 14) {
        log_event(0x44);
        log_event(0x54);
        return;
    }
    if (MODE == 20) {
        log_event(0x44);
        return;
    }
    if (MODE == 16) {
        RESF[5] = RESF[5] + 1;
        return;
    }
    uint32_t st = I2C_STAT & 0xCF;
    uint32_t d = I2C_DATA & 0xFF;
    i2c_event(st, d);
}

static void mode_exceptions(void)
{
    IPR0 = 0x80u << 24;
    IPR1 = 0x40u;
    ISER = (1u << 1) | (1u << 3) | (1u << 4);
    __asm__ volatile("cpsid i");
    ISPR = (1u << 3) | (1u << 4);
    __asm__ volatile("cpsie i\n nop\n nop");
    log_event(0xAA);
    RES[0] = 2;
    ISPR = 1u << 3;
    __asm__ volatile("nop\n nop");
    log_event(0xBB);
    RES[0] = 1;
    __asm__ volatile(
        "ldr r0, =0x11111111\n"
        "ldr r1, =0x22222222\n"
        "ldr r2, =0x33333333\n"
        "ldr r3, =0x44444444\n"
        "ldr r4, =0x55555555\n"
        "mov r12, r4\n"
        "mov r6, sp\n"
        "sub sp, #4\n"
        "ldr r4, =0xE000E200\n"
        "movs r5, #8\n"
        "str r5, [r4]\n"
        "nop\n"
        "nop\n"
        "add sp, #4\n"
        "mov r7, sp\n"
        "ldr r4, =0x20000310\n"
        "str r0, [r4]\n"
        "str r1, [r4, #4]\n"
        "str r2, [r4, #8]\n"
        "str r3, [r4, #12]\n"
        "mov r5, r12\n"
        "str r5, [r4, #16]\n"
        "str r6, [r4, #20]\n"
        "str r7, [r4, #24]\n"
        "b 1f\n"
        ".ltorg\n"
        "1:\n"
        ::: "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r12", "memory");
    RES[0] = DONE;
}

static void mode_timer(void)
{
    ISER = 1u << 1;
    TRELOAD = 0x8000 | (2 << 5);
    while (RES[1] < 1) {
        wait_irq();
    }
    GPIO = 0;
    while (RES[1] < 10) {
        wait_irq();
    }
    GPIO = INT_BIT;
    RES[0] = DONE;
}

static void mode_reset(void)
{
    BOOTS = BOOTS + 1;
    if (BOOTS == 1) {
        RESF[13] = 1;
        AIRCR = 0x00000004;
        __asm__ volatile("dsb\n b 1f\n 1:" ::: "memory");
        RESF[13] = 2;
        AIRCR = 0x05FA0004;
        for (;;) {
        }
    }
    RES[0] = DONE;
}

static void mode_watchdog(void)
{
    BOOTS = BOOTS + 1;
    if (BOOTS == 1) {
        TCTRL = TCTRL | 0x20;
        ISER = 1u << 1;
        TRELOAD = 0x8000 | (1 << 5);
        for (;;) {
            wait_irq();
        }
    }
    RES[0] = DONE;
}

static void mode_unaligned(void)
{
    volatile uint32_t *p = (volatile uint32_t *)0x20000301;
    RES[2] = *p;
    RES[0] = DONE;
}

static void mode_thumb2(void)
{
    RES[2] = 0x77;
    __asm__ volatile(".short 0xf04f, 0x0001" ::: "r0");
    RES[0] = DONE;
}

static void mode_afe(void)
{
    IPR0 = 0x80u << 24;
    ISER = 1u << 3;
    DRIVE = DRIVE | 6;
    AFELEN = 339;
    for (uint32_t k = 0; k < 8; k++) {
        R16(0x40001040 + 4 * k) = (uint16_t)((k << 2) | 0xF00);
    }
    for (uint32_t row = 0; row < 4; row++) {
        uint32_t ptr = 0x40001011 + 4 * (row / 4);
        uint8_t mask = (uint8_t)(1u << (row % 4));
        R8(ptr - 1) = R8(ptr - 1) | mask;
        R8(ptr) = R8(ptr) | mask;
        RES[6] = row;
        uint32_t before = RES[7];
        AFESTAT = 8;
        AFECTRL = 0x101;
        AFECTRL = 0x103;
        while (RES[7] == before) {
            wait_irq();
        }
        R8(ptr - 1) = R8(ptr - 1) & ~mask;
        R8(ptr) = R8(ptr) & ~mask;
    }
    AFECTRL = 0;
    RES[0] = DONE;
}

static void mode_i2c(void)
{
    for (uint32_t k = 0; k < 16; k++) {
        WINDOW[k] = (uint8_t)(0xA0 + k);
    }
    if (PROBE == 0xCACA || PROBE == 0xA5A5) {
        WINDOW[4] = 0xCA;
        WINDOW[5] = 0xCA;
    }
    GPIO = INT_BIT;
    I2C_OWN = 0x80 | 0x5A;
    I2C_CTRL = 0x80;
    IPR1 = 0x40u;
    if (PROBE != 0xDEAD) {
        ISER = 1u << 4;
    }
    RES[0] = DONE;
    for (;;) {
        wait_irq();
    }
}

static void mode_cycles(void)
{
    __asm__ volatile(
        "ldr r4, =0x40001000\n"
        "movs r5, #0\n"
        "strb r5, [r4]\n"
        "movs r0, #100\n"
        "1:\n"
        "subs r0, #1\n"
        "bne 1b\n"
        "movs r5, #4\n"
        "strb r5, [r4]\n"
        "b 2f\n"
        ".ltorg\n"
        "2:\n"
        ::: "r0", "r4", "r5", "memory");
    RES[0] = DONE;
}

static void mode_deep_sleep(void)
{
    I2C_OWN = 0x80 | 0x5A;
    I2C_CTRL = 0;
    GPIO_WAKE = 1;
    ISER = (1u << 1) | (1u << 2);
    TCTRL = TCTRL | 0x20;
    TRELOAD = 0x8000 | (1 << 5);
    SCR = 4;
    wait_irq();
    SCR = 0;
    RES[0] = DONE;
    for (;;) {
        wait_irq();
    }
}

static void mode_level_irq(void)
{
    ISER = 1u << 1;
    TRELOAD = 0x8000 | (20 << 5);
    while (RES[1] < 1) {
        wait_irq();
    }
    RES[0] = DONE;
    for (;;) {
        wait_irq();
    }
}

static void mode_code_store(void)
{
    R32(0x00001000) = 0x12345678;
    RES[2] = R32(0x00001000);
    RES[0] = DONE;
}

static void mode_frame(void)
{
    IPR1 = 0x40u << 16;
    ISER = 1u << 6;
    __asm__ volatile(
        "ldr r4, =0x20000340\n"
        "mov r6, sp\n"
        "mov r0, sp\n"
        "movs r1, #7\n"
        "bics r0, r1\n"
        "subs r0, #4\n"
        "mov sp, r0\n"
        "str r0, [r4, #28]\n"
        "mov r5, lr\n"
        "ldr r0, =0x13579bdf\n"
        "mov lr, r0\n"
        "ldr r1, =0xE000E200\n"
        "movs r2, #64\n"
        "ldr r0, =0xF0000000\n"
        "msr apsr, r0\n"
        "str r2, [r1]\n"
        "nop\n"
        "mrs r0, apsr\n"
        "mov r3, lr\n"
        "mov r2, sp\n"
        "str r0, [r4, #16]\n"
        "str r3, [r4, #20]\n"
        "str r2, [r4, #24]\n"
        "mov lr, r5\n"
        "mov sp, r6\n"
        "b 1f\n"
        ".ltorg\n"
        "1:\n"
        ::: "r0", "r1", "r2", "r3", "r4", "r5", "r6", "memory", "cc");
    RES[0] = DONE;
}

static void mode_priority(void)
{
    IPR0 = (0x40u << 8) | (0x40u << 24);
#ifdef SWAP_PRIO
    IPR1 = 0;
#else
    IPR1 = 0x40u;
#endif
    ISER = (1u << 1) | (1u << 3) | (1u << 4);
    RESF[1] = 1;
    __asm__ volatile("cpsid i" ::: "memory");
    ISPR = (1u << 4) | (1u << 3) | (1u << 1);
    __asm__ volatile("cpsie i\n nop\n nop" ::: "memory");
    log_event(0xA1);
    RESF[1] = 2;
    __asm__ volatile("cpsid i" ::: "memory");
    ISPR = 1u << 3;
    __asm__ volatile("nop\n nop" ::: "memory");
    log_event(0x60);
    __asm__ volatile("cpsie i\n nop\n nop" ::: "memory");
    log_event(0xA2);
#ifndef NO_TIMER_PHASE
    RESF[1] = 3;
    __asm__ volatile("cpsid i" ::: "memory");
    TRELOAD = 0x8000 | (1 << 5);
    wait_irq();
    log_event(0x61);
    __asm__ volatile("cpsie i\n nop\n nop" ::: "memory");
    log_event(0xA3);
#endif
    RES[0] = DONE;
}

static void mode_cycle_classes(void)
{
    IPR0 = 0x80u;
    IPR1 = 0x80u << 8;
    ISER = (1u << 0) | (1u << 5);
    __asm__ volatile(
        "ldr r4, =0x40001000\n"
        "movs r5, #0\n"
        "movs r6, #4\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "nop\n nop\n nop\n nop\n nop\n nop\n nop\n nop\n nop\n nop\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "ldr r0, [sp]\n ldr r0, [sp]\n ldr r0, [sp]\n ldr r0, [sp]\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "push {r0, r1, r2, r3}\n"
        "pop {r0, r1, r2, r3}\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "bl 8f\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "b 1f\n"
        "1:\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "mrs r0, primask\n"
        "msr primask, r0\n"
        "dmb\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "bl 9f\n"
        "strb r6, [r4]\n"
        "ldr r0, =2f\n"
        "movs r1, #1\n"
        "orrs r0, r1\n"
        "strb r5, [r4]\n"
        "mov pc, r0\n"
        "2:\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "cmp r0, r0\n"
        "bne 3f\n"
        "strb r6, [r4]\n"
        "strb r5, [r4]\n"
        "cmp r0, r0\n"
        "beq 4f\n"
        "nop\n"
        "4:\n"
        "strb r6, [r4]\n"
        "ldr r1, =0xE000E200\n"
        "movs r2, #1\n"
        "strb r5, [r4]\n"
        "str r2, [r1]\n"
        "strb r6, [r4]\n"
        "movs r2, #33\n"
        "strb r5, [r4]\n"
        "str r2, [r1]\n"
        "strb r6, [r4]\n"
        "ldr r0, =0x20000700\n"
        "strb r5, [r4]\n"
        "ldmia r0!, {r1, r2}\n"
        "strb r6, [r4]\n"
        "subs r0, #8\n"
        "strb r5, [r4]\n"
        "stmia r0!, {r1, r2}\n"
        "strb r6, [r4]\n"
        "ldr r1, =0xE000E200\n"
        "movs r2, #32\n"
        "cpsid i\n"
        "str r2, [r1]\n"
        "strb r5, [r4]\n"
        "wfi\n"
        "strb r6, [r4]\n"
        "cpsie i\n"
        "nop\n"
        "b 7f\n"
        "3:\n"
        "b 3b\n"
        "8:\n"
        "bx lr\n"
        "9:\n"
        "push {lr}\n"
        "pop {pc}\n"
        ".ltorg\n"
        "7:\n"
        ::: "r0", "r1", "r2", "r4", "r5", "r6", "lr", "memory", "cc");
    RES[0] = DONE;
}

static void mode_i2c_polled(void)
{
    for (uint32_t k = 0; k < 16; k++) {
        WINDOW[k] = (uint8_t)(0xB0 + k);
    }
    I2C_OWN = 0x80 | 0x5A;
    I2C_CTRL = 0;
    ISER = 1u << 4;
    RES[0] = DONE;
    uint32_t n = 0;
    for (;;) {
        uint32_t st;
        while ((st = (I2C_STAT & 0xCF)) == 0) {
        }
        if (n == 0) {
            I2C_CTRL = 0;
        }
        delay(DELAYS[n & 15]);
        i2c_event(st, I2C_DATA & 0xFF);
        n++;
    }
}

static void mode_frames(void)
{
    ISER = 1u << 1;
    uint32_t frame = 0;
    for (;;) {
        TRELOAD = 0x8000 | (2 << 5);
        RESF[8] = HIDDEN + frame;
        GPIO = 0;
        delay(PULSE);
        GPIO = INT_BIT;
        if (extra_pulse && frame == 5) {
            GPIO = 0;
            delay(10);
            GPIO = INT_BIT;
        }
        frame++;
        RES[2] = frame;
        uint32_t ticks = RES[1];
        while (RES[1] == ticks) {
            wait_irq();
        }
    }
}

__attribute__((noinline)) static void mode_log_race(void)
{
    IPR0 = 0x40u << 24;
    ISER = 1u << 3;
    for (uint32_t k = 0; k < 4; k++) {
        log_event((uint8_t)(0x70 + k));
    }
    RES[0] = DONE;
}

static void mode_line_on_write(void)
{
    IPR0 = 0x40u << 24;
    ISER = 1u << 3;
    DRIVE = DRIVE | 6;
    AFELEN = 339;
    R8(0x40001010) = 1;
    R8(0x40001011) = 1;
    AFESTAT = 8;
    AFECTRL = 0x001;
    AFECTRL = 0x003;
    while (!(AFESTAT & 0x80)) {
    }
    RESF[10] = RESF[9];
    AFECTRL = 0x100;
    __asm__ volatile("nop" ::: "memory");
    RESF[11] = RESF[9];
    RES[0] = DONE;
}

static void mode_nested(void)
{
    IPR0 = (0x80u << 8) | (0x80u << 24);
    IPR1 = 0x40u;
    ISER = (1u << 1) | (1u << 3) | (1u << 4);
    __asm__ volatile("cpsid i" ::: "memory");
    ISPR = 1u << 3;
    ICPR = 1u << 3;
    __asm__ volatile("cpsie i\n nop\n nop" ::: "memory");
    log_event(0x6C);
    ISPR = 1u << 3;
    __asm__ volatile("nop\n nop" ::: "memory");
    log_event(0x70);
    __asm__ volatile("cpsie i\n nop\n nop" ::: "memory");
    log_event(0x71);
    RES[0] = DONE;
}

static void mode_bad_return(void)
{
    IPR0 = 0x80u << 24;
    IPR1 = 0x40u << 16;
    ISER = (1u << 3) | (1u << 6);
    ISPR = 1u << 3;
    __asm__ volatile("nop\n nop" ::: "memory");
    RES[0] = DONE;
}

static void mode_level_active(void)
{
    ISER = 1u << 1;
    TRELOAD = 0x8000 | (20 << 5);
    while (RES[1] < 1) {
        wait_irq();
    }
    RES[0] = DONE;
    for (;;) {
        wait_irq();
    }
}

static void mode_feed(void)
{
    TCTRL = TCTRL | 0x20;
    ISER = 1u << 1;
    TRELOAD = 0x8000 | (1 << 5);
    while (RES[1] < 20) {
        wait_irq();
    }
    RES[0] = DONE;
    for (;;) {
        wait_irq();
    }
}

static void mode_reload_spin(void)
{
    ISER = 1u << 1;
    for (uint32_t k = 0; k < 40; k++) {
        TRELOAD = 0x8000 | (1 << 5);
        delay(3000);
    }
    RES[0] = DONE;
}

static void mode_start_without_enable(void)
{
    DRIVE = DRIVE | 6;
    AFELEN = 339;
    AFESTAT = 8;
    AFECTRL = 0x102;
    delay(20000);
    RESF[15] = AFESTAT;
    RES[0] = DONE;
}

static void (*const modes[])(void) = {
    0, mode_exceptions, mode_timer, mode_reset, mode_watchdog, mode_unaligned, mode_thumb2, mode_afe, mode_i2c,
    mode_cycles, mode_deep_sleep, mode_level_irq, mode_code_store, mode_frame, mode_priority, mode_cycle_classes,
    mode_i2c_polled, mode_frames, mode_log_race, mode_line_on_write, mode_nested, mode_bad_return, 0,
    mode_level_active, mode_feed, mode_reload_spin, mode_start_without_enable,
};

static void reset_handler(void)
{
    GPIO_WAKE = 0;
    GPIO = INT_BIT;
#ifdef FIXED_MODE
    MODE = FIXED_MODE;
#endif
    uint32_t mode = MODE;
    if (mode > 0 && mode < sizeof(modes) / sizeof(modes[0])) {
        modes[mode]();
    }
    for (;;) {
        wait_irq();
    }
}

__attribute__((section(".vectors"), used)) void (*const vectors[23])(void) = {
    (void (*)(void))0x20000800, reset_handler, 0, hardfault,
    0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0,
    irq_return, irq1_timer, irq2_wake, irq3_afe, irq4_i2c, irq_return, irq_frame,
};
