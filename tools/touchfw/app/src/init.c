#include "app.h"
#include "cfg.h"
#include "ram.h"
#include "rom.h"

typedef void (*handler_t)(void);

__attribute__((section(".vectors"), used)) const handler_t vectors[21] = {
    [0] = (handler_t)STACK_TOP,
    [1] = reset_handler,
    [3] = hardfault_handler,
    [16] = irq_spin,
    [17] = irq1_tick,
    [18] = irq2_gpio,
    [19] = irq3_afe,
    [20] = irq4_i2c,
};

static void zero_words(uint32_t start, uint32_t end)
{
    for (uint32_t address = start; address < end; address += 4)
        MEM32(address) = 0;
}

static void set_table_pointers(void)
{
    CFG_PTR = (uint32_t)cfg;
    TAB_GESTURE_DIRS = (uint32_t)&cfg[CFG_GESTURE_DIRS];
    TAB_GESTURE_TEMPLATES = (uint32_t)&cfg[CFG_GESTURE_TEMPLATES];
    TAB_GESTURE_CLASSES = (uint32_t)&cfg[CFG_GESTURE_CLASSES];
    TAB_LINEARITY_Y = (uint32_t)&cfg[CFG_LINEARITY_Y];
    TAB_LINEARITY_X = (uint32_t)&cfg[CFG_LINEARITY_X];
    I2C_BASE = REPORT_ADDRESS;
}

static void set_callbacks(void)
{
    CB_DIV = (uint32_t)cb_div;
    CB_MOD = (uint32_t)cb_mod;
    CB_EDGE = (uint32_t)cb_edge;
    CB_ROW = (uint32_t)cb_row;
    CB_AFE = (uint32_t)cb_afe_loader;
}

static void init_app_variables(void)
{
    ROW_SPREAD = 0;
    PALM_HOLDOFF = 0;
    NOISE_FLAG3 = 0;
    UNUSED4 = 0;
    RAISED_FRAMES = 0;
    NO_CAND_FRAMES = 0;
    FRAME_COUNTER = 0;
    NEG_PEAK = 1000;
}

static void init_status_bytes(void)
{
    REPORT[REPORT_CHIP_TYPE] = 0xa8;
    REPORT[REPORT_PROXIMITY] = 0;
    REPORT[REPORT_STATUS_D046] = 2;
    REPORT[REPORT_CHECK_LO] = 3;
}

static void int_pin_init(void)
{
    uint8_t mask = (uint8_t)(1u << cfg_u8(CFG_INT_PIN));

    GPIO_PORT(2) &= (uint8_t)~mask;
    GPIO_PORT(1) &= (uint8_t)~mask;
    INT_PORT |= mask;
    GPIO_PORT(4) |= mask;
    GPIO_PORT(5) &= (uint8_t)~mask;
    GPIO_PORT(3) |= mask;
}

static void i2c_vars_init(void)
{
    REPORT_SENT = 0;
    RECAL_MARK = 0;
    PROX_HOLD = 0;
    FRAME_COUNTER2 = 0;
    HALT_FLAG = 0;
    REPORT[REPORT_PROXIMITY] = 0;
}

void app_init(void)
{
    set_table_pointers();
    set_callbacks();
    init_app_variables();
    AFE_REG_1036 = 0xf0;
    init_status_bytes();
    rom_slots_init();
    rom_state_reset();
    rom_timer_load(60);
    rom_i2c_init();
    rom_clock_afe_init();
    int_pin_init();
    rom_nvic_init();
    i2c_vars_init();
}

void reset_handler(void)
{
    zero_words(APP_RAM_START, APP_RAM_END);
    zero_words(ROM_RAM_START, ROM_RAM_END);
    app_init();
    mode_loop();
}
