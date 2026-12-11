#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

#define SPREAD_UNEVEN 25
#define NEG_NODE (-40)
#define POS_NODE 40
#define PALM_NODE 30
#define RECAL_NEG_UNEVEN (-500)
#define RECAL_NEG_EVEN (-400)
#define PEAK_NEG (-200)
#define NEG_PEAK_EVENT 6000u
#define RECAL_DELAY 5000u
#define RAISED_RECAL 20u
#define RAISED_POS_LIMIT 600u
#define RAISED_CAP 100u
#define RAISED_FIRST_FRAME 10u
#define RAISED_SATURATED 255u
#define RAISED_ROW_LOW 11u
#define RAISED_ROW_HIGH 59u
#define PALM_NODES_ON 30u
#define PALM_NODES_KEEP 10u
#define PALM_FIRST_FRAME 100u
#define PALM_REARM_BELOW 10u
#define PALM_FRAMES 60u
#define STRONG_NODE 60
#define PAD_NOISE_STAT 699
#define PAD_NOISE_TAIL 608
#define PAD_PEAK_KEPT 2
#define PAD_UNEVEN_NO_RECAL 9
#define PAD_EVEN_NEG 3
#define PAD_EVEN 4
#define PAD_PALM_ON 1
#define PAD_PALM_OFF 0
#define PAD_PALM_ARM 4
#define PAD_PALM_ARMED 6
#define PAD_PALM_NEAR 2
#define PAD_PALM_IDLE 2
#define PAD_PALM_REARM 1
#define PAD_PALM_HELD 0
#define PAD_PALM_COUNT 5

static uint32_t cal_spread(uint32_t row)
{
    uint32_t base = 8u * LINE_CAL[row];
    volatile const uint8_t *comp = &COMP_MAP[row * MAP_COLUMNS];
    uint32_t high = (uint16_t)(base - comp[0]);
    uint32_t low = high;
#ifdef HOST_TEST
    for (uint32_t c = 1; c < MAP_COLUMNS; c++) {
        uint32_t v = (uint16_t)(base - comp[c]);
        if (v > high)
            high = v;
        if (v < low)
            low = v;
    }
#else
    uint32_t c = 1;
    uint32_t v;
    __asm volatile("1:  ldrb %[v], [%[comp], %[c]]\n"
                   "    subs %[v], %[base], %[v]\n"
                   "    uxth %[v], %[v]\n"
                   "    cmp %[v], %[low]\n"
                   "    blo 3f\n"
                   "    cmp %[v], %[high]\n"
                   "    bls 2f\n"
                   "    mov %[high], %[v]\n"
                   "2:  nop\n"
                   "    adds %[c], #1\n"
                   "    cmp %[c], #8\n"
                   "    bne 1b\n"
                   "    b 4f\n"
                   "3:  mov %[low], %[v]\n"
                   "    nop\n"
                   "    adds %[c], #1\n"
                   "    cmp %[c], #8\n"
                   "    bne 1b\n"
                   "    b 4f\n"
                   "4:\n"
                   : [v] "=&l"(v), [high] "+l"(high), [low] "+l"(low), [c] "+l"(c)
                   : [comp] "l"(comp), [base] "l"(base)
                   : "cc", "memory");
#endif
    return (uint8_t)(high - low);
}

void row_spread_stat(void)
{
    uint8_t spread[MAP_ROWS];
    uint32_t lowest = 0xff;
    for (uint32_t row = 0; row < MAP_ROWS; row++) {
        uint32_t value = (uint8_t)cal_spread(row);
        spread[row] = (uint8_t)value;
#ifdef HOST_TEST
        if (value < lowest)
            lowest = value;
#else
        __asm volatile("    cmp %[value], %[lowest]\n"
                       "    bhs 1f\n"
                       "    mov %[lowest], %[value]\n"
                       "1:\n"
                       : [lowest] "+l"(lowest)
                       : [value] "l"(value)
                       : "cc");
#endif
    }
    uint32_t sum = 0;
    for (uint32_t row = 0; row < MAP_ROWS; row++)
        sum += spread[row] - lowest;
    ROW_SPREAD = (uint8_t)sum;
    PAD_WAIT_MIX(681, 34, 26);
}

