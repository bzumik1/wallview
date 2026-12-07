#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

#define NO_SLOT 0xffu
#define FLAGS_ALIVE 3u
#define STATE_REPORTED 1u
#define STATE_SINGLE_MISS 0x20u
#define HOLD_MATCHED 0x80u
#define HOLD_COUNT 0x7fu
#define HOLD_EXTRAPOLATE 2u
#define AGE_COUNT 0x7fu
#define PEAK_NONE 0xffu
#define SMOOTH_EXTRAPOLATE 9u
#define MATCH_NONE 0u
#define MATCH_SINGLE 1u
#define NO_CAND_CAP 1000u
#define SPEED_INVALID 0xffff
#define SLOW_MIN_AGE 10u
#define DEAD_BAND_SHIFT 2

static uint32_t slot_count(void)
{
    return cfg_u8(CFG_SLOTS);
}

static int32_t slot_s16(uint32_t s, uint32_t field)
{
    return (int16_t)SLOT_U16(s, field);
}

static int32_t absolute(int32_t value)
{
    return value < 0 ? -value : value;
}

static uint8_t *slot_record(uint32_t s)
{
    return (uint8_t *)RAM_BYTES(SLOT_ADDRESS(s), SLOT_SIZE);
}

static uint8_t *scratch(uint32_t offset)
{
    return (uint8_t *)&RAW_DIFF[offset];
}

uint32_t trk_rule(uint32_t s, uint32_t j)
{
    if (s == NO_SLOT)
        return 0;
    int32_t speed = absolute(slot_s16(s, SLOT_VEL_X)) + absolute(slot_s16(s, SLOT_VEL_Y));
    if (speed >= SPEED_INVALID)
        speed = 0;
    int32_t distance = absolute((int32_t)CAND_X(j) - slot_s16(s, SLOT_POS_X))
                       + absolute((int32_t)CAND_Y(j) - slot_s16(s, SLOT_POS_Y));
    int32_t step = (int32_t)cfg_u8(CFG_TRACK_STEP);
    PAD_CYCLES(3);
    if (distance < step) {
        PAD_CYCLES(19);
        return 1;
    }
    if (SLOT_U8(s, SLOT_AT_DOWN) != 1)
        return distance < 8 * step;
    int32_t young = (int32_t)cfg_u8(CFG_TRACK_YOUNG);
    int32_t age = SLOT_U8(s, SLOT_AGE);
    if ((int32_t)SLOT_U8(s, SLOT_HOLD) < (int32_t)cfg_u8(CFG_TRACK_HOLD) - 1)
        return 0;
    if (speed <= (int32_t)cfg_u8(CFG_TRACK_SLOW) && age <= young && age >= (int32_t)SLOW_MIN_AGE)
        return 0;
    if (distance >= 2 * step && young >= (int32_t)NO_CAND_FRAMES)
        return 0;
    return distance < 4 * step;
}

static void extrapolate(uint32_t s)
{
    int32_t x = slot_s16(s, SLOT_POS_X);
    int32_t y = slot_s16(s, SLOT_POS_Y);
    rom_smooth(slot_record(s), SMOOTH_EXTRAPOLATE);
    int32_t moved = (int16_t)((int16_t)absolute(slot_s16(s, SLOT_POS_X) - x) + absolute(slot_s16(s, SLOT_POS_Y) - y));
    if ((int32_t)(cfg_u16(CFG_DEAD_BAND) >> DEAD_BAND_SHIFT) > moved) {
        SLOT_U16(s, SLOT_POS_X) = (uint16_t)x;
        SLOT_U16(s, SLOT_POS_Y) = (uint16_t)y;
    }
}

static void miss(uint32_t s)
{
    if (SLOT_U8(s, SLOT_HOLD) == HOLD_EXTRAPOLATE)
        extrapolate(s);
    else if (TOUCH_COUNT < 2)
        SLOT_U8(s, SLOT_STATE) = STATE_SINGLE_MISS;
    SLOT_U8(s, SLOT_PEAK_COL) = PEAK_NONE;
    SLOT_U8(s, SLOT_PEAK_ROW) = PEAK_NONE;
    if (SLOT_U8(s, SLOT_AGE) <= YOUNG_LIMIT)
        SLOT_U8(s, SLOT_HOLD) = 0;
}

