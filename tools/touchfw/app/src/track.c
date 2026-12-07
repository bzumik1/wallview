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
#define PAD_STRING(x) #x
#define PAD_STR(x) PAD_STRING(x)
#define PAD_TRK_OFF 12
#define PAD_TRK_ENTRY 0
#define PAD_TRK_SLOT 3
#define PAD_TRK_FREE 0
#define PAD_TRK_NO_CAND 0
#define PAD_TRK_NONE 1
#define PAD_TRK_BIRTH 1
#define PAD_TRK_SINGLE 1
#define PAD_TRK_MULTI 5
#define PAD_TRK_UNASSIGNED 8
#define PAD_TRK_ASSIGNED 5
#define PAD_TRK_COUNT 0
#define PAD_TRK_CAPPED 5
#define PAD_TRK_TOUCHED 2
#define PAD_TRK_LIVE_SLOT 2
#define PAD_TRK_RESET 9
#define PAD_TRK_HELD 3
#define PAD_TRK_LIVE 21
#define PAD_TRK_NOT_ALIVE 2
#define PAD_SP_ENTRY 3
#define PAD_SP_FREE 4
#define PAD_SP_MATCHED 12
#define PAD_SP_EXTRAP 0
#define PAD_SP_RESTORE 2
#define PAD_SP_KEEP 0
#define PAD_SP_SINGLE 0
#define PAD_SP_MULTI 3
#define PAD_SP_YOUNG 2
#define PAD_SP_OLD 0
#define PAD_SP_LIVE 10
#define PAD_SP_ZERO 1
#define PAD_SP_DEAD 3
#define PAD_SP_DUE_ITER 3
#define PAD_SP_DUE_ID 2
#define PAD_SP_DUE_AGE 1
#define PAD_SP_DUE 0
#define PAD_SP_MARK_SLOT 3
#define PAD_SP_MARK_ID 2
#define PAD_SP_MARK_REP 0
#define PAD_SP_X_IN 11
#define PAD_SP_X_BIG 6
#define PAD_SP_X_NEG 0
#define PAD_SP_Y_IN 11
#define PAD_SP_Y_BIG 6
#define PAD_SP_Y_NEG 0

static uint32_t slot_count(void)
{
    return cfg_u8(CFG_SLOTS);
}

static uint8_t *scratch(uint32_t offset)
{
    return (uint8_t *)&RAW_DIFF[offset];
}

#ifdef HOST_TEST
static int32_t slot_s16(uint32_t s, uint32_t field)
{
    return (int16_t)SLOT_U16(s, field);
}

