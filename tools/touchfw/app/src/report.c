#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

#define ACK_WAIT_PASSES 37500u
#define PALM_REPORT_FIRST 59u
#define PALM_REPORT_LAST 1u
#define PALM_PULSE_DELAY 100u
#define REPORT_POINT_BYTES 5u
void int_level(int high)
{
    uint8_t mask = (uint8_t)(1u << cfg_u8(CFG_INT_PIN));
    if (high)
        INT_PORT |= mask;
    else
        INT_PORT &= (uint8_t)~mask;
}

#ifdef HOST_TEST
void int_release(uint32_t mode)
{
    if (mode == MODE_NORMAL)
        int_level(1);
    else if (mode == MODE_INVERTED_INT)
        int_level(0);
}
#else
__attribute__((naked)) void int_release(uint32_t mode)
{
    __asm volatile(
        "    cmp r0, #0\n"
        "    bne 1f\n"
        "    ldr r1, =cfg + 0x26\n"
        "    ldrb r1, [r1]\n"
        "    movs r2, #1\n"
        "    lsls r2, r1\n"
        "    ldr r1, =0x40001000\n"
        "    ldrb r0, [r1]\n"
        "    orrs r0, r2\n"
        "    strb r0, [r1]\n"
        "    bx lr\n"
        "1:  cmp r0, #2\n"
        "    bne 2f\n"
        "    ldr r1, =cfg + 0x26\n"
        "    ldrb r1, [r1]\n"
        "    movs r2, #1\n"
        "    lsls r2, r1\n"
        "    ldr r1, =0x40001000\n"
        "    ldrb r0, [r1]\n"
        "    bics r0, r2\n"
        "    strb r0, [r1]\n"
        "    bx lr\n"
        "2:  nop\n"
        "    bx lr\n"
        "    .ltorg\n");
}
#endif

#ifdef HOST_TEST
__attribute__((noinline, used)) static void ack_wait(void)
{
    uint16_t pass = 0;
    while (REPORT[0] != REPORT_ACK) {
        pass++;
        if (pass >= ACK_WAIT_PASSES)
            break;
    }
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
    REPORT[6] = REPORT_ACK;
    REPORT[5] = 0;
    int_signal();
}

static int report_wanted(void)
{
    int key_event = KEY_COUNT >= cfg_u8(CFG_KEY_REPORT) && (KEY_STATE & KEY_ACTIVE) != 0;
    return (TOUCH_COUNT != 0 || key_event) && GESTURE_STATE == 0;
}

static void send_palm_report(void)
{
    REPORT[0] = REPORT_ACK;
    for (uint32_t i = 1; i <= REPORT_POINT_BYTES; i++)
        REPORT[i] = 0;
    REPORT[6] = REPORT_ACK;
    int_level(0);
    rom_delay(PALM_PULSE_DELAY);
    int_level(1);
}

static void send_report(void)
{
    uint32_t palm = PALM_HOLDOFF;
    if (palm != 0 && MODE == MODE_NORMAL) {
        if (palm == PALM_REPORT_FIRST || palm == PALM_REPORT_LAST)
            send_palm_report();
        return;
    }
    ack_wait();
    I2C_BASE = REPORT_ADDRESS;
    rom_report_build();
    int_signal();
}

