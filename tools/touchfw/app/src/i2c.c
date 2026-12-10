#include "app.h"
#include "ram.h"
#include "rom.h"

#ifdef HOST_TEST
#define EVENT_MASK 0xcfu
#define EVENT_BYTE_RECEIVED 1u
#define EVENT_BYTE_REQUESTED 5u
#define EVENT_ADDRESS_MATCH 9u
#define ANSWER_STOP 0x00u
#define ANSWER_CONTINUE 0x10u
#define ANSWER_SEND 0x14u
#define INDEX_SENTINEL 0xffffu
#define INDEX_CAP 0x51u
#define FILLER 0xa5u
#define COUNTER_CHECK_SEED 0xa5u
#define WINDOW_D1F0_BASE 0x1de0u
#define WINDOW_D220_BASE 0x1dc0u
#define COMMAND_HALT 0xd10eu

static void advance_index(uint32_t next)
{
    I2C_INDEX = next;
    if (next >= INDEX_CAP)
        I2C_INDEX = INDEX_SENTINEL;
}

static void send_next_byte(uint32_t base, uint32_t index)
{
    if (index == INDEX_SENTINEL) {
        I2C_DATA = FILLER;
    } else {
        I2C_DATA = MEM8(base + index);
        advance_index(index + 1);
    }
    I2C_EVENT = ANSWER_SEND;
}

static void store_data_byte(uint32_t base, uint32_t index)
{
    if (index == INDEX_SENTINEL)
        return;
    MEM8(base + index) = (uint8_t)I2C_DATA;
    advance_index(I2C_INDEX + 1);
}

static void snapshot_frame_counter(void)
{
    I2C_INDEX = REPORT_COUNTER;
    uint32_t count = FRAME_COUNTER;
    volatile uint8_t *block = &REPORT[REPORT_COUNTER];
    block[0] = (uint8_t)(count >> 24);
    block[1] = (uint8_t)(count >> 16);
    block[2] = (uint8_t)(count >> 8);
    block[3] = (uint8_t)count;
    uint32_t check = block[0];
    check += block[1];
    check += block[2];
    check += block[3];
    check += COUNTER_CHECK_SEED;
    REPORT[REPORT_CHECK_HI] = (uint8_t)(check >> 8);
    REPORT[REPORT_CHECK_LO] = (uint8_t)check;
}

static void run_command(uint32_t reg)
{
    rom_d1xx_dispatch(reg & 0xffu);
    if (reg == COMMAND_HALT) {
        rom_timer_load(1);
        TICK = TICK_WATCHDOG_STOP;
        HALT_FLAG = 1;
    }
}

static void select_window(uint32_t index, uint32_t base)
{
    I2C_INDEX = index;
    I2C_BASE = base;
}

static void decode_register(uint32_t reg)
{
    if (reg - 0xd100u <= 0x20u)
        run_command(reg);
    else if (reg == 0xd040u)
        snapshot_frame_counter();
    else if (reg - 0xd1f0u <= 0x23u)
        select_window(reg - 0xd1f0u, WINDOW_D1F0_BASE);
    else if (reg - 0xd220u <= 0x20u)
        select_window(reg - 0xd220u, WINDOW_D220_BASE);
    else if (reg - 0xd000u <= 0x50u) {
            I2C_INDEX = reg - 0xd000u;
    }
    else
        I2C_INDEX = INDEX_SENTINEL;
}

static void byte_received(uint32_t base, uint32_t index)
{
    uint8_t count = I2C_BYTE_COUNT;
    if (count >= 2) {
        store_data_byte(base, index);
    } else if (count == 0) {
        uint32_t report = REPORT_ADDRESS;
        __asm("" : "+r"(report));
        I2C_BASE = report;
        I2C_INDEX = I2C_DATA;
    } else {
        decode_register((uint16_t)((index << 8) + I2C_DATA));
    }
    I2C_BYTE_COUNT = (uint8_t)(I2C_BYTE_COUNT + 1);
    I2C_EVENT = ANSWER_CONTINUE;
}