#ifdef HOST_TEST
static int raw_image_raised(void)
{
    for (uint32_t row = 0; row < MAP_ROWS; row++) {
        volatile const uint8_t *hist = &HIST1[row * MAP_COLUMNS];
        uint32_t high = 0;
        for (uint32_t c = 0; c < MAP_COLUMNS; c++) {
            uint32_t sample = hist[c];
            if (sample == RAISED_SATURATED)
                return 1;
            if (sample > high)
                high = sample;
        }
        if (high >= RAISED_ROW_LOW && high <= RAISED_ROW_HIGH)
            return 1;
    }
    return 0;
}

void raised_map_counter(void)
{
    if (FRAME_COUNTER <= RAISED_FIRST_FRAME)
        return;
    if (!raw_image_raised()) {
        RAISED_FRAMES = 0;
        return;
    }
    uint32_t raised = RAISED_FRAMES;
    if (PALM_HOLDOFF == 0 && raised < RAISED_CAP)
        RAISED_FRAMES = (uint8_t)(raised + 1);
}
#else
__attribute__((naked)) void raised_map_counter(void)
{
    __asm volatile(
        ".macro raised_max k\n"
        "    ldrb r4, [r0, #\\k]\n"
        "    cmp r4, r3\n"
        "    bls 1f\n"
        "    movs r3, r4\n"
        "1:\n"
        ".endm\n"
        "    ldr r0, =0x2000000c\n"
        "    ldr r0, [r0]\n"
        "    cmp r0, #10\n"
        "    bhi 2f\n"
        "    pad_cycles r0, 10\n"
        "    bx lr\n"
        "    .balign 4\n"
        "2:  push {r4, r5, r6, lr}\n"
        "    pad_wait r0, r1, 2114, 6, 8\n"
        "    ldr r0, =0x2000044c\n"
        "    movs r1, #104\n"
        "    adds r1, r1, r0\n"
        "    movs r2, #0\n"
        "    movs r6, #0\n"
        "3:  movs r3, #0\n"
        "    raised_max 0\n"
        "    raised_max 1\n"
        "    raised_max 2\n"
        "    raised_max 3\n"
        "    raised_max 4\n"
        "    raised_max 5\n"
        "    raised_max 6\n"
        "    raised_max 7\n"
        "    movs r5, r3\n"
        "    subs r5, #11\n"
        "    cmp r5, #49\n"
        "    adcs r6, r2\n"
        "    adds r5, r3, #1\n"
        "    lsrs r5, r5, #8\n"
        "    subs r6, r6, r5\n"
        "    adds r0, #8\n"
        "    cmp r0, r1\n"
        "    bne 3b\n"
        "    ldr r0, =0x20000000\n"
        "    cmp r6, #13\n"
        "    bne 4f\n"
        "    strb r2, [r0, #5]\n"
        "    pop {r4, r5, r6, pc}\n"
        "4:  ldrb r1, [r0, #2]\n"
        "    cmp r1, #0\n"
        "    bne 5f\n"
        "    ldrb r1, [r0, #5]\n"
        "    cmp r1, #100\n"
        "    bhs 5f\n"
        "    adds r1, #1\n"
        "    strb r1, [r0, #5]\n"
        "5:  pop {r4, r5, r6, pc}\n"
        "    .ltorg\n"
        ".purgem raised_max\n");
}
#endif

struct diff_sums {
    int32_t neg;
    uint32_t pos;
    uint32_t over30;
};

#ifdef HOST_TEST
static int32_t diff_at(uint32_t index)
{
    return (int16_t)DIFF_AT(index);
}

