#include "app.h"
#include "cfg.h"
#include "ram.h"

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
