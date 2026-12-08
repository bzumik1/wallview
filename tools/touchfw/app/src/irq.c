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