static void diff_sums(struct diff_sums *s)
{
    s->neg = 0;
    s->pos = 0;
    s->over30 = 0;
    for (uint32_t i = 0; i < MAP_NODES; i++) {
        int32_t d = diff_at(i);
        if (d < NEG_NODE)
            s->neg = (int16_t)(s->neg + d);
        if (d > POS_NODE)
            s->pos = (uint16_t)(s->pos + (uint32_t)d);
        if (d > PALM_NODE)
            s->over30 = (uint16_t)(s->over30 + 1);
    }
}
#else
__attribute__((naked)) static void diff_sums(struct diff_sums *s)
{
    __asm volatile(
        "    push {r4, r5, r6, r7, lr}\n"
        "    ldr r1, =0x20000668\n"
        "    ldr r2, =0x20000738\n"
        "    movs r3, #0\n"
        "    movs r4, #0\n"
        "    movs r5, #0\n"
        "    movs r7, #40\n"
        "    rsbs r7, r7, #0\n"
        "1:  ldrh r6, [r1]\n"
        "    sxth r6, r6\n"
        "    adds r1, #2\n"
        "    cmp r6, r7\n"
        "    bge 2f\n"
        "    adds r3, r3, r6\n"
        "2:  cmp r6, #30\n"
        "    ble 3f\n"
        "    adds r5, #1\n"
        "    nop\n"
        "3:  cmp r6, #40\n"
        "    ble 4f\n"
        "    adds r4, r4, r6\n"
        "    nop\n"
        "4:  cmp r1, r2\n"
        "    bne 1b\n"
        "    sxth r3, r3\n"
        "    uxth r4, r4\n"
        "    str r3, [r0]\n"
        "    str r4, [r0, #4]\n"
        "    str r5, [r0, #8]\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .ltorg\n");
}
#endif

static void raise_neg_peak(int32_t neg)
{
    if (neg < PEAK_NEG) {
        if ((uint32_t)-neg > NEG_PEAK)
            NEG_PEAK = (uint16_t)-neg;
        else
            PAD_CYCLES(PAD_PEAK_KEPT);
    }
}

static void request_recal(void)
{
    FLAGS |= FLAG_RECAL;
    NEG_PEAK = NEG_PEAK_EVENT;
}

static int negative_image_check(const struct diff_sums *s, uint32_t row_spread)
{
    int32_t neg = s->neg;
    uint32_t magnitude = (uint32_t)-neg;
    if (row_spread > SPREAD_UNEVEN) {
        if (neg < RECAL_NEG_UNEVEN) {
            if (magnitude > s->pos) {
                FLAGS |= FLAG_RECAL;
                WATCHDOG_FEED = 0;
                rom_delay(RECAL_DELAY);
                NEG_PEAK = NEG_PEAK_EVENT;
                return 1;
            }
            PAD_CYCLES(PAD_UNEVEN_NO_RECAL);
        }
        raise_neg_peak(neg);
    } else if (magnitude > s->pos) {
        PAD_CYCLES(PAD_EVEN_NEG);
        if (neg < RECAL_NEG_EVEN) {
            NEG_PEAK = NEG_PEAK_EVENT;
            return 0;
        }
        raise_neg_peak(neg);
    } else {
        PAD_CYCLES(PAD_EVEN);
        raise_neg_peak(neg);
    }
    return 0;
}

static int raised_image_check(const struct diff_sums *s)
{
    if (RAISED_FRAMES > RAISED_RECAL && PALM_HOLDOFF == 0 && NOISE_FLAG3 == 0 && s->pos < RAISED_POS_LIMIT) {
        request_recal();
        RAISED_FRAMES = 0;
        return 1;
    }
    return 0;
}

static uint32_t palm_rearm(const struct diff_sums *s, uint32_t palm)
{
    if (s->over30 > PALM_NODES_ON) {
        PAD_CYCLES(PAD_PALM_ON);
        if (!(FLAGS & FLAG_SLEEP) && FRAME_COUNTER > PALM_FIRST_FRAME) {
            if (palm < PALM_REARM_BELOW) {
                PAD_CYCLES(PAD_PALM_ARM);
                return PALM_FRAMES;
            }
            PAD_CYCLES(PAD_PALM_ARMED);
            return palm;
        }
    } else {
        PAD_CYCLES(PAD_PALM_OFF);
    }
    if (s->over30 > PALM_NODES_KEEP) {
        PAD_CYCLES(PAD_PALM_NEAR);
        if (palm == 0) {
            PAD_CYCLES(PAD_PALM_IDLE);
            return palm;
        }
        if (palm < PALM_REARM_BELOW) {
            PAD_CYCLES(PAD_PALM_REARM);
            return PALM_FRAMES;
        }
        PAD_CYCLES(PAD_PALM_HELD);
    }
    return palm;
}

