#ifndef CFG_H
#define CFG_H

#include <stdint.h>

#define CFG_SIZE 0x34cu
#define CFG_MARK_THRESHOLD 0x01u
#define CFG_ROWS 0x06u
#define CFG_ALT_CHANNELS 0x07u
#define CFG_WAKE_MASK 0x09u
#define CFG_SLOTS 0x0bu
#define CFG_TRACK_SLOW 0x1bu
#define CFG_TRACK_STEP 0x1cu
#define CFG_SECONDARY_SCAN 0x21u
#define CFG_INT_PIN 0x26u
#define CFG_KEY_REPORT 0x28u
#define CFG_TRACK_HOLD 0x2du
#define CFG_EDGE_X_NEAR 0x5bu
#define CFG_EDGE_Y_NEAR 0x5du
#define CFG_AFE_1088_LO 0x64u
#define CFG_AFE_108A_LO 0x65u
#define CFG_AFE_1088_HI 0x66u
#define CFG_AFE_GAIN_LO 0x67u
#define CFG_AFE_GAIN_HI 0x68u
#define CFG_IDLE_PERIOD 0x6au
#define CFG_TOUCHED_PERIOD 0x6bu
#define CFG_TRACK_YOUNG 0x8du
#define CFG_ROW_FILTER 0x98u
#define CFG_AFE_MODE_9C 0x9cu
#define CFG_MAX_X 0xa0u
#define CFG_MAX_Y 0xa2u
#define CFG_DEAD_BAND 0xaeu
#define CFG_NEG_MARK 0xb2u
#define CFG_CONVERSION_TIME 0xb4u
#define CFG_GESTURE_MASK 0x1f8u
#define CFG_LINEARITY_Y 0x200u
#define CFG_LINEARITY_X 0x220u
#define CFG_GESTURE_DIRS 0x232u
#define CFG_GESTURE_TEMPLATES 0x244u
#define CFG_GESTURE_CLASSES 0x320u

#ifdef HOST_TEST
extern uint8_t cfg[CFG_SIZE];
#else
extern const uint8_t cfg[CFG_SIZE];
#endif

static inline uint32_t cfg_u8(uint32_t offset)
{
    return ((const volatile uint8_t *)cfg)[offset];
}

static inline uint32_t cfg_u16(uint32_t offset)
{
    return cfg_u8(offset) | (cfg_u8(offset + 1) << 8);
}

static inline uint32_t cfg_u32(uint32_t offset)
{
    return cfg_u16(offset) | (cfg_u16(offset + 2) << 16);
}

static inline int32_t cfg_s16(uint32_t offset)
{
    return (int16_t)cfg_u16(offset);
}

#endif
