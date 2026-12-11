#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

void hardfault_handler(void)
{
    SCB_AIRCR = AIRCR_SYSRESETREQ;
    for (;;) {
    }
}

void irq_spin(void)
{
    for (;;) {
    }
}

#ifdef HOST_TEST
void irq1_tick(void)
{
    TIMER_STATUS = TIMER_STATUS;
    uint8_t tick = TICK;
    if (tick != 0xff) {
        tick++;
        TICK = tick;
    }
    if (tick < TICK_WATCHDOG_STOP)
        WATCHDOG_FEED = 0;
}

void irq3_afe(void)
{
    AFE_IRQ_STATUS |= AFE_IRQ_ACK;
    rom_irq3_line_done();
}
#else
__attribute__((naked)) void irq1_tick(void)
{
    __asm volatile(
        "    movs r3, #0\n"
        "    ldr r0, =0x40000202\n"
        "    ldrh r1, [r0]\n"
        "    ldr r2, =0x20000aa0\n"
        "    strh r1, [r0]\n"
        "    ldrb r1, [r2]\n"
        "    adds r1, r1, #1\n"
        "    cmp r1, #0xff\n"
        "    bhi 1f\n"
        "    strb r1, [r2]\n"
        "    cmp r1, #0x17\n"
        "    ldr r2, [sp]\n"
        "    bhi 1f\n"
        "    ldr r2, [sp]\n"
        "    strh r3, [r0, #2]\n"
        "1:  bx lr\n"
        "    .ltorg\n");
}

__asm(".pushsection .text.irq3_afe, \"ax\", %progbits\n"
      "    .balign 8\n"
      "    .thumb\n"
      "    .globl irq3_afe\n"
      "    .thumb_func\n"
      "    .type irq3_afe, %function\n"
      "irq3_afe:\n"
      "    mov r0, r8\n"
      "    ldrh r1, [r0]\n"
      "    movs r2, #0x80\n"
      "    orrs r1, r2\n"
      "    strh r1, [r0]\n"
      "    ldr r3, [sp, #24]\n"
      "    add r3, r10\n"
      "    cmp r3, #10\n"
      "    bls 1f\n"
      "    adds r3, r3, #2\n"
      "    cmp r3, #0x24\n"
      "    bhi 1f\n"
      "    movs r2, #0x50\n"
      "    add r1, sp, #24\n"
      "    strb r2, [r1]\n"
      "1:  bx r9\n"
      "    .size irq3_afe, . - irq3_afe\n"
      "    .popsection\n");
#endif

void irq2_gpio(void)
{
    uint8_t mask = cfg_u8(CFG_WAKE_MASK);
    GPIO_WAKE_ARM &= (uint8_t)~mask;
    GPIO_WAKE_CLEAR = mask;
    TICK = 1;
}