static void count_down(uint32_t s)
{
    uint32_t hold = SLOT_U8(s, SLOT_HOLD) & HOLD_COUNT;
    if (hold != 0)
        hold--;
    SLOT_U8(s, SLOT_HOLD) = (uint8_t)hold;
    if (hold == 0) {
        SLOT_U8(s, SLOT_FLAGS) &= (uint8_t)~FLAGS_ALIVE;
        SLOT_U8(s, SLOT_STATE) = 0;
    }
}

static int reportable(uint32_t s)
{
    return SLOT_U8(s, SLOT_ID) < slot_count() && (SLOT_U8(s, SLOT_AGE) & AGE_COUNT) > YOUNG_LIMIT;
}

static int report_due(void)
{
    for (uint32_t s = 0; s < slot_count(); s++) {
        if (reportable(s) && SLOT_U8(s, SLOT_STATE) != STATE_SINGLE_MISS)
            return 1;
        SLOT_U8(s, SLOT_STATE) = 0;
    }
    return 0;
}

static void clamp_axis(uint32_t s, uint32_t field, int32_t limit)
{
    int32_t value = slot_s16(s, field);
    if (value < 0)
        SLOT_U16(s, field) = 0;
    else if (value > limit)
        SLOT_U16(s, field) = (uint16_t)limit;
}

static void mark_reported(void)
{
    for (uint32_t s = 0; s < slot_count(); s++) {
        SLOT_U8(s, SLOT_STATE) = 0;
        if (reportable(s)) {
            SLOT_U8(s, SLOT_STATE) = STATE_REPORTED;
            TOUCH_COUNT = (uint8_t)(TOUCH_COUNT + 1);
            clamp_axis(s, SLOT_POS_X, (int32_t)cfg_u16(CFG_MAX_X));
            clamp_axis(s, SLOT_POS_Y, (int32_t)cfg_u16(CFG_MAX_Y));
        }
    }
}

void trk_smooth_post(uint32_t matched)
{
    (void)matched;
    for (uint32_t s = 0; s < slot_count(); s++) {
        if (SLOT_U8(s, SLOT_ID) == SLOT_FREE)
            continue;
        if (!(SLOT_U8(s, SLOT_HOLD) & HOLD_MATCHED))
            miss(s);
        count_down(s);
    }
    TOUCH_COUNT = 0;
    if (report_due())
        mark_reported();
}

static void continue_or_birth(uint32_t s, uint32_t j)
{
    rom_trk_update(!trk_rule(s, j), s, j);
}

static uint32_t match_candidates(void)
{
    uint8_t *s2c = scratch(TRK_S2C_OFFSET);
    uint8_t *c2s = scratch(TRK_C2S_OFFSET);
    uint16_t *cost = (uint16_t *)(void *)scratch(TRK_COST_OFFSET);
    uint8_t live = 0;
    uint32_t matched = (uint8_t)rom_trk_cost(cost, &live, s2c);
    if (matched == MATCH_NONE) {
        for (uint32_t j = 0; j < CAND_COUNT; j++)
            rom_trk_update(1, NO_SLOT, j);
    } else if (matched == MATCH_SINGLE) {
        continue_or_birth(s2c[0], 0);
    } else {
        rom_trk_assign(cost, c2s, live, CAND_COUNT);
        for (uint32_t j = 0; j < CAND_COUNT; j++)
            continue_or_birth(c2s[j] == NO_SLOT ? NO_SLOT : s2c[c2s[j]], j);
    }
    return matched;
}

static int live_report(void)
{
    for (uint32_t s = 0; s < slot_count(); s++) {
        if (SLOT_U8(s, SLOT_STATE) == STATE_REPORTED && SLOT_U8(s, SLOT_FLAGS) == FLAGS_ALIVE)
            return 1;
    }
    return 0;
}

void tracker(void)
{
    if (MODE == MODE_TRACKER_OFF)
        return;
    uint8_t *s2c = scratch(TRK_S2C_OFFSET);
    for (uint32_t s = 0; s < slot_count(); s++) {
        s2c[s] = NO_SLOT;
        if (SLOT_U8(s, SLOT_HOLD) == 0)
            SLOT_U8(s, SLOT_ID) = SLOT_FREE;
    }
    uint32_t matched = MATCH_NONE;
    if (CAND_COUNT != 0)
        matched = match_candidates();
    trk_smooth_post(matched);
    if (CAND_COUNT == 0 && NO_CAND_FRAMES < NO_CAND_CAP)
        NO_CAND_FRAMES = (uint16_t)(NO_CAND_FRAMES + 1);
    if (TOUCH_COUNT != 0 && !live_report())
        NO_CAND_FRAMES = 0;
}