static void address_matched(uint32_t base, uint32_t index)
{
    I2C_BYTE_COUNT = 0;
    if (I2C_DATA & 1u) {
            send_next_byte(base, index);
    } else {
            I2C_EVENT = ANSWER_CONTINUE;
    }
}

static void i2c_slave(void)
{
    uint32_t event = I2C_EVENT & EVENT_MASK;
    uint32_t base = I2C_BASE;
    uint32_t index = I2C_INDEX;

    if (event == EVENT_BYTE_RECEIVED)
        byte_received(base, index);
    else if (event == EVENT_BYTE_REQUESTED)
        send_next_byte(base, index);
    else if (event == EVENT_ADDRESS_MATCH)
        address_matched(base, index);
    else
        I2C_EVENT = ANSWER_STOP;
}

void irq4_i2c(void)
{
    if (FLAGS & FLAG_I2C_POLLED) {
        FLAGS |= FLAG_I2C_EVENT;
        I2C_CONTROL &= (uint16_t)~I2C_CONTROL_IRQ_ENABLE;
        return;
    }
    i2c_slave();
}
#else
__attribute__((naked)) void irq4_i2c(void)
{
    __asm volatile(
        "    push {r4, lr}\n"
        "    ldr r0, =0x20000ab0\n"
        "    nop\n"
        "    ldrb r1, [r0]\n"
        "    lsls r1, r1, #25\n"
        "    bpl 1f\n"
        "    ldrb r1, [r0]\n"
        "    movs r2, #0x80\n"
        "    orrs r1, r2\n"
        "    strb r1, [r0]\n"
        "    ldr r0, =0x40002002\n"
        "    ldrh r1, [r0]\n"
        "    bics r1, r2\n"
        "    strh r1, [r0]\n"
        "    pop {r4, pc}\n"
        "1:  push {r5, r6, r7}\n"
        "    ldr r4, =0x40002000\n"
        "    ldr r5, =0x20000a20\n"
        "    ldr r7, =0xffff\n"
        "    push {r1, r2}\n"
        "    ldrh r3, [r4, #4]\n"
        "    movs r2, #0xcf\n"
        "    ands r3, r2\n"
        "    pop {r1, r2}\n"
        "    push {r0, r1, r2, r3}\n"
        "    pop {r0, r1, r2, r3}\n"
        "    ldr r6, [r0, #0x3c]\n"
        "    ldr r1, [r5, #8]\n"
        "    cmp r3, #1\n"
        "    beq 3f\n"
        "    cmp r3, #5\n"
        "    beq 2f\n"
        "    movs r2, #0\n"
        "    cmp r3, #9\n"
        "    bne 20f\n"
        "    strb r2, [r5, #5]\n"
        "    ldrh r2, [r4, #6]\n"
        "    lsls r2, r2, #31\n"
        "    bne 2f\n"
        "    movs r2, #0x10\n"
        "    strh r2, [r4, #4]\n"
        "    b 9f\n"
        "2:  cmp r1, r7\n"
        "    bne 21f\n"
        "    movs r2, #0xa5\n"
        "    strh r2, [r4, #6]\n"
        "    b 22f\n"
        "21: ldrb r2, [r6, r1]\n"
        "    strh r2, [r4, #6]\n"
        "    adds r1, r1, #1\n"
        "    str r1, [r5, #8]\n"
        "    cmp r1, #0x51\n"
        "    blo 22f\n"
        "    str r7, [r5, #8]\n"
        "22: movs r2, #0x14\n"
        "    strh r2, [r4, #4]\n"
        "    b 9f\n"
        "3:  ldrb r3, [r5, #5]\n"
        "    cmp r3, #2\n"
        "    bhs 7f\n"
        "    cmp r3, #0\n"
        "    bne 4f\n"
        "    ldr r1, =0x20000010\n"
        "    str r1, [r0, #0x3c]\n"
        "    ldrh r1, [r4, #6]\n"
        "    str r1, [r5, #8]\n"
        "    b 8f\n"
        "4:  ldrh r3, [r4, #6]\n"
        "    lsls r1, r1, #8\n"
        "    adds r1, r1, r3\n"
        "    uxth r6, r1\n"
        "    movs r1, #0xd1\n"
        "    lsls r1, r1, #8\n"
        "    subs r1, r6, r1\n"
        "    cmp r1, #0x20\n"
        "    bhi 5f\n"
        "    uxtb r0, r6\n"
        "    bl rom_d1xx_dispatch\n"
        "    ldr r0, =0xd10e\n"
        "    cmp r6, r0\n"
        "    bne 8f\n"
        "    movs r0, #1\n"
        "    bl rom_timer_load\n"
        "    ldr r1, =0x20000aa0\n"
        "    movs r0, #0x18\n"
        "    strb r0, [r1]\n"
        "    ldr r1, =0x2000006c\n"
        "    movs r0, #1\n"
        "    strb r0, [r1]\n"
        "    b 8f\n"
        "5:  ldr r1, =0xd040\n"
        "    nop\n"
        "    cmp r6, r1\n"
        "    bne 6f\n"
        "    uxtb r1, r6\n"
        "    str r1, [r5, #8]\n"
        "    ldr r0, =0x2000000c\n"
        "    ldr r1, [r0]\n"
        "    ldr r0, =0x20000050\n"
        "    lsrs r2, r1, #24\n"
        "    nop\n"
        "    strb r2, [r0]\n"
        "    lsrs r2, r1, #16\n"
        "    strb r2, [r0, #1]\n"
        "    lsrs r2, r1, #8\n"
        "    strb r2, [r0, #2]\n"
        "    strb r1, [r0, #3]\n"
        "    ldrb r1, [r0]\n"
        "    ldrb r2, [r0, #1]\n"
        "    adds r1, r1, r2\n"
        "    ldrb r2, [r0, #2]\n"
        "    ldrb r3, [r0, #3]\n"
        "    adds r2, r2, r3\n"
        "    adds r1, r1, r2\n"
        "    adds r1, #0xa5\n"
        "    lsrs r2, r1, #8\n"
        "    strb r2, [r0, #4]\n"
        "    strb r1, [r0, #5]\n"
        "    b 8f\n"
        "6:  ldr r1, =0xffff2e10\n"
        "    adds r1, r6, r1\n"
        "    cmp r1, #0x23\n"
        "    bhi 61f\n"
        "    str r1, [r5, #8]\n"
        "    movs r2, #0xef\n"
        "    lsls r2, r2, #5\n"
        "    str r2, [r0, #0x3c]\n"
        "    b 8f\n"
        "61: ldr r1, =0xffff2de0\n"
        "    nop\n"
        "    adds r1, r6, r1\n"
        "    cmp r1, #0x20\n"
        "    bhi 62f\n"
        "    str r1, [r5, #8]\n"
        "    movs r2, #0x77\n"
        "    lsls r2, r2, #6\n"
        "    str r2, [r0, #0x3c]\n"
        "    b 8f\n"
        "62: movs r1, #0xd\n"
        "    lsls r1, r1, #12\n"
        "    subs r1, r6, r1\n"
        "    cmp r1, #0x50\n"
        "    bhi 63f\n"
        "    str r1, [r5, #8]\n"
        "    b 8f\n"
        "20: b 10f\n"
        "63: str r7, [r5, #8]\n"
        "    b 8f\n"
        "7:  cmp r1, r7\n"
        "    beq 8f\n"
        "    ldrh r2, [r4, #6]\n"
        "    strb r2, [r6, r1]\n"
        "    ldr r1, [r5, #8]\n"
        "    adds r1, r1, #1\n"
        "    str r1, [r5, #8]\n"
        "    cmp r1, #0x51\n"
        "    blo 8f\n"
        "    str r7, [r5, #8]\n"
        "8:  ldrb r0, [r5, #5]\n"
        "    adds r0, r0, #1\n"
        "    strb r0, [r5, #5]\n"
        "    movs r0, #0x10\n"
        "    strh r0, [r4, #4]\n"
        "    b 9f\n"
        "10: strh r2, [r4, #4]\n"
        "    pad_cycles r2, 3\n"
        "9:  pad_cycles r2, 3\n"
        "    pop {r5, r6, r7}\n"
        "    pop {r4, pc}\n"
        "    .ltorg\n");
}
#endif
