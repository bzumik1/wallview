#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

#define PROX_NEAR 0x81u
#define PROX_FAR 0x80u
#define PROX_KEEP_MASK 0x7fu
#define PROX_NODES 34u
#define PROX_NODES_WITH_KEYS 26u
#define PROX_NODE_LEVEL 10
#define PROX_NEAR_NODES 10u
#define PROX_KEEP_NODES 6u
#define PROX_HOLD_FRAMES 20u
#define PROX_PULSE_DELAY 40u
#define GESTURE_NONE 0u
#define GESTURE_UNKNOWN 0xfeu
#define GESTURE_WAKE 0xffu
#define GESTURE_CODES 32u
#define GESTURE_PERIOD_HOLD 2u

static uint32_t near_nodes(void)
{
    uint32_t limit = cfg_u8(CFG_ALT_CHANNELS) != 0 ? PROX_NODES_WITH_KEYS : PROX_NODES;
    uint32_t count = 0;
    for (uint32_t i = 0; i < limit; i++) {
        if ((int16_t)DIFF_AT(i) >= PROX_NODE_LEVEL)
            count++;
    }
    return count;
}

static void int_pulse(void)
{
    int_level(0);
    rom_delay(PROX_PULSE_DELAY);
    int_level(1);
}

void proximity(void)
{
    uint32_t state = REPORT[REPORT_PROXIMITY];
    if (state == 0)
        return;
    uint32_t count = near_nodes();
    int pulse = 0;
    if (count >= PROX_NEAR_NODES || (count >= PROX_KEEP_NODES && (state & PROX_KEEP_MASK) != 0) || CAND_COUNT > 1) {
        pulse = state == PROX_FAR;
        REPORT[REPORT_PROXIMITY] = PROX_NEAR;
        PROX_HOLD = PROX_HOLD_FRAMES;
    } else if (PROX_HOLD != 0) {
        PROX_HOLD = (uint8_t)(PROX_HOLD - 1);
    } else {
        pulse = state == PROX_NEAR;
        REPORT[REPORT_PROXIMITY] = PROX_FAR;
    }
    if (pulse)
        int_pulse();
}

static void gesture_wake(void)
{
    TICK_PERIOD = (uint8_t)cfg_u8(CFG_IDLE_PERIOD);
    PERIOD_HOLD = GESTURE_PERIOD_HOLD;
    QUIET_FRAMES = 0;
    for (uint32_t s = 0; s < cfg_u8(CFG_SLOTS); s++)
        SLOT_U8(s, SLOT_ID) = SLOT_FREE;
}

static int gesture_enabled(uint32_t mask, uint32_t code)
{
    return code <= GESTURE_CODES && ((mask >> (code - 1)) & 1u) != 0;
}

void gesture_post(void)
{
    if (GESTURE_STATE == 0)
        return;
    uint32_t mask = cfg_u32(CFG_GESTURE_MASK);
    if (mask == 0)
        return;
    uint32_t code = (uint8_t)rom_gesture();
    if (code == GESTURE_WAKE)
        gesture_wake();
    else if (code != GESTURE_NONE && code != GESTURE_UNKNOWN && gesture_enabled(mask, code))
        GESTURE_STATE = 0;
}
