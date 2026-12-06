#include "app.h"
#include "cfg.h"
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

static int scan_skipped(void)
{
    return (cfg_u8(CFG_SECONDARY_SCAN) >> 4) != 0 && TICK_PERIOD != cfg_u8(CFG_TOUCHED_PERIOD);
}

static void scan(void)
{
    rom_noise_listen();
    PASS_MARKER = 0;
    rom_main_scan();
    raised_map_counter();
    rom_ref_minus_raw();
    noise_stat_cm();
    YOUNG_LIMIT = 1;
    int_release();
    proximity();
    rom_baseline_drift();
    rom_key_handler();
    rom_detect(noise_stat_cm);
    rom_frame_period();
    tracker();
    gesture_post();
}

static void frame(void)
{
    rom_frame_start();
    FRAME_COUNTER = FRAME_COUNTER + 1;
    if (HALT_FLAG != 0)
        TICK = TICK_WATCHDOG_STOP;
    rom_prescan_setup();
    if (FLAGS & FLAG_RECAL)
        RECAL_MARK = MARKER_RELEASE;
    rom_recal();
    row_spread_stat();
    if (cfg_u8(CFG_SECONDARY_SCAN) != 0)
        rom_secondary_scan();
    if (!scan_skipped())
        scan();
    publish();
    frame_wait();
}

void frame_loop(void)
{
    FLAGS |= FLAG_RECAL;
    for (;;)
        frame();
}