static void palm_holdoff_update(const struct diff_sums *s)
{
    uint32_t palm = palm_rearm(s, PALM_HOLDOFF);
    if (palm != 0) {
        PAD_CYCLES(PAD_PALM_COUNT);
        palm--;
    }
    PALM_HOLDOFF = (uint8_t)palm;
}

#ifdef HOST_TEST
static int32_t corrected(int32_t d, int32_t avg)
{
    if (avg > 0) {
        if (d >= avg) {
            if (NOISE_FLAG3 != 0)
                return d - avg;
            if (d < STRONG_NODE)
                return d - avg / 2;
            return d;
        }
        return d > 0 ? 1 : d;
    }
    if (d <= avg)
        return d - avg;
    return d < 0 ? -1 : d;
}

static void row_common_mode(uint32_t row)
{
    uint32_t first = row * MAP_COLUMNS;
    int32_t sum = 0;
    int32_t high = diff_at(first);
    for (uint32_t c = 0; c < MAP_COLUMNS; c++) {
        int32_t d = diff_at(first + c);
        sum = (int16_t)(sum + d);
        if (d > high)
            high = d;
    }
    int32_t avg = sum / (int32_t)MAP_COLUMNS;
    if (high > STRONG_NODE)
        QUIET_FRAMES = 0;
    for (uint32_t c = 0; c < MAP_COLUMNS; c++)
        DIFF_AT(first + c) = (uint16_t)corrected(diff_at(first + c), avg);
}

