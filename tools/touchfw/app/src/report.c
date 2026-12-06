#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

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

void publish(void)
{
    if (MODE != MODE_NORMAL && rom_publish_hook() != 0)
        return;
    if (report_wanted())
        return;
    if (release_due())
        send_release();
}
