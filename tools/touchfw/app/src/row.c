#include "app.h"
#include "cfg.h"
#include "ram.h"

#ifdef HOST_TEST
#define FILTER_MEDIAN 1u
#define FILTER_AVERAGE 2u

static uint64_t row_bit(uint32_t row)
{
    if (row < 32)
        return (uint64_t)(1u << row);
    return (uint64_t)(1u << (row & 31u)) << 32;
}

static uint32_t median3(uint32_t s, uint32_t a, uint32_t b)
{
    uint32_t low = s < a ? s : a;
    uint32_t high = s < a ? a : s;
    if (b <= low)
        return low;
    if (b >= high)
        return high;
    return b;
}

static void track_pass(uint32_t row)
{
    uint32_t marker = PASS_MARKER;
    if (marker < row)
        PASS_MARKER = (uint8_t)row;
    else if (marker > row)
        PASS_MARKER = PASS_MARKER_RESCAN;
}

static int row_is_marked(const uint16_t *samples, volatile const uint8_t *ref)
{
    int32_t high = 2 * (int32_t)cfg_u8(CFG_MARK_THRESHOLD);
    int32_t low = cfg_s16(CFG_NEG_MARK);
    int marked = 0;
    for (uint32_t i = 0; i < MAP_COLUMNS; i++) {
        int32_t d = (int16_t)(uint16_t)(ref[i] - samples[i]);
        if (d >= high || d <= low)
            marked = 1;
    }
    return marked;
}

static void mark_rows(uint32_t row, uint64_t *marks)
{
    uint64_t bits = row_bit(row);
    if (row > 0)
        bits |= row_bit(row - 1);
    if ((int32_t)row < (int32_t)cfg_u8(CFG_ROWS) - 1)
        bits |= row_bit(row + 1);
    *marks |= bits;
}

