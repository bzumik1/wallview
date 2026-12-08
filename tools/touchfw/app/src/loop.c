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

__attribute__((noinline)) static void deep_sleep(void)
{
    ANALOG_POWER_DOWN = 1;
    SYSTEM_CONTROL |= SYSTEM_CONTROL_SLEEP;
    rom_deep_sleep(WAKE_GPIO_BIT);
    int_level(1);
    FLAGS &= (uint8_t)~FLAG_WAKE;
    while (!(FLAGS & FLAG_WAKE))
        wait_for_interrupt();
    ANALOG_POWER_DOWN = 0;
    FLAGS |= FLAG_RECAL;
}

static void tick_wait(void)
{
#ifdef HOST_TEST
    while (TICK == 0)
        wait_for_interrupt();
#else
    register uint32_t tick __asm("r0");
    register volatile uint8_t *ticks __asm("r1") = &TICK;
    register uint32_t spare __asm("r3");
    __asm volatile("    b 2f\n"
                   "1:  wfi\n"
                   "2:  ldrb %0, [%1]\n"
                   "    cmp %0, #0\n"
                   "    beq 1b\n"
                   "    ldm %1, {%1, %2}\n"
                   : "=&l"(tick), "+l"(ticks), "=l"(spare)
                   :
                   : "cc", "memory");
#endif
}

static void frame_wait(void)
{
    PAD_PUSH_11();
    tick_wait();
    if (FLAGS & FLAG_SLEEP)
        deep_sleep();
    uint32_t count = FRAME_COUNTER2 + 1;
    FRAME_COUNTER2 = count;
    publish_counter2(count);
    if (HALT_FLAG != 0) {
        for (;;)
            wait_for_interrupt();
    }
    PAD_PUSH_11();
}

static int scan_skipped(void)
{
    return (cfg_u8(CFG_SECONDARY_SCAN) >> 4) != 0 && TICK_PERIOD != cfg_u8(CFG_TOUCHED_PERIOD);
}

static void scan(void)
{
    PAD_NOPS(1);
    rom_noise_listen();
    PASS_MARKER = 0;
    rom_main_scan();
    raised_map_counter();
    rom_ref_minus_raw();
    noise_stat_cm();
    int_release(MODE);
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

static void frame_loop(void)
{
    uint32_t recal;
    MOVS_IMM(recal, FLAG_RECAL);
    FLAGS |= recal;
    do
        frame();
    while (MODE != MODE_STREAM);
}

void mode_loop(void)
{
    for (;;) {
        uint32_t mode = MODE;
        if (mode == MODE_STREAM)
            rom_mode6_stream();
        else if (mode == MODE_NORMAL)
            frame_loop();
    }
}
