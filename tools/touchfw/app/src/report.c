#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

#define ACK_WAIT_PASSES 37500u
#define PALM_REPORT_FIRST 59u
#define PALM_REPORT_LAST 1u
#define PALM_PULSE_DELAY 100u
#define REPORT_POINT_BYTES 5u

void int_level(int high)
{
    uint8_t mask = (uint8_t)(1u << cfg_u8(CFG_INT_PIN));
    if (high)
        INT_PORT |= mask;
    else
        INT_PORT &= (uint8_t)~mask;
}

void int_release(void)
{
    uint32_t mode = MODE;
    if (mode == MODE_NORMAL)
        int_level(1);
    else if (mode == MODE_INVERTED_INT)
        int_level(0);
}

static void int_signal(void)
{
    int_level(MODE != MODE_NORMAL);
}

static int release_due(void)
{
    if (RECAL_MARK == MARKER_RELEASE)
        return 1;
    return REPORT_SENT == MARKER_RELEASE && QUIET_FRAMES == QUIET_FRAMES_RELEASE;
}

static void send_release(void)
{
    REPORT_SENT = 0;
    RECAL_MARK = 0;
    REPORT[0] = 0;
    REPORT[5] = 0;
    REPORT[6] = REPORT_ACK;
    int_signal();
}

static int report_wanted(void)
{
    int key_event = KEY_COUNT >= cfg_u8(CFG_KEY_REPORT) && (KEY_STATE & KEY_ACTIVE) != 0;
    return (TOUCH_COUNT != 0 || key_event) && GESTURE_STATE == 0;
}

static void send_palm_report(void)
{
    REPORT[0] = REPORT_ACK;
    for (uint32_t i = 1; i <= REPORT_POINT_BYTES; i++)
        REPORT[i] = 0;
    REPORT[6] = REPORT_ACK;
    int_level(0);
    rom_delay(PALM_PULSE_DELAY);
    int_level(1);
}

__attribute__((noinline)) static void ack_wait(void)
{
    uint16_t pass = 0;
    while (REPORT[0] != REPORT_ACK) {
        pass++;
        if (pass >= ACK_WAIT_PASSES)
            break;
    }
}

static void send_report(void)
{
    uint32_t palm = PALM_HOLDOFF;
    if (palm != 0 && MODE == MODE_NORMAL) {
        if (palm == PALM_REPORT_FIRST || palm == PALM_REPORT_LAST)
            send_palm_report();
        return;
    }
    ack_wait();
    I2C_BASE = REPORT_ADDRESS;
    rom_report_build();
    int_signal();
}

void publish(void)
{
    if (MODE != MODE_NORMAL && rom_publish_hook() != 0)
        return;
    if (report_wanted()) {
        REPORT_SENT = MARKER_RELEASE;
        send_report();
        return;
    }
    if (release_due())
        send_release();
}
