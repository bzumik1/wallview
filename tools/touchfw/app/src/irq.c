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

void irq1_tick(void)
{
    TIMER_STATUS = TIMER_STATUS;
    PAD_CYCLES(4);
    uint8_t tick = TICK;
    if (tick != 0xff) {
        tick++;
        TICK = tick;
    }
    if (tick < TICK_WATCHDOG_STOP)
        WATCHDOG_FEED = 0;
}

void irq2_gpio(void)
{
    uint8_t mask = cfg_u8(CFG_WAKE_MASK);
    GPIO_WAKE_ARM &= (uint8_t)~mask;
    GPIO_WAKE_CLEAR = mask;
    TICK = 1;
}

void irq3_afe(void)
{
    AFE_IRQ_STATUS |= AFE_IRQ_ACK;
    PAD_NOPS(1);
    rom_irq3_line_done();
}

#ifdef HOST_TEST
void irq4_i2c(void)
{
    if (FLAGS & FLAG_I2C_POLLED) {
        FLAGS |= FLAG_I2C_EVENT;
        I2C_CONTROL &= (uint16_t)~I2C_CONTROL_IRQ_ENABLE;
        return;
    }
    i2c_slave();
}
#else
__attribute__((naked)) void irq4_i2c(void)
{
    __asm volatile(
        "    push {r7, lr}\n"
        "    ldr r0, =0x20000ab0\n"
        "    ldrb r1, [r0]\n"
        "    lsls r1, r1, #25\n"
        "    bpl 1f\n"
        "    nop\n"
        "    ldrb r1, [r0]\n"
        "    movs r2, #0x80\n"
        "    orrs r1, r2\n"
        "    strb r1, [r0]\n"
        "    ldr r0, =0x40002002\n"
        "    ldrh r1, [r0]\n"
        "    bics r1, r2\n"
        "    strh r1, [r0]\n"
        "    pop {r7, pc}\n"
        "1:  nop\n"
        "    bl i2c_slave\n"
        "    pop {r7, pc}\n"
        "    .ltorg\n");
}
#endif
