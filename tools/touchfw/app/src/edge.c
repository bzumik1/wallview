#include "app.h"
#include "cfg.h"
#include "hw.h"

#ifdef HOST_TEST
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
#else
__attribute__((naked)) uint32_t cb_edge(uint32_t off_u8, uint32_t axis, const int16_t *peak, const int16_t *inner,
                                        uint32_t row, uint32_t col)
{
    __asm volatile(
        "    push {r4, r5, r6, r7, lr}\n"
        "    sub sp, #12\n"
        "    str r1, [sp, #8]\n"
        "    nop\n"
        "    nop\n"
        "    nop\n"
        "    movs r5, #0\n"
        "    ldrsh r0, [r3, r5]\n"
        "    asrs r1, r0, #31\n"
        "    eors r0, r1\n"
        "    subs r0, r0, r1\n"
        "    lsls r0, r0, #7\n"
        "    ldrsh r1, [r2, r5]\n"
        "    bl cb_div\n"
        "    cmp r0, #127\n"
        "    blt 1f\n"
        "    movs r0, #127\n"
        "1:  movs r1, #1\n"
        "    lsls r1, r1, #8\n"
        "    str r1, [sp, #4]\n"
        "    subs r2, r1, r0\n"
        "    movs r7, #0x5d\n"
        "    movs r6, #0x5b\n"
        "    add r3, sp, #36\n"
        "    add r4, sp, #32\n"
        "    ldr r1, [sp, #8]\n"
        "    cmp r1, #0\n"
        "    beq 5f\n"
        "    mov r3, r4\n"
        "    mov r6, r7\n"
        "    nop\n"
        "2:  ldr r4, =cfg\n"
        "    adds r6, r4, r6\n"
        "    adds r4, r6, #1\n"
        "    ldr r3, [r3]\n"
        "    cmp r3, #0\n"
        "    bne 3f\n"
        "    mov r2, r0\n"
        "3:  bne 4f\n"
        "    mov r4, r6\n"
        "4:  ldrsb r0, [r4, r5]\n"
        "    adds r0, r2, r0\n"
        "    asrs r2, r0, #31\n"
        "    bics r0, r2\n"
        "    cmp r0, #255\n"
        "    ble 6f\n"
        "    ldr r0, [sp, #4]\n"
        "6:  add sp, #12\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "5:  nop\n"
        "    nop\n"
        "    b 2b\n"
        "    .ltorg\n");
}
#endif