void cb_row(uint16_t *samples, uint32_t row, uint64_t *marks)
{
    volatile uint8_t *hist1 = &HIST1[row * MAP_COLUMNS];
    volatile uint8_t *hist2 = &HIST2[row * MAP_COLUMNS];
    volatile uint8_t *ref = &REF_MAP[row * MAP_COLUMNS];

    track_pass(row);
    if (FRAMES_SINCE_RESET == 1) {
        for (uint32_t i = 0; i < MAP_COLUMNS; i++) {
            uint8_t sample = (uint8_t)samples[i];
            hist1[i] = sample;
            hist2[i] = sample;
            ref[i] = sample;
        }
    }
    if (row_is_marked(samples, ref))
        mark_rows(row, marks);

    uint32_t filter = cfg_u8(CFG_ROW_FILTER);
    int rescan = PASS_MARKER == PASS_MARKER_RESCAN;
    for (uint32_t i = 0; i < MAP_COLUMNS; i++) {
        uint32_t s = samples[i];
        uint32_t a = hist1[i];
        uint32_t b = hist2[i];
        if (rescan && filter == FILTER_MEDIAN) {
            hist2[i] = (uint8_t)a;
            hist1[i] = (uint8_t)s;
            samples[i] = (uint16_t)median3(s, a, b);
        } else if (rescan && filter == FILTER_AVERAGE) {
            int32_t average = ((int32_t)s + (int32_t)a + (int32_t)b) / 3;
            hist2[i] = (uint8_t)average;
            hist1[i] = (uint8_t)s;
            samples[i] = (uint16_t)((3 * (int32_t)b + average) >> 2);
        } else {
            hist1[i] = (uint8_t)s;
            hist2[i] = (uint8_t)s;
        }
    }
}
#else
__attribute__((naked)) void cb_row(uint16_t *samples, uint32_t row, uint64_t *marks)
{
    __asm volatile(
        ".set .Lrow_pad_eq, 5\n"
        ".set .Lrow_pad_first, 129\n"
        ".set .Lrow_pad_copy, 180\n"
        ".set .Lrow_pad_average, 317\n"
        ".set .Lrow_third_loads, 23\n"
        ".set .Lrow_third_nops, 19\n"
        ".set .Lrow_hit_loops, 10\n"
        "    push {r4, r5, r6, r7, lr}\n"
        "    sub sp, #4\n"
        "    ldr r3, =0x20000000\n"
        "    ldrb r4, [r3]\n"
        "    cmp r4, r1\n"
        "    blo .Lrow_lt\n"
        "    beq .Lrow_eq\n"
        "    movs r4, #0xff\n"
        "    strb r4, [r3]\n"
        "    b .Lrow_marker_done\n"
        ".Lrow_lt:\n"
        "    strb r1, [r3]\n"
        "    b .Lrow_marker_done\n"
        ".Lrow_eq:\n"
        "    pad_cycles r3, .Lrow_pad_eq\n"
        ".Lrow_marker_done:\n"
        "    lsls r6, r1, #3\n"
        "    ldr r3, =0x20000398\n"
        "    adds r6, r6, r3\n"
        "    ldr r3, =0x20000a1b\n"
        "    ldrb r3, [r3]\n"
        "    cmp r3, #1\n"
        "    bne .Lrow_setup\n"
        "    movs r4, r6\n"
        "    adds r4, #0xb4\n"
        "    ldr r5, =0x168\n"
        "    adds r5, r5, r4\n"
        "    movs r7, #0\n"
        "1:  lsls r3, r7, #1\n"
        "    ldrh r3, [r0, r3]\n"
        "    strb r3, [r6, r7]\n"
        "    strb r3, [r4, r7]\n"
        "    strb r3, [r5, r7]\n"
        "    adds r7, #1\n"
        "    cmp r7, #8\n"
        "    bne 1b\n"
        "    pad_wait r3, r7, .Lrow_pad_first, 7, 5\n"
        ".Lrow_setup:\n"
        "    ldr r5, =cfg\n"
        "    ldrb r4, [r5, #1]\n"
        "    lsls r4, r4, #1\n"
        "    ldrb r7, [r5, #6]\n"
        "    subs r7, #1\n"
        "    movs r3, #0xb2\n"
        "    ldrsh r5, [r5, r3]\n"
        "    movs r3, #7\n"
        "    lsls r3, r1\n"
        "    lsrs r3, r3, #1\n"
        "    mov r12, r3\n"
        "    movs r3, #.Lrow_hit_loops\n"
        "    cmp r1, #0\n"
        "    bne 1f\n"
        "    subs r3, #3\n"
        "    nop\n"
        "1:  cmp r1, r7\n"
        "    bge .Lrow_last\n"
        "    pad_wait_straight r7, 2\n"
        "    .rept 9\n"
        "    nop\n"
        "    .endr\n"
        ".Lrow_last_done:\n"
        "    str r3, [sp]\n"
        "    movs r7, #0\n"
        ".Lrow_column:\n"
        "    lsls r3, r7, #1\n"
        "    ldrh r3, [r0, r3]\n"
        "    ldrb r1, [r6, r7]\n"
        "    subs r1, r1, r3\n"
        "    sxth r1, r1\n"
        "    cmp r1, r4\n"
        "    bge .Lrow_hit\n"
        "    cmp r1, r5\n"
        "    ble .Lrow_hit\n"
        ".Lrow_next:\n"
        "    adds r7, #1\n"
        "    cmp r7, #8\n"
        "    bne .Lrow_column\n"
        "    movs r4, r6\n"
        "    adds r4, #0xb4\n"
        "    ldr r5, =0x168\n"
        "    adds r5, r5, r4\n"
        "    ldr r3, =0x20000000\n"
        "    ldrb r3, [r3]\n"
        "    cmp r3, #0xff\n"
        "    bne .Lrow_copy\n"
        "    ldr r3, =cfg\n"
        "    movs r1, #0x98\n"
        "    ldrb r3, [r3, r1]\n"
        "    cmp r3, #2\n"
        "    beq .Lrow_average\n"
        "    cmp r3, #1\n"
        "    beq .Lrow_median\n"
        ".Lrow_copy:\n"
        "    pad_wait r3, r1, .Lrow_pad_copy, 7, 5\n"
        "    movs r7, #0\n"
        "1:  lsls r3, r7, #1\n"
        "    ldrh r3, [r0, r3]\n"
        "    strb r3, [r4, r7]\n"
        "    strb r3, [r5, r7]\n"
        "    adds r7, #1\n"
        "    cmp r7, #8\n"
        "    bne 1b\n"
        ".Lrow_return:\n"
        "    add sp, #4\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        ".Lrow_last:\n"
        "    movs r7, #2\n"
        "    lsls r7, r1\n"
        "    mov r1, r12\n"
        "    bics r1, r7\n"
        "    mov r12, r1\n"
        "    subs r3, #4\n"
        "    b .Lrow_last_done\n"
        "    .balign 4\n"
        ".Lrow_hit:\n"
        "    nop\n"
        "    nop\n"
        "    ldr r1, [r2]\n"
        "    mov r3, r12\n"
        "    orrs r1, r3\n"
        "    str r1, [r2]\n"
        "    ldr r1, [sp]\n"
        "    cmp r1, #.Lrow_hit_loops\n"
        "    bne .Lrow_hit_edge\n"
        "    pad_wait_straight r3, 4*.Lrow_hit_loops-4\n"
        "    b .Lrow_next\n"
        ".Lrow_hit_edge:\n"
        "    cmp r1, #.Lrow_hit_loops - 3\n"
        "    beq 1f\n"
        "    cmp r1, #.Lrow_hit_loops - 4\n"
        "    beq 2f\n"
        "    pad_wait_straight r3, 4*(.Lrow_hit_loops-7)-10\n"
        "    b .Lrow_next\n"
        "1:  pad_wait_straight r3, 4*(.Lrow_hit_loops-3)-10\n"
        "    b .Lrow_next\n"
        "2:  pad_wait_straight r3, 4*(.Lrow_hit_loops-4)-12\n"
        "    b .Lrow_next\n"
        ".Lrow_median:\n"
        "    movs r6, r0\n"
        "    movs r7, #8\n"
        "1:  ldrh r0, [r6]\n"
        "    ldrb r1, [r4]\n"
        "    ldrb r2, [r5]\n"
        "    strb r1, [r5]\n"
        "    strb r0, [r4]\n"
        "    cmp r0, r1\n"
        "    bls 2f\n"
        "    movs r3, r0\n"
        "    movs r0, r1\n"
        "    movs r1, r3\n"
        "2:  cmp r2, r0\n"
        "    bhi 3f\n"
        "    movs r2, r0\n"
        "    b 4f\n"
        "3:  cmp r2, r1\n"
        "    blo 4f\n"
        "    movs r2, r1\n"
        "4:  strh r2, [r6]\n"
        "    adds r6, #2\n"
        "    adds r4, #1\n"
        "    adds r5, #1\n"
        "    subs r7, #1\n"
        "    bne 1b\n"
        "    b .Lrow_return\n"
        "    .balign 4\n"
        ".Lrow_average:\n"
        "    pad_wait_straight r3, 2\n"
        "    pad_wait r3, r1, .Lrow_pad_average-2, 12, 0\n"
        "    movs r6, r0\n"
        "    movs r7, #8\n"
        "1:  ldrh r0, [r6]\n"
        "    ldrb r1, [r4]\n"
        "    adds r0, r0, r1\n"
        "    ldrb r1, [r5]\n"
        "    adds r0, r0, r1\n"
        "    movs r1, r0\n"
        "    subs r1, #48\n"
        "    lsrs r1, r1, #4\n"
        "    cmp r1, #45\n"
        "    bhs .Lrow_average_div\n"
        "    lsls r1, r0, #2\n"
        "    adds r1, r1, r0\n"
        "    lsls r2, r1, #4\n"
        "    adds r1, r1, r2\n"
        "    lsls r2, r0, #8\n"
        "    adds r1, r1, r2\n"
        "    lsls r1, r1, #1\n"
        "    adds r1, r1, r0\n"
        "    lsrs r0, r1, #11\n"
        "    lsrs r1, r0, #1\n"
        "    bcc 2f\n"
        "    pad_wait_straight r3, 3\n"
        "2:  pad_wait_straight r3, 2*.Lrow_third_loads\n"
        "    .rept .Lrow_third_nops\n"
        "    nop\n"
        "    .endr\n"
        "3:  ldrb r2, [r5]\n"
        "    strb r0, [r5]\n"
        "    ldrh r1, [r6]\n"
        "    strb r1, [r4]\n"
        "    lsls r3, r2, #1\n"
        "    adds r3, r3, r2\n"
        "    adds r3, r3, r0\n"
        "    asrs r3, r3, #2\n"
        "    strh r3, [r6]\n"
        "    adds r6, #2\n"
        "    adds r4, #1\n"
        "    adds r5, #1\n"
        "    subs r7, #1\n"
        "    bne 1b\n"
        "    b .Lrow_return\n"
        ".Lrow_average_div:\n"
        "    pad_wait_straight r3, 3\n"
        "    movs r1, #3\n"
        "    bl __aeabi_idivmod\n"
        "    b 3b\n"
        "    .ltorg\n");
}
#endif
