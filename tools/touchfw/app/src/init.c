#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"
#include "startup.h"

typedef void (*handler_t)(void);

__attribute__((section(".vectors"), used)) const handler_t vectors[21] = {
    [0] = (handler_t)STACK_TOP,
    [1] = reset_handler,
    [3] = hardfault_handler,
    [16] = irq_spin,
    [17] = irq1_tick,
    [18] = irq2_gpio,
    [19] = irq3_afe,
    [20] = irq4_i2c,
};

__attribute__((naked)) void reset_handler(void)
{
    __asm volatile(
        "    ldr r0, =0x20000af0\n"
        "    mov sp, r0\n"
        "    movs r0, #0\n"
        "    movs r1, #0\n"
        "    movs r2, #0\n"
        "    movs r3, #0\n"
        "    movs r4, #0\n"
        "    movs r5, #0\n"
        "    ldr r6, =0x20000010\n"
        "    mov lr, r6\n"
        "    movs r6, #0\n"
        "    ldr r7, =cfg\n"
        "    push {r0-r7, lr}\n"
        "    ldr r3, =cb_div\n"
        "    ldr r4, =cb_mod\n"
        "    ldr r5, =cb_edge\n"
        "    ldr r6, =cb_row\n"
        "    ldr r7, =cb_afe_loader\n"
        "    movs r2, #1\n"
        "    mov lr, r2\n"
        "    movs r2, #0\n"
        "    push {r0-r7, lr}\n"
        "    ldr r2, =cfg + 0x232\n"
        "    ldr r3, =cfg + 0x244\n"
        "    ldr r4, =cfg + 0x320\n"
        "    ldr r5, =cfg + 0x200\n"
        "    ldr r6, =cfg + 0x220\n"
        "    movs r7, #1\n"
        "    mov lr, r0\n"
        "    push {r0-r7, lr}\n"
        "    movs r4, #0\n"
        "    movs r5, #0\n"
        "    movs r6, #0\n"
        "    movs r7, #0\n"
        "    ldr r2, =0x40001036\n"
        "    movs r3, #0xf0\n"
        "    strb r3, [r2]\n"
        "    movs r2, #0\n"
        "    movs r3, #0\n"
        "    push {r0-r7, lr}\n"
        "    push {r0-r7, lr}\n"
        "    ldr r0, =0x01000000 + (" STARTUP_STR(STARTUP_DETECT_THR) " << 16)\n"
        "    movs r1, #" STARTUP_STR(STARTUP_TICK_PERIOD) "\n"
        "    lsls r1, r1, #16\n"
        "    push {r0-r7, lr}\n"
        "    movs r0, #0\n"
        "    movs r1, #0\n"
        "    push {r0-r7, lr}\n"
        "    movs r1, #0x0f\n"
        "    lsls r1, r1, #16\n"
        "    mov lr, r1\n"
        "    movs r1, #0\n"
        "    .rept " STARTUP_STR(STARTUP_SLOTS) "\n"
        "    push {r0-r7, lr}\n"
        "    .endr\n"
        "    mvns r6, r0\n"
        "    mov r7, r6\n"
        "    lsls r5, r6, #16\n"
        "    lsrs r1, r6, #16\n"
        "    mov lr, r1\n"
        "    movs r1, #0\n"
        "    push {r0-r7, lr}\n"
        "    movs r5, #0\n"
        "    movs r6, #0\n"
        "    movs r7, #0\n"
        "    mov lr, r0\n"
        "    .rept 39\n"
        "    push {r0-r7, lr}\n"
        "    .endr\n"
        "    push {r0-r2}\n"
        "    bl app_init\n"
        "    bl mode_loop\n"
        "    .ltorg\n");
}

__attribute__((naked, noinline)) static void ram_image_app(void)
{
    __asm volatile(
        "    ldr r0, =0x20000000\n"
        "    movs r1, #0\n"
        "    movs r2, #0\n"
        "    movs r3, #125\n"
        "    lsls r3, r3, #3\n"
        "    stmia r0!, {r1, r2, r3}\n"
        "    movs r3, #0\n"
        "    .rept 6\n"
        "    stmia r0!, {r1, r2, r3}\n"
        "    .endr\n"
        "    ldr r1, =0x00020300\n"
        "    movs r3, #0xa8\n"
        "    stmia r0!, {r1, r2, r3}\n"
        "    movs r1, #0\n"
        "    movs r3, #0\n"
        "    stmia r0!, {r1, r2, r3}\n"
        "    stmia r0!, {r1}\n"
        "    bx lr\n"
        "    .ltorg\n");
}

static void int_pin_init(void)
{
    uint8_t mask = (uint8_t)(1u << cfg_u8(CFG_INT_PIN));

    GPIO_PORT(2) &= (uint8_t)~mask;
    GPIO_PORT(1) &= (uint8_t)~mask;
    INT_PORT |= mask;
    GPIO_PORT(4) |= mask;
    GPIO_PORT(5) &= (uint8_t)~mask;
    GPIO_PORT(3) |= mask;
}

static void i2c_vars_init(void)
{
    REPORT_SENT = 0;
    RECAL_MARK = 0;
    PROX_HOLD = 0;
    FRAME_COUNTER2 = 0;
    HALT_FLAG = 0;
    REPORT[REPORT_PROXIMITY] = 0;
}

void app_init(void)
{
    rom_timer_load(60);
    rom_i2c_init();
    rom_clock_afe_init();
    int_pin_init();
    ram_image_app();
    rom_nvic_init();
    i2c_vars_init();
}