void publish(void)
{
    if (MODE != MODE_NORMAL && rom_publish_hook() != 0)
        return;
    if (report_wanted()) {
        REPORT_SENT = MARKER_RELEASE;
        send_report();
        return;
    }
    if (release_due())
        send_release();
}
#else
__attribute__((naked)) void publish(void)
{
    __asm volatile(
        "    .balign 16\n"
        "    push {r4, r5, r6, r7, lr}\n"
        "    ldr r4, =0x20000ab0\n"
        "    nop\n"
        "    nop\n"
        "    ldrb r0, [r4, #2]\n"
        "    cmp r0, #0\n"
        "    beq 1f\n"
        "    bl rom_publish_hook\n"
        "    cmp r0, #0\n"
        "    bne 9f\n"
        "1:  ldr r5, =0x40001000\n"
        "    ldr r6, =0x20000064\n"
        "    ldr r0, =0x20000a23\n"
        "    mov r7, r6\n"
        "    ldrb r0, [r0]\n"
        "    subs r7, #0x54\n"
        "    nop\n"
        "    nop\n"
        "    cmp r0, #0\n"
        "    bne 2f\n"
        "    ldr r2, =0x20000a60\n"
        "    ldr r1, =cfg + 0x28\n"
        "    nop\n"
        "    ldrb r0, [r2, #6]\n"
        "    ldrb r1, [r1]\n"
        "    cmp r0, r1\n"
        "    blo 3f\n"
        "    ldrb r0, [r2]\n"
        "    lsls r0, r0, #24\n"
        "    bpl 3f\n"
        "2:  ldr r0, =0x20000a71\n"
        "    nop\n"
        "    ldrb r0, [r0]\n"
        "    cmp r0, #0\n"
        "    beq 5f\n"
        "3:  ldr r2, =0x20000a1d\n"
        "    ldrb r0, [r6, #1]\n"
        "    cmp r0, #0x55\n"
        "    beq 4f\n"
        "    ldrb r0, [r6]\n"
        "    cmp r0, #0x55\n"
        "    bne 9f\n"
        "    ldrb r0, [r2]\n"
        "    cmp r0, #6\n"
        "    bne 9f\n"
        "4:  movs r0, #0\n"
        "    strb r0, [r6]\n"
        "    strb r0, [r6, #1]\n"
        "    strb r0, [r7]\n"
        "    movs r1, #0xab\n"
        "    strb r1, [r7, #6]\n"
        "    strb r0, [r7, #5]\n"
        "    ldrb r0, [r4, #2]\n"
        "    cmp r0, #0\n"
        "    bne 8f\n"
        "    ldrb r1, [r5]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r0, #1\n"
        "    lsls r0, r2\n"
        "    bics r1, r0\n"
        "    strb r1, [r5]\n"
        "9:  nop\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "8:  ldrb r1, [r5]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r0, #1\n"
        "    lsls r0, r2\n"
        "    orrs r1, r0\n"
        "    strb r1, [r5]\n"
        "    nop\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "5:  movs r0, #0x55\n"
        "    ldr r1, =0x20000002\n"
        "    strb r0, [r6]\n"
        "    nop\n"
        "    nop\n"
        "    ldrb r1, [r1]\n"
        "    cmp r1, #0\n"
        "    beq 6f\n"
        "    ldrb r0, [r4, #2]\n"
        "    cmp r0, #0\n"
        "    bne 6f\n"
        "    cmp r1, #59\n"
        "    beq 7f\n"
        "    cmp r1, #1\n"
        "    bne 9b\n"
        "7:  movs r0, #0xab\n"
        "    strb r0, [r7]\n"
        "    movs r2, #0\n"
        "    strb r2, [r7, #1]\n"
        "    strb r2, [r7, #2]\n"
        "    strb r2, [r7, #3]\n"
        "    strb r2, [r7, #4]\n"
        "    strb r2, [r7, #5]\n"
        "    strb r0, [r7, #6]\n"
        "    ldrb r1, [r5]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r0, #1\n"
        "    lsls r0, r2\n"
        "    bics r1, r0\n"
        "    nop\n"
        "    strb r1, [r5]\n"
        "    movs r0, #100\n"
        "    bl rom_delay\n"
        "    ldrb r1, [r5]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r0, #1\n"
        "    lsls r0, r2\n"
        "    orrs r1, r0\n"
        "    strb r1, [r5]\n"
        "    nop\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .global ack_wait\n"
        "    .type ack_wait, %function\n"
        "    .thumb_func\n"
        "6:\n"
        "ack_wait:\n"
        "    ldr r0, =37500\n"
        "    nop\n"
        "10: ldrb r1, [r7]\n"
        "    cmp r1, #0xab\n"
        "    beq 11f\n"
        "    subs r0, #1\n"
        "    nop\n"
        "    nop\n"
        "    bne 10b\n"
        "    .size ack_wait, . - ack_wait\n"
        "11: str r7, [r4, #0x3c]\n"
        "    bl rom_report_build\n"
        "    ldrb r0, [r4, #2]\n"
        "    cmp r0, #0\n"
        "    bne 12f\n"
        "    ldrb r1, [r5]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r0, #1\n"
        "    lsls r0, r2\n"
        "    bics r1, r0\n"
        "    strb r1, [r5]\n"
        "    nop\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "12: ldrb r1, [r5]\n"
        "    ldr r2, =cfg + 0x26\n"
        "    ldrb r2, [r2]\n"
        "    movs r0, #1\n"
        "    lsls r0, r2\n"
        "    orrs r1, r0\n"
        "    strb r1, [r5]\n"
        "    nop\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .ltorg\n");
}
#endif
