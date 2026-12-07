#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

#define ACK_WAIT_PASSES 37500u
#define PALM_REPORT_FIRST 59u
#define PALM_REPORT_LAST 1u
#define PALM_PULSE_DELAY 100u
#define REPORT_POINT_BYTES 5u
#define PAD_STRING(x) #x
#define PAD_STR(x) PAD_STRING(x)
#define PAD_PUB_ENTRY 0
#define PAD_PUB_HOOK_RET 3
#define PAD_PUB_TC 1
#define PAD_PUB_KEY 0
#define PAD_PUB_NO_KEY 0
#define PAD_PUB_KEY_LOW 1
#define PAD_PUB_GESTURE 1
#define PAD_PUB_WANT 0
#define PAD_PUB_PALM_MODE 0
#define PAD_PUB_PALM_HOLD 17
#define PAD_PUB_REPORT 1
#define PAD_PUB_PALM 13
#define PAD_PUB_RECAL 2
#define PAD_PUB_QUIET 0
#define PAD_PUB_NOT_SENT 8
#define PAD_PUB_NOT_QUIET 6
#define PAD_PUB_RELEASE 0
#define PAD_PUB_HIGH 1
#define PAD_PUB_LOW 1
#define PAD_PUB_HOOK_TC 0
#define PAD_PUB_HOOK_WANT 0
#define PAD_PUB_HOOK_KEY_LOW 4
#define PAD_PUB_HOOK_KEY 0
#define PAD_PUB_HOOK_QUIET 0
#define PAD_PUB_HOOK_RELEASE 0
#define PAD_PUB_HOOK_RECAL 1
#define PAD_PUB_HOOK_NOT_SENT 5
#define PAD_PUB_HOOK_NOT_QUIET 3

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

__attribute__((noinline, used)) static void ack_wait(void)
{
    uint16_t pass = 0;
    while (REPORT[0] != REPORT_ACK) {
        pass++;
        if (pass >= ACK_WAIT_PASSES)
            break;
    }
}

