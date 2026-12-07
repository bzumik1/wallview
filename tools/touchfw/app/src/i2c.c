#include "app.h"
#include "ram.h"
#include "rom.h"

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
    PAD_NOPS(3);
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
    PAD_NOPS(1);
    MEM8(base + index) = (uint8_t)I2C_DATA;
    advance_index(I2C_INDEX + 1);
}

static void snapshot_frame_counter(void)
{
    PAD_NOPS(3);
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
        PAD_NOPS(1);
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
        PAD_NOPS(3);
        send_next_byte(base, index);
    } else {
        PAD_NOPS(5);
        I2C_EVENT = ANSWER_CONTINUE;
    }
}

void i2c_slave(void)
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