static int32_t absolute(int32_t value)
{
    return value < 0 ? -value : value;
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
#else
__attribute__((naked)) uint32_t trk_rule(uint32_t s, uint32_t j)
{
    __asm volatile(
        ".set .Ltr_pad_none, 5\n"
        ".set .Ltr_pad_near, 20\n"
        ".set .Ltr_pad_moving, 0\n"
        ".set .Ltr_pad_hold, 2\n"
        ".set .Ltr_pad_fast, 2\n"
        ".set .Ltr_pad_slow, 0\n"
        ".set .Ltr_pad_young, 15\n"
        ".set .Ltr_pad_close, 8\n"
        ".set .Ltr_pad_stale, 3\n"
        ".set .Ltr_pad_fresh, 10\n"
        ".set .Ltr_pad_moving_zero, 3\n"
        ".set .Ltr_pad_compare_zero, 3\n"
        ".set .Ltr_pad_quick, 5\n"
        ".set .Ltr_pad_minor, 2\n"
        "    push {r4, r5, r6, r7, lr}\n"
        "    cmp r0, #0xff\n"
        "    beq .Ltr_none\n"
        "    movs r3, #0x24\n"
        "    muls r3, r0\n"
        "    ldr r2, =0x2000091a\n"
        "    adds r6, r3, r2\n"
        "    movs r3, #0x38\n"
        "    ldrsh r4, [r6, r3]\n"
        "    cmp r4, #0\n"
        "    bge 1f\n"
        "    negs r4, r4\n"
        "1:  movs r3, #0x3a\n"
        "    ldrsh r3, [r6, r3]\n"
        "    cmp r3, #0\n"
        "    bge 2f\n"
        "    negs r3, r3\n"
        "2:  adds r4, r4, r3\n"
        "    movs r5, #6\n"
        "    muls r5, r1\n"
        "    adds r5, r5, r2\n"
        "    ldrh r1, [r5]\n"
        "    movs r7, #0x32\n"
        "    ldrsh r7, [r6, r7]\n"
        "    subs r1, r1, r7\n"
        "    bpl 3f\n"
        "    negs r1, r1\n"
        "3:  ldrh r2, [r5, #2]\n"
        "    movs r7, #0x34\n"
        "    ldrsh r7, [r6, r7]\n"
        "    subs r2, r2, r7\n"
        "    bpl 4f\n"
        "    negs r2, r2\n"
        "4:  adds r1, r1, r2\n"
        "    ldr r7, =cfg\n"
        "    ldrb r2, [r7, #0x1c]\n"
        "    cmp r1, r2\n"
        "    bhs .Ltr_far\n"
        "    pad_cycles r0, .Ltr_pad_near\n"
        "    movs r0, #1\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        ".Ltr_far:\n"
        "    movs r3, #0x2a\n"
        "    ldrb r3, [r6, r3]\n"
        "    cmp r3, #1\n"
        "    beq .Ltr_down\n"
        "    pad_cycles r0, .Ltr_pad_moving\n"
        "    lsls r0, r2, #3\n"
        "    cmp r1, r0\n"
        "    blo .Ltr_one\n"
        "    pad_cycles r0, .Ltr_pad_moving_zero\n"
        "    movs r0, #0\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        ".Ltr_down:\n"
        "    movs r3, #0x2b\n"
        "    ldrb r3, [r6, r3]\n"
        "    movs r5, #0x2d\n"
        "    ldrb r5, [r7, r5]\n"
        "    subs r5, #1\n"
        "    cmp r5, r3\n"
        "    bgt .Ltr_hold\n"
        "    ldr r3, =0xfffe\n"
        "    cmp r4, r3\n"
        "    bhi .Ltr_fast\n"
        "    ldrb r3, [r7, #0x1b]\n"
        "    cmp r4, r3\n"
        "    bls .Ltr_slow\n"
        "    pad_cycles r0, .Ltr_pad_quick\n"
        ".Ltr_distance:\n"
        "    lsls r3, r2, #1\n"
        "    cmp r1, r3\n"
        "    blo .Ltr_close\n"
        "    ldr r3, =0x20000006\n"
        "    ldrh r3, [r3]\n"
        "    movs r5, #0x8d\n"
        "    ldrb r5, [r7, r5]\n"
        "    cmp r3, r5\n"
        "    bls .Ltr_stale\n"
        "    pad_cycles r0, .Ltr_pad_fresh\n"
        ".Ltr_four:\n"
        "    lsls r0, r2, #2\n"
        "    cmp r1, r0\n"
        "    blo .Ltr_one\n"
        "    pad_cycles r0, .Ltr_pad_compare_zero\n"
        "    movs r0, #0\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        ".Ltr_one:\n"
        "    movs r0, #1\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        ".Ltr_close:\n"
        "    pad_cycles r0, .Ltr_pad_close\n"
        "    b .Ltr_four\n"
        ".Ltr_stale:\n"
        "    pad_cycles r0, .Ltr_pad_stale\n"
        "    b .Ltr_zero\n"
        ".Ltr_hold:\n"
        "    pad_cycles r0, .Ltr_pad_hold\n"
        "    b .Ltr_zero\n"
        ".Ltr_fast:\n"
        "    pad_cycles r0, .Ltr_pad_fast\n"
        ".Ltr_slow:\n"
        "    movs r5, #0x8d\n"
        "    ldrb r5, [r7, r5]\n"
        "    movs r3, #0x27\n"
        "    ldrb r3, [r6, r3]\n"
        "    cmp r5, r3\n"
        "    blo .Ltr_older\n"
        "    cmp r3, #9\n"
        "    bls .Ltr_minor\n"
        "    pad_cycles r0, .Ltr_pad_young\n"
        ".Ltr_zero:\n"
        "    movs r0, #0\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        ".Ltr_minor:\n"
        "    pad_cycles r0, .Ltr_pad_minor\n"
        ".Ltr_older:\n"
        "    pad_cycles r0, .Ltr_pad_slow\n"
        "    b .Ltr_distance\n"
        ".Ltr_none:\n"
        "    pad_cycles r0, .Ltr_pad_none\n"
        "    movs r0, #0\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .ltorg\n");
}
#endif

#ifdef HOST_TEST
static void extrapolate(uint8_t *slot)
{
    volatile uint16_t *x_field = (volatile uint16_t *)(void *)&slot[SLOT_POS_X];
    volatile uint16_t *y_field = (volatile uint16_t *)(void *)&slot[SLOT_POS_Y];
    int32_t x = (int16_t)*x_field;
    int32_t y = (int16_t)*y_field;
    rom_smooth(slot, SMOOTH_EXTRAPOLATE);
    int32_t moved = (int16_t)((int16_t)absolute((int16_t)*x_field - x) + absolute((int16_t)*y_field - y));
    if ((int32_t)(cfg_u16(CFG_DEAD_BAND) >> DEAD_BAND_SHIFT) > moved) {
        *x_field = (uint16_t)x;
        *y_field = (uint16_t)y;
    }
}

static uint8_t *slot_record(uint32_t s)
{
    return (uint8_t *)RAM_BYTES(SLOT_ADDRESS(s), SLOT_SIZE);
}

static void miss(uint32_t s)
{
    if (SLOT_U8(s, SLOT_HOLD) == HOLD_EXTRAPOLATE)
        extrapolate(slot_record(s));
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
#else
__attribute__((naked)) void trk_smooth_post(uint32_t matched)
{
    __asm volatile(
        "    push {r4, r5, r6, r7, lr}\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_ENTRY) "\n"
        "    ldr r4, =0x2000093e\n"
        "    ldr r6, =cfg\n"
        "    ldrb r5, [r6, #11]\n"
        "    movs r0, #36\n"
        "    muls r5, r0\n"
        "    adds r5, r5, r4\n"
        "    ldr r7, =0x20000a23\n"
        "    cmp r4, r5\n"
        "    beq 9f\n"
        "    b 1f\n"
        "20: \n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_FREE) "\n"
        "    b 8f\n"
        "21: cmp r1, #2\n"
        "    bne 22f\n"
        "    movs r0, #14\n"
        "    ldrsh r2, [r4, r0]\n"
        "    movs r0, #16\n"
        "    ldrsh r3, [r4, r0]\n"
        "    push {r2, r3}\n"
        "    mov r0, r4\n"
        "    movs r1, #9\n"
        "    bl rom_smooth\n"
        "    movs r0, #14\n"
        "    ldrsh r0, [r4, r0]\n"
        "    ldr r2, [sp]\n"
        "    subs r0, r0, r2\n"
        "    asrs r1, r0, #31\n"
        "    eors r0, r1\n"
        "    subs r0, r0, r1\n"
        "    movs r2, #16\n"
        "    ldrsh r2, [r4, r2]\n"
        "    ldr r3, [sp, #4]\n"
        "    subs r2, r2, r3\n"
        "    asrs r1, r2, #31\n"
        "    eors r2, r1\n"
        "    subs r2, r2, r1\n"
        "    adds r0, r0, r2\n"
        "    sxth r0, r0\n"
        "    ldr r1, =cfg + 0xae\n"
        "    ldrh r1, [r1]\n"
        "    lsrs r1, r1, #2\n"
        "    cmp r1, r0\n"
        "    ble 29f\n"
        "    pop {r2, r3}\n"
        "    strh r2, [r4, #14]\n"
        "    strh r3, [r4, #16]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_RESTORE) "\n"
        "    b 30f\n"
        "29: add sp, #8\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_KEEP) "\n"
        "30: ldrb r1, [r4, #7]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_EXTRAP) "\n"
        "    b 3f\n"
        "22: ldrb r2, [r7]\n"
        "    cmp r2, #2\n"
        "    bhs 23f\n"
        "    movs r2, #0x20\n"
        "    strb r2, [r4, #2]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_SINGLE) "\n"
        "    b 3f\n"
        "23: \n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_MULTI) "\n"
        "3:  movs r2, #0xff\n"
        "    strb r2, [r4, #4]\n"
        "    strb r2, [r4, #5]\n"
        "    ldrb r2, [r4, #3]\n"
        "    ldr r3, =0x20000a49\n"
        "    ldrb r3, [r3]\n"
        "    cmp r2, r3\n"
        "    bhi 24f\n"
        "    movs r1, #0\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_YOUNG) "\n"
        "    b 5f\n"
        "24: \n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_OLD) "\n"
        "    b 5f\n"
        "6:  strb r1, [r4, #7]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_ZERO) "\n"
        "7:  ldrb r2, [r4, #1]\n"
        "    movs r3, #3\n"
        "    bics r2, r3\n"
        "    strb r2, [r4, #1]\n"
        "    movs r2, #0\n"
        "    strb r2, [r4, #2]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_DEAD) "\n"
        "    b 8f\n"
        "1:  ldrb r0, [r4]\n"
        "    cmp r0, #15\n"
        "    beq 20b\n"
        "    ldrb r1, [r4, #7]\n"
        "    lsls r2, r1, #24\n"
        "    bpl 21b\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_MATCHED) "\n"
        "5:  movs r2, #127\n"
        "    ands r1, r2\n"
        "    beq 6b\n"
        "    subs r1, #1\n"
        "    strb r1, [r4, #7]\n"
        "    beq 7b\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_LIVE) "\n"
        "8:  adds r4, #36\n"
        "    cmp r4, r5\n"
        "    bne 1b\n"
        "9:  movs r0, #0\n"
        "    strb r0, [r7]\n"
        "    ldrb r6, [r6, #11]\n"
        "    ldr r3, =0x20000a49\n"
        "    ldrb r3, [r3]\n"
        "    ldr r4, =0x2000093e\n"
        "    movs r1, #0\n"
        "10: cmp r4, r5\n"
        "    beq 19f\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_DUE_ITER) "\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, r6\n"
        "    bhs 11f\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_DUE_ID) "\n"
        "    ldrb r0, [r4, #3]\n"
        "    lsls r0, r0, #25\n"
        "    lsrs r0, r0, #25\n"
        "    cmp r0, r3\n"
        "    bls 11f\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_DUE_AGE) "\n"
        "    ldrb r0, [r4, #2]\n"
        "    cmp r0, #0x20\n"
        "    bne 12f\n"
        "11: strb r1, [r4, #2]\n"
        "    adds r4, #36\n"
        "    b 10b\n"
        "12: \n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_DUE) "\n"
        "    ldr r4, =0x2000093e\n"
        "    ldr r0, =cfg + 0xa0\n"
        "    ldrh r1, [r0]\n"
        "    ldrh r7, [r0, #2]\n"
        "    movs r2, #0\n"
        "13: movs r0, #0\n"
        "    strb r0, [r4, #2]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_MARK_SLOT) "\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, r6\n"
        "    bhs 18f\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_MARK_ID) "\n"
        "    ldrb r0, [r4, #3]\n"
        "    lsls r0, r0, #25\n"
        "    lsrs r0, r0, #25\n"
        "    cmp r0, r3\n"
        "    bls 18f\n"
        "    movs r0, #1\n"
        "    strb r0, [r4, #2]\n"
        "    adds r2, #1\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_MARK_REP) "\n"
        "    movs r0, #14\n"
        "    ldrsh r0, [r4, r0]\n"
        "    cmp r0, #0\n"
        "    blt 25f\n"
        "    cmp r0, r1\n"
        "    bgt 26f\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_X_IN) "\n"
        "15: movs r0, #16\n"
        "    ldrsh r0, [r4, r0]\n"
        "    cmp r0, #0\n"
        "    blt 27f\n"
        "    cmp r0, r7\n"
        "    bgt 28f\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_Y_IN) "\n"
        "18: adds r4, #36\n"
        "    cmp r4, r5\n"
        "    bne 13b\n"
        "    ldr r0, =0x20000a23\n"
        "    strb r2, [r0]\n"
        "19: pop {r4, r5, r6, r7, pc}\n"
        "25: movs r0, #0\n"
        "    strh r0, [r4, #14]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_X_NEG) "\n"
        "    b 15b\n"
        "26: strh r1, [r4, #14]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_X_BIG) "\n"
        "    b 15b\n"
        "27: movs r0, #0\n"
        "    strh r0, [r4, #16]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_Y_NEG) "\n"
        "    b 18b\n"
        "28: strh r7, [r4, #16]\n"
        "    pad_cycles r0, " PAD_STR(PAD_SP_Y_BIG) "\n"
        "    b 18b\n"
        "    .ltorg\n");
}
#endif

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
        PAD_CYCLES(PAD_TRK_NONE);
        for (uint32_t j = 0; j < CAND_COUNT; j++) {
            PAD_CYCLES(PAD_TRK_BIRTH);
            rom_trk_update(1, NO_SLOT, j);
        }
    } else if (matched == MATCH_SINGLE) {
        PAD_CYCLES(PAD_TRK_SINGLE);
        continue_or_birth(s2c[0], 0);
    } else {
        PAD_CYCLES(PAD_TRK_MULTI);
        rom_trk_assign(cost, c2s, live, CAND_COUNT);
        for (uint32_t j = 0; j < CAND_COUNT; j++) {
            uint32_t s = NO_SLOT;
            if (c2s[j] == NO_SLOT)
                PAD_CYCLES(PAD_TRK_UNASSIGNED);
            else {
                PAD_CYCLES(PAD_TRK_ASSIGNED);
                s = s2c[c2s[j]];
            }
            continue_or_birth(s, j);
        }
    }
    return matched;
}