#ifdef HOST_TEST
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
        "    push {r4, r5, r6, r7, lr}\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_ENTRY) "\n"
        "    ldr r4, =0x20000ab2\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, #0\n"
        "    bne 50f\n"
        "    ldr r5, =cfg + 0x20\n"
        "    ldr r6, =0x20000064\n"
        "    ldr r0, =0x20000a23\n"
        "    ldrb r0, [r0]\n"
        "    cmp r0, #0\n"
        "    beq 3f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_TC) "\n"
        "2:  ldr r0, =0x20000a71\n"
        "    ldrb r0, [r0]\n"
        "    cmp r0, #0\n"
        "    bne 60f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_WANT) "\n"
        "    movs r0, #0x55\n"
        "    strb r0, [r6]\n"
        "    ldr r1, =0x20000002\n"
        "    ldrb r1, [r1]\n"
        "    cmp r1, #0\n"
        "    beq 10f\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, #0\n"
        "    bne 61f\n"
        "    cmp r1, #59\n"
        "    beq 30f\n"
        "    cmp r1, #1\n"
        "    beq 30f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_PALM_HOLD) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "30: ldr r1, =0x20000010\n"
        "    movs r0, #0xab\n"
        "    strb r0, [r1]\n"
        "    movs r2, #0\n"
        "    strb r2, [r1, #1]\n"
        "    strb r2, [r1, #2]\n"
        "    strb r2, [r1, #3]\n"
        "    strb r2, [r1, #4]\n"
        "    strb r2, [r1, #5]\n"
        "    strb r0, [r1, #6]\n"
        "    ldrb r1, [r5, #6]\n"
        "    movs r2, #1\n"
        "    lsls r2, r2, r1\n"
        "    ldr r3, =0x40001000\n"
        "    ldrb r1, [r3]\n"
        "    bics r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_PALM) "\n"
        "    movs r0, #100\n"
        "    bl rom_delay\n"
        "    ldrb r1, [r5, #6]\n"
        "    movs r2, #1\n"
        "    lsls r2, r2, r1\n"
        "    ldr r3, =0x40001000\n"
        "    ldrb r1, [r3]\n"
        "    orrs r1, r2\n"
        "    strb r1, [r3]\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "50: bl rom_publish_hook\n"
        "    cmp r0, #0\n"
        "    beq 51f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_RET) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "57: ldr r1, =0x20000002\n"
        "    ldrb r1, [r1]\n"
        "    cmp r1, #0\n"
        "    bne 58f\n"
        "    b 10f\n"
        "58: cmp r1, #59\n"
        "    beq 30b\n"
        "    cmp r1, #1\n"
        "    beq 30b\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_PALM_HOLD) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "51: ldr r5, =cfg + 0x20\n"
        "    ldr r6, =0x20000064\n"
        "    ldr r1, =0x20000a23\n"
        "    ldrb r0, [r1]\n"
        "    cmp r0, #0\n"
        "    beq 53f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_TC) "\n"
        "    adds r1, #0x4e\n"
        "    ldrb r0, [r1]\n"
        "    cmp r0, #0\n"
        "    bne 70f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_WANT) "\n"
        "    movs r0, #0x55\n"
        "    strb r0, [r6]\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, #0\n"
        "    beq 57b\n"
        "61: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_PALM_MODE) "\n"
        "10: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_REPORT) "\n"
        "    bl ack_wait\n"
        "    ldr r0, =0x20000aec\n"
        "    ldr r1, =0x20000010\n"
        "    str r1, [r0]\n"
        "    bl rom_report_build\n"
        "40: ldrb r0, [r4]\n"
        "    ldrb r1, [r5, #6]\n"
        "    movs r2, #1\n"
        "    lsls r2, r2, r1\n"
        "    ldr r3, =0x40001000\n"
        "    ldrb r1, [r3]\n"
        "    cmp r0, #0\n"
        "    bne 41f\n"
        "    bics r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_LOW) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "41: orrs r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HIGH) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "3:  ldr r0, =0x20000a66\n"
        "    ldrb r0, [r0]\n"
        "    ldrb r1, [r5, #8]\n"
        "    cmp r0, r1\n"
        "    blo 5f\n"
        "    ldr r0, =0x20000a60\n"
        "    ldrb r0, [r0]\n"
        "    lsls r0, r0, #24\n"
        "    bpl 4f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_KEY) "\n"
        "    b 2b\n"
        "4:  \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_NO_KEY) "\n"
        "    b 20f\n"
        "5:  \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_KEY_LOW) "\n"
        "    b 20f\n"
        "60: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_GESTURE) "\n"
        "20: ldrb r0, [r6, #1]\n"
        "    cmp r0, #0x55\n"
        "    beq 21f\n"
        "    ldrb r0, [r6]\n"
        "    cmp r0, #0x55\n"
        "    bne 23f\n"
        "    ldr r0, =0x20000a1d\n"
        "    ldrb r0, [r0]\n"
        "    cmp r0, #6\n"
        "    bne 24f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_QUIET) "\n"
        "    movs r0, #0\n"
        "    strb r0, [r6]\n"
        "    strb r0, [r6, #1]\n"
        "    ldr r1, =0x20000010\n"
        "    strb r0, [r1]\n"
        "    movs r2, #0xab\n"
        "    strb r2, [r1, #6]\n"
        "    strb r0, [r1, #5]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_RELEASE) "\n"
        "    b 40b\n"
        "21: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_RECAL) "\n"
        "    movs r0, #0\n"
        "    strb r0, [r6]\n"
        "    strb r0, [r6, #1]\n"
        "    ldr r1, =0x20000010\n"
        "    strb r0, [r1]\n"
        "    movs r2, #0xab\n"
        "    strb r2, [r1, #6]\n"
        "    strb r0, [r1, #5]\n"
        "    b 40b\n"
        "23: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_NOT_SENT) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "24: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_NOT_QUIET) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "54: subs r1, #6\n"
        "    ldrb r0, [r1]\n"
        "    lsls r0, r0, #24\n"
        "    bpl 70f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_KEY) "\n"
        "    adds r1, #0x11\n"
        "    ldrb r0, [r1]\n"
        "    cmp r0, #0\n"
        "    bne 70f\n"
        "    movs r0, #0x55\n"
        "    strb r0, [r6]\n"
        "    ldrb r0, [r4]\n"
        "    cmp r0, #0\n"
        "    bne 61b\n"
        "    b 57b\n"
        "53: adds r1, #0x43\n"
        "    ldrb r0, [r1]\n"
        "    ldrb r2, [r5, #8]\n"
        "    cmp r0, r2\n"
        "    bhs 54b\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_KEY_LOW) "\n"
        "70: ldrb r0, [r6, #1]\n"
        "    cmp r0, #0x55\n"
        "    beq 71f\n"
        "    ldrb r0, [r6]\n"
        "    cmp r0, #0x55\n"
        "    bne 73f\n"
        "    ldr r0, =0x20000a1d\n"
        "    ldrb r0, [r0]\n"
        "    cmp r0, #6\n"
        "    bne 74f\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_QUIET) "\n"
        "    movs r0, #0\n"
        "    strb r0, [r6]\n"
        "    strb r0, [r6, #1]\n"
        "    ldr r1, =0x20000010\n"
        "    strb r0, [r1]\n"
        "    movs r2, #0xab\n"
        "    strb r2, [r1, #6]\n"
        "    strb r0, [r1, #5]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_RELEASE) "\n"
        "    ldrb r0, [r4]\n"
        "    ldrb r1, [r5, #6]\n"
        "    movs r2, #1\n"
        "    lsls r2, r2, r1\n"
        "    ldr r3, =0x40001000\n"
        "    ldrb r1, [r3]\n"
        "    cmp r0, #0\n"
        "    bne 75f\n"
        "    bics r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_LOW) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "75: orrs r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HIGH) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "71: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_RECAL) "\n"
        "    movs r0, #0\n"
        "    strb r0, [r6]\n"
        "    strb r0, [r6, #1]\n"
        "    ldr r1, =0x20000010\n"
        "    strb r0, [r1]\n"
        "    movs r2, #0xab\n"
        "    strb r2, [r1, #6]\n"
        "    strb r0, [r1, #5]\n"
        "    ldrb r0, [r4]\n"
        "    ldrb r1, [r5, #6]\n"
        "    movs r2, #1\n"
        "    lsls r2, r2, r1\n"
        "    ldr r3, =0x40001000\n"
        "    ldrb r1, [r3]\n"
        "    cmp r0, #0\n"
        "    bne 76f\n"
        "    bics r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_LOW) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "76: orrs r1, r2\n"
        "    strb r1, [r3]\n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HIGH) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "73: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_NOT_SENT) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "74: \n"
        "    pad_cycles r7, " PAD_STR(PAD_PUB_HOOK_NOT_QUIET) "\n"
        "    pop {r4, r5, r6, r7, pc}\n"
        "    .ltorg\n");
}
#endif
