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

#ifdef HOST_TEST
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
    int near = count >= PROX_NEAR_NODES || (count >= PROX_KEEP_NODES && (state & PROX_KEEP_MASK) != 0);
    if (near || CAND_COUNT > 1) {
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
#else
__attribute__((naked)) void proximity(void)
{
    __asm volatile(
        "    push {r4, r5, r6, r7, lr}\n"
        "    ldr r4, =0x2000005b\n"
        "    ldr r2, =0x20000668\n"
        "    nop\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, #0\n"
        "    beq 9f\n"
        "    movs r1, #0\n"
        "    movs r5, #0\n"
        "    movs r6, #34\n"
        "    ldr r3, =cfg + 0x07\n"
        "    ldrb r0, [r3]\n"
        "    pad_cycles r7, 4\n"
        "    cmp r0, #0\n"
        "    beq 1f\n"
        "    movs r6, #26\n"
        "1:  pad_cycles r7, 8\n"
        "2:  nop\n"
        "    ldrh r7, [r2]\n"
        "    sxth r7, r7\n"
        "    cmp r7, #10\n"
        "    blt 3f\n"
        "    adds r1, #1\n"
        "    nop\n"
        "3:  adds r2, #2\n"
        "    subs r6, #1\n"
        "    nop\n"
        "    bne 2b\n"
        "    ldr r3, =0x20000066\n"
        "    cmp r1, #10\n"
        "    bhs 5f\n"
        "    cmp r1, #6\n"
        "    blo 4f\n"
        "    ldrb r0, [r4]\n"
        "    lsls r0, r0, #25\n"
        "    bne 5f\n"
        "4:  ldr r0, =0x20000a1f\n"
        "    nop\n"
        "    ldrb r0, [r0]\n"
        "    cmp r0, #1\n"
        "    bls 7f\n"
        "5:  ldrb r0, [r4]\n"
        "    cmp r0, #0x80\n"
        "    bne 6f\n"
        "    movs r5, #1\n"
        "6:  movs r0, #0x81\n"
        "    strb r0, [r4]\n"
        "    movs r0, #20\n"
        "    strb r0, [r3]\n"
        "    b 10f\n"
        "7:  ldrb r0, [r3]\n"
        "    cmp r0, #0\n"
        "    beq 8f\n"
        "    subs r0, #1\n"
        "    strb r0, [r3]\n"
        "    b 10f\n"
        "8:  ldrb r0, [r4]\n"
        "    cmp r0, #0x81\n"
        "    bne 11f\n"
        "    movs r5, #1\n"
        "11: movs r0, #0x80\n"
        "    strb r0, [r4]\n"
        "10: cmp r5, #0\n"
        "    beq 9f\n"
        "    ldr r6, =0x40001000\n"
        "    ldrb r0, [r6]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r1, #1\n"
        "    lsls r1, r2\n"
        "    bics r0, r1\n"
        "    strb r0, [r6]\n"
        "    movs r0, #40\n"
        "    bl rom_delay\n"
        "    ldrb r0, [r6]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r1, #1\n"
        "    lsls r1, r2\n"
        "    orrs r0, r1\n"
        "    nop\n"
        "    nop\n"
        "    strb r0, [r6]\n"
        "9:  nop\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .ltorg\n");
}
#endif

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
    if (GESTURE_STATE == 0) {
        PAD_NOPS(1);
        return;
    }
    uint32_t mask = cfg_u32(CFG_GESTURE_MASK);
    if (mask == 0)
        return;
    uint32_t code = (uint8_t)rom_gesture();
    if (code == GESTURE_WAKE)
        gesture_wake();
    else if (code != GESTURE_NONE && code != GESTURE_UNKNOWN && gesture_enabled(mask, code))
        GESTURE_STATE = 0;
}
