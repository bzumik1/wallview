#include <stdint.h>

#define R8(a) (*(volatile uint8_t *)(a))
#define R16(a) (*(volatile uint16_t *)(a))
#define R32(a) (*(volatile uint32_t *)(a))

#define MODE R32(0x20000400)
#define BOOTS R32(0x20000404)
#define RES ((volatile uint32_t *)0x20000300)
#define LOGN R32(0x2000037C)
#define LOG ((volatile uint8_t *)0x20000380)
#define WINDOW ((volatile uint8_t *)0x20000500)
#define I2C_INDEX R32(0x20000600)
#define I2C_COUNT R32(0x20000604)

#define ISER R32(0xE000E100)
#define ISPR R32(0xE000E200)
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

static void log_event(uint8_t e)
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

static void hardfault(void)
{
    RES[3] = 0xFA17;
    RES[4] = RES[4] + 1;
    for (;;) {
    }
}

static void irq1_timer(void)
{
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
    uint32_t st = I2C_STAT & 0xCF;
    uint32_t d = I2C_DATA & 0xFF;
    if (st == 9) {
        I2C_COUNT = 0;
        if (d & 1) {
            I2C_DATA = WINDOW[I2C_INDEX & 15];
            I2C_INDEX = I2C_INDEX + 1;
            I2C_STAT = 0x14;
        } else {
            I2C_STAT = 0x10;
        }
    } else if (st == 1) {
        if (I2C_COUNT == 0) {
            I2C_INDEX = d;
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
        I2C_DATA = WINDOW[I2C_INDEX & 15];
        I2C_INDEX = I2C_INDEX + 1;
        I2C_STAT = 0x14;
    } else {
        I2C_STAT = 0;
    }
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
    GPIO = INT_BIT;
    I2C_OWN = 0x80 | 0x5A;
    I2C_CTRL = 0x80;
    IPR1 = 0x40u;
    ISER = 1u << 4;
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

static void (*const modes[])(void) = {
    0, mode_exceptions, mode_timer, mode_reset, mode_watchdog, mode_unaligned, mode_thumb2, mode_afe, mode_i2c,
    mode_cycles, mode_deep_sleep,
};

static void reset_handler(void)
{
    GPIO = INT_BIT;
    uint32_t mode = MODE;
    if (mode > 0 && mode < sizeof(modes) / sizeof(modes[0])) {
        modes[mode]();
    }
    for (;;) {
        wait_irq();
    }
}

__attribute__((section(".vectors"), used)) void (*const vectors[21])(void) = {
    (void (*)(void))0x20000800, reset_handler, 0, hardfault,
    0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0,
    irq_unused, irq1_timer, irq2_wake, irq3_afe, irq4_i2c,
};