static void common_mode_rows(void)
{
    for (uint32_t row = 0; row < MAP_ROWS; row++)
        row_common_mode(row);
}
#else
__attribute__((naked)) static void common_mode_rows(void)
{
    __asm volatile(
        "    push {r4, r5, r6, r7, lr}\n"
        "    mov r4, r11\n"
        "    mov r5, r11\n"
        "    mov r6, r11\n"
        "    push {r4, r5, r6}\n"
        "    ldr r0, =0x20000003\n"
        "    ldrb r0, [r0]\n"
        "    movs r1, #0\n"
        "    subs r1, r1, r0\n"
        "    asrs r1, r1, #31\n"
        "    mov r11, r1\n"
        "    movs r1, #128\n"
        "    lsls r1, r1, #8\n"
        "    mov r12, r1\n"
        "    movs r1, #0\n"
        "    mov lr, r1\n"
        "    ldr r0, =0x20000668\n"
        "10: ldrh r4, [r0]\n"
        "    sxth r4, r4\n"
        "    movs r1, r0\n"
        "    movs r2, #0\n"
        "    movs r3, #0\n"
        "    movs r7, r0\n"
        "    adds r7, #16\n"
        "11: ldrh r5, [r1]\n"
        "    sxth r5, r5\n"
        "    adds r1, #2\n"
        "    adds r2, r2, r5\n"
        "    cmp r5, r3\n"
        "    ble 12f\n"
        "    movs r3, r5\n"
        "12: cmp r5, r4\n"
        "    bge 13f\n"
        "    movs r4, r5\n"
        "13: cmp r1, r7\n"
        "    bne 11b\n"
        "    sxth r2, r2\n"
        "    asrs r6, r2, #31\n"
        "    lsrs r6, r6, #29\n"
        "    adds r2, r2, r6\n"
        "    asrs r2, r2, #3\n"
        "    cmp r3, #60\n"
        "    ble 14f\n"
        "    ldr r6, =0x20000a1d\n"
        "    movs r5, #0\n"
        "    strb r5, [r6]\n"
        "14: mov r6, r12\n"
        "    cmp r4, r6\n"
        "    bge 15f\n"
        "    mov r12, r4\n"
        "15: movs r1, r0\n"
        "    cmp r2, #0\n"
        "    ble 30f\n"
        "    mov r6, lr\n"
        "    cmp r2, r6\n"
        "    ble 16f\n"
        "    mov lr, r2\n"
        "    nop\n"
        "    nop\n"
        "16: mov r4, r11\n"
        "    ands r4, r2\n"
        "    asrs r3, r2, #1\n"
        "    asrs r6, r4, #1\n"
        "    subs r6, r4, r6\n"
        "    adds r3, r3, r6\n"
        "20: ldrh r5, [r1]\n"
        "    sxth r5, r5\n"
        "    cmp r5, r2\n"
        "    blt 23f\n"
        "    cmp r5, #60\n"
        "    bge 22f\n"
        "    subs r5, r5, r3\n"
        "    strh r5, [r1]\n"
        "    pad_cycles r6, 9\n"
        "    b 25f\n"
        "22: subs r5, r5, r4\n"
        "    strh r5, [r1]\n"
        "    b 25f\n"
        "23: cmp r5, #0\n"
        "    ble 24f\n"
        "    movs r5, #1\n"
        "    strh r5, [r1]\n"
        "    nop\n"
        "    b 25f\n"
        "24: nop\n"
        "25: adds r1, #2\n"
        "    cmp r1, r7\n"
        "    bne 20b\n"
        "    b 40f\n"
        "30: pad_wait r6, r3, 36, 6, 8\n"
        "31: ldrh r5, [r1]\n"
        "    sxth r5, r5\n"
        "    cmp r5, r2\n"
        "    bgt 32f\n"
        "    subs r5, r5, r2\n"
        "    strh r5, [r1]\n"
        "    b 33f\n"
        "32: cmp r5, #0\n"
        "    bge 33f\n"
        "    movs r5, #0\n"
        "    mvns r5, r5\n"
        "    strh r5, [r1]\n"
        "33: adds r1, #2\n"
        "    cmp r1, r7\n"
        "    bne 31b\n"
        "40: movs r0, r7\n"
        "    ldr r6, =0x20000738\n"
        "    cmp r0, r6\n"
        "    bne 10b\n"
        "    pop {r4, r5, r6}\n"
        "    mov r11, r4\n"
        "    mov r12, r5\n"
        "    mov lr, r6\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .ltorg\n");
}
#endif

static void store_statistics(uint32_t row_spread)
{
    uint32_t frame = FRAME_COUNTER;
    STAT_DETECT_THR = DETECT_THR;
    STAT_ROW_SPREAD = (uint16_t)row_spread;
    STAT_PALM = PALM_HOLDOFF;
    STAT_FLAG3 = NOISE_FLAG3;
    STAT_FRAME_LO = (uint16_t)frame;
    STAT_FRAME_HI = (uint16_t)(frame >> 16);
    STAT_NEG_PEAK = NEG_PEAK;
}

static inline void young_limit_one(void)
{
#ifdef HOST_TEST
    YOUNG_LIMIT = 1;
#else
    __asm volatile("    movs r0, #1\n"
                   "    lsls r0, r0, #29\n"
                   "    movs r1, #0xa4\n"
                   "    lsls r1, r1, #4\n"
                   "    adds r1, #9\n"
                   "    adds r0, r0, r1\n"
                   "    movs r1, #1\n"
                   "    strb r1, [r0]\n"
                   :
                   :
                   : "r0", "r1", "cc", "memory");
#endif
}

void noise_stat_cm(void)
{
    young_limit_one();
    PAD_WAIT(PAD_NOISE_STAT);
    uint32_t row_spread = ROW_SPREAD;
    struct diff_sums s;
    diff_sums(&s);
    STAT_NEG = (uint16_t)s.neg;
    STAT_POS = (uint16_t)s.pos;
    if (negative_image_check(&s, row_spread))
        return;
    if (raised_image_check(&s))
        return;
    PAD_WAIT(PAD_NOISE_TAIL);
    palm_holdoff_update(&s);
    common_mode_rows();
    store_statistics(row_spread);
}