static int live_report(void)
{
    for (uint32_t s = 0; s < slot_count(); s++) {
        PAD_CYCLES(PAD_TRK_LIVE_SLOT);
        if (SLOT_U8(s, SLOT_STATE) == STATE_REPORTED) {
            if (SLOT_U8(s, SLOT_FLAGS) == FLAGS_ALIVE) {
                PAD_CYCLES(PAD_TRK_LIVE);
                return 1;
            }
            PAD_CYCLES(PAD_TRK_NOT_ALIVE);
        }
    }
    return 0;
}

void tracker(void)
{
    if (MODE == MODE_TRACKER_OFF) {
        PAD_CYCLES(PAD_TRK_OFF);
        return;
    }
    PAD_CYCLES(PAD_TRK_ENTRY);
    uint8_t *s2c = scratch(TRK_S2C_OFFSET);
    for (uint32_t s = 0; s < slot_count(); s++) {
        PAD_CYCLES(PAD_TRK_SLOT);
        s2c[s] = NO_SLOT;
        if (SLOT_U8(s, SLOT_HOLD) == 0) {
            PAD_CYCLES(PAD_TRK_FREE);
            SLOT_U8(s, SLOT_ID) = SLOT_FREE;
        } else
            PAD_CYCLES(PAD_TRK_HELD);
    }
    uint32_t matched = MATCH_NONE;
    if (CAND_COUNT != 0)
        matched = match_candidates();
    else
        PAD_CYCLES(PAD_TRK_NO_CAND);
    trk_smooth_post(matched);
    if (CAND_COUNT == 0) {
        if (NO_CAND_FRAMES < NO_CAND_CAP) {
            PAD_CYCLES(PAD_TRK_COUNT);
            NO_CAND_FRAMES = (uint16_t)(NO_CAND_FRAMES + 1);
        } else
            PAD_CYCLES(PAD_TRK_CAPPED);
    }
    if (TOUCH_COUNT != 0) {
        PAD_CYCLES(PAD_TRK_TOUCHED);
        if (!live_report()) {
            PAD_CYCLES(PAD_TRK_RESET);
            NO_CAND_FRAMES = 0;
        }
    }
}
