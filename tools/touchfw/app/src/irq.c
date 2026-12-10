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
        "    ldr r0, =0x40000202\n"
        "    ldrh r1, [r0]\n"
        "    strh r1, [r0]\n"
        "    ldr r1, =0x20000aa0\n"
        "    mrs r2, ipsr\n"
        "    ldrb r2, [r1]\n"
        "    cmp r2, #0xff\n"
        "    beq 1f\n"
        "    adds r2, r2, #1\n"
        "    cmp r2, #0x17\n"
        "    strb r2, [r1]\n"
        "    bhi 1f\n"
        "    movs r3, #0\n"
        "    strh r3, [r0, #2]\n"
        "1:  bx lr\n"
        "    .ltorg\n");
}

__asm(".pushsection .text.irq3_afe, \"ax\", %progbits\n"
      "    .balign 8\n"
      "    .short 0\n"
      "    .thumb\n"
      "    .globl irq3_afe\n"
      "    .thumb_func\n"
      "    .type irq3_afe, %function\n"
      "irq3_afe:\n"
      "    push {r7, lr}\n"
      "    movs r2, #0x80\n"
      "    ldr r0, =0x40001084\n"
      "    ldrh r1, [r0]\n"
      "    orrs r2, r1\n"
      "    strh r2, [r0]\n"
      "    nop\n"
      "    bl rom_irq3_line_done\n"
      "    pop {r7, pc}\n"
      "    .size irq3_afe, . - irq3_afe\n"
      "    .ltorg\n"
      "    .popsection\n");
#endif

void irq2_gpio(void)
{
    uint8_t mask = cfg_u8(CFG_WAKE_MASK);
    GPIO_WAKE_ARM &= (uint8_t)~mask;
    GPIO_WAKE_CLEAR = mask;
    TICK = 1;
}
