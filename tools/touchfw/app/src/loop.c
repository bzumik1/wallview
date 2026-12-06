#include "app.h"
#include "ram.h"
#include "rom.h"

static void publish_counter2(uint32_t count)
{
    volatile uint8_t *bytes = &REPORT[REPORT_COUNTER2];
    bytes[0] = (uint8_t)count;
    bytes[1] = (uint8_t)(count >> 8);
    bytes[2] = (uint8_t)(count >> 16);
    bytes[3] = (uint8_t)(count >> 24);
}

static void frame_wait(void)
{
    while (TICK == 0)
        wait_for_interrupt();
    uint32_t count = FRAME_COUNTER2 + 1;
    FRAME_COUNTER2 = count;
    publish_counter2(count);
    if (HALT_FLAG != 0) {
        for (;;)
            wait_for_interrupt();
    }
}

void frame_loop(void)
{
    FLAGS |= FLAG_RECAL;
    for (;;) {
        rom_frame_start();
        FRAME_COUNTER = FRAME_COUNTER + 1;
        if (HALT_FLAG != 0)
            TICK = TICK_WATCHDOG_STOP;
        frame_wait();
    }
}
