#include "app.h"
#include "cfg.h"
#include "hw.h"

#define EDGE_RATIO_SHIFT 7
#define EDGE_RATIO_MAX 127
#define EDGE_SPAN 256

static int32_t edge_offset(uint32_t axis, uint32_t far)
{
    uint32_t near_offset = axis != 0 ? CFG_EDGE_Y_NEAR : CFG_EDGE_X_NEAR;
    return (int8_t)cfg_u8(near_offset + far);
}

uint32_t cb_edge(uint32_t off_u8, uint32_t axis, const int16_t *peak, const int16_t *inner, uint32_t row, uint32_t col)
{
    (void)off_u8;
    PAD_CYCLES(13);
    int32_t magnitude = *inner < 0 ? -(int32_t)*inner : *inner;
    int32_t ratio = cb_div(magnitude << EDGE_RATIO_SHIFT, *peak);
    if (ratio > EDGE_RATIO_MAX)
        ratio = EDGE_RATIO_MAX;
    uint32_t far = axis != 0 ? row != 0 : col != 0;
    int32_t position = far ? EDGE_SPAN - ratio : ratio;
    position += edge_offset(axis, far);
    if (position < 0)
        return 0;
    if (position > EDGE_SPAN)
        return EDGE_SPAN;
    return (uint32_t)position;
}
