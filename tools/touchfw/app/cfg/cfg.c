#include "cfg.h"

#define S8(v) ((uint8_t)(int8_t)(v))
#define B16(o, v) [(o)] = (uint8_t)((uint32_t)(v) & 0xffu), [(o) + 1] = (uint8_t)(((uint32_t)(v) >> 8) & 0xffu)
#define B32(o, v) B16((o), (uint32_t)(v) & 0xffffu), B16((o) + 2, (uint32_t)(v) >> 16)
#define PAIR(o, x, y) [(o)] = S8(x), [(o) + 1] = S8(y)

#define PIN_11 0x40001011u
#define PIN_15 0x40001015u
#define PIN_19 0x40001019u
#define PIN_1D 0x4000101du
#define PIN_21 0x40001021u
#define PIN_25 0x40001025u
#define PIN_29 0x40001029u
#define TX_PINS 0xc8u
#define RX_PINS 0x128u
#define RX_CHANNELS 0x150u
#define ALT_PINS 0x178u
#define ALT_CHANNELS 0x188u
#define CHANNEL(n) (0x40001040u + 4u * (n))
#define GESTURE_MASK 0x1f8u

#ifdef CFG_S
#define DEAD_BAND 0
#define NEG_MARK (-40)
#else
#define DEAD_BAND 64
#define NEG_MARK (-12)
#endif

__attribute__((section(".cfg"), used, aligned(4))) const uint8_t cfg[CFG_SIZE] = {
    [0x00] = 37, [0x01] = 12, [0x02] = 40, [0x03] = 13, [0x04] = 8, [0x05] = 8, [0x06] = 13, [0x07] = 0,
    [0x08] = 2, [0x09] = 2, [0x0a] = 64, [0x0b] = 6, [0x0c] = 0, [0x0d] = 0, [0x0e] = 1, [0x0f] = 1,
    [0x10] = 8, [0x11] = 8, [0x12] = 16, [0x13] = 0x85, [0x14] = 29, [0x15] = 14, [0x16] = 7, [0x17] = 3,
    [0x18] = 10, [0x19] = 30, [0x1a] = 100, [0x1b] = 40, [0x1c] = 150, [0x1d] = 30, [0x1e] = 8, [0x1f] = 2,
    [0x20] = 22, [0x21] = 0, [0x22] = 0, [0x23] = 0, [0x24] = 16, [0x25] = 6, [0x26] = 2, [0x27] = 0,
    [0x28] = 6, [0x29] = 4, [0x2a] = 20, [0x2b] = 20, [0x2c] = 10, [0x2d] = 5, [0x2e] = 40, [0x2f] = 30,
    [0x30] = 60, [0x31] = 100,

    [0x32] = 2, [0x33] = 4, [0x34] = 8, [0x35] = 1, [0x36] = 2, [0x37] = 4, [0x38] = 8, [0x39] = 1,
    [0x3a] = 4, [0x3b] = 8, [0x3c] = 1, [0x3d] = 2, [0x3e] = 4, [0x3f ... 0x49] = 1,
    [0x4a] = 2, [0x4b] = 4, [0x4c] = 8, [0x4d] = 1, [0x4e] = 2, [0x4f] = 4, [0x50] = 8, [0x51] = 1,
    [0x52] = 1, [0x53] = 1, [0x54 ... 0x57] = 1,

    [0x58] = S8(-40), [0x59] = S8(-30), [0x5a] = S8(-10), [0x5b] = S8(10), [0x5c] = S8(-10), [0x5d] = S8(10),
    [0x5e] = S8(-10), [0x5f] = 0, [0x60] = 1, [0x61] = 0, [0x62] = 1, [0x63] = 2,

    [0x64] = 6, [0x65] = 4, [0x66] = 20, [0x67] = 10, [0x68] = 12, [0x69] = 0, [0x6a] = 12, [0x6b] = 9,
    [0x6c] = 1, [0x6d] = 2, [0x6e] = 2, [0x6f ... 0x86] = 20,

    [0x87] = 60, [0x88] = 60, [0x89] = 80, [0x8a] = 0, [0x8b] = S8(20), [0x8c] = 200, [0x8d] = 20, [0x8e] = 0,
    [0x8f] = 1, [0x90] = 132, [0x91] = 3, [0x92] = 2, [0x93] = 2, [0x94] = 90, [0x95] = 0, [0x96] = 0x5a,
    [0x97] = 1, [0x98] = 2, [0x99] = 6, [0x9a] = 1, [0x9b] = 1, [0x9c] = 0, [0x9d ... 0x9f] = 0,

    B16(0xa0, 480), B16(0xa2, 480), B16(0xa4, 180), B16(0xa6, 8), B16(0xa8, 400), B16(0xaa, 257),
    B16(0xac, 160), B16(0xae, DEAD_BAND), B16(0xb0, 0), B16(0xb2, NEG_MARK), B16(0xb4, 339), B16(0xb6, 259),
    [0xb8 ... 0xbf] = 0, B32(0xc0, 15360), B32(0xc4, 9452),

    B32(TX_PINS + 0x00, PIN_11), B32(TX_PINS + 0x04, PIN_11), B32(TX_PINS + 0x08, PIN_11),
    B32(TX_PINS + 0x0c, PIN_15), B32(TX_PINS + 0x10, PIN_15), B32(TX_PINS + 0x14, PIN_15),
    B32(TX_PINS + 0x18, PIN_15), B32(TX_PINS + 0x1c, PIN_19), B32(TX_PINS + 0x20, PIN_25),
    B32(TX_PINS + 0x24, PIN_25), B32(TX_PINS + 0x28, PIN_29), B32(TX_PINS + 0x2c, PIN_29),
    B32(TX_PINS + 0x30, PIN_29), B32(TX_PINS + 0x34, PIN_11), B32(TX_PINS + 0x38, PIN_11),
    B32(TX_PINS + 0x3c, PIN_11), B32(TX_PINS + 0x40, PIN_11), B32(TX_PINS + 0x44, PIN_11),
    B32(TX_PINS + 0x48, PIN_11), B32(TX_PINS + 0x4c, PIN_11), B32(TX_PINS + 0x50, PIN_11),
    B32(TX_PINS + 0x54, PIN_11), B32(TX_PINS + 0x58, PIN_11), B32(TX_PINS + 0x5c, PIN_11),

    B32(RX_PINS + 0x00, PIN_19), B32(RX_PINS + 0x04, PIN_19), B32(RX_PINS + 0x08, PIN_19),
    B32(RX_PINS + 0x0c, PIN_1D), B32(RX_PINS + 0x10, PIN_1D), B32(RX_PINS + 0x14, PIN_1D),
    B32(RX_PINS + 0x18, PIN_1D), B32(RX_PINS + 0x1c, PIN_21), B32(RX_PINS + 0x20, PIN_11),
    B32(RX_PINS + 0x24, PIN_11),

    B32(RX_CHANNELS + 0x00, 0x40001064), B32(RX_CHANNELS + 0x04, 0x40001040),
    B32(RX_CHANNELS + 0x08, 0x40001044), B32(RX_CHANNELS + 0x0c, 0x40001048),
    B32(RX_CHANNELS + 0x10, 0x4000104c), B32(RX_CHANNELS + 0x14, 0x40001050),
    B32(RX_CHANNELS + 0x18, 0x40001054), B32(RX_CHANNELS + 0x1c, 0x40001058),
    B32(RX_CHANNELS + 0x20, 0x40001040), B32(RX_CHANNELS + 0x24, 0x40001040),

    B32(ALT_PINS + 0x00, PIN_11), B32(ALT_PINS + 0x04, PIN_11), B32(ALT_PINS + 0x08, PIN_11),
    B32(ALT_PINS + 0x0c, PIN_11),

    B32(ALT_CHANNELS + 0x00, CHANNEL(0)), B32(ALT_CHANNELS + 0x04, CHANNEL(0)), B32(ALT_CHANNELS + 0x08, CHANNEL(0)),
    B32(ALT_CHANNELS + 0x0c, CHANNEL(0)), B32(ALT_CHANNELS + 0x10, CHANNEL(1)), B32(ALT_CHANNELS + 0x14, CHANNEL(2)),
    B32(ALT_CHANNELS + 0x18, CHANNEL(3)), B32(ALT_CHANNELS + 0x1c, CHANNEL(4)), B32(ALT_CHANNELS + 0x20, CHANNEL(5)),
    B32(ALT_CHANNELS + 0x24, CHANNEL(6)), B32(ALT_CHANNELS + 0x28, CHANNEL(7)), B32(ALT_CHANNELS + 0x2c, CHANNEL(8)),
    B32(ALT_CHANNELS + 0x30, CHANNEL(2)), B32(ALT_CHANNELS + 0x34, CHANNEL(3)), B32(ALT_CHANNELS + 0x38, CHANNEL(4)),
    B32(ALT_CHANNELS + 0x3c, CHANNEL(5)), B32(ALT_CHANNELS + 0x40, CHANNEL(6)), B32(ALT_CHANNELS + 0x44, CHANNEL(0)),
    B32(ALT_CHANNELS + 0x48, CHANNEL(0)), B32(ALT_CHANNELS + 0x4c, CHANNEL(0)), B32(ALT_CHANNELS + 0x50, CHANNEL(0)),
    B32(ALT_CHANNELS + 0x54, CHANNEL(0)), B32(ALT_CHANNELS + 0x58, CHANNEL(0)), B32(ALT_CHANNELS + 0x5c, CHANNEL(0)),
    B32(ALT_CHANNELS + 0x60, CHANNEL(0)), B32(ALT_CHANNELS + 0x64, CHANNEL(0)), B32(ALT_CHANNELS + 0x68, CHANNEL(0)),
    B32(ALT_CHANNELS + 0x6c, CHANNEL(0)),

    B32(GESTURE_MASK, 0x8000ffffu),

    [CFG_LINEARITY_Y + 0] = S8(20), [CFG_LINEARITY_Y + 1] = S8(5), [CFG_LINEARITY_Y + 11] = S8(-5),
    [CFG_LINEARITY_Y + 12] = S8(-20),
    [CFG_LINEARITY_X + 0] = S8(20), [CFG_LINEARITY_X + 1] = S8(5), [CFG_LINEARITY_X + 6] = S8(-5),
    [CFG_LINEARITY_X + 7] = S8(-20),

    PAIR(CFG_GESTURE_DIRS + 0, 1, 0), PAIR(CFG_GESTURE_DIRS + 2, 1, -1), PAIR(CFG_GESTURE_DIRS + 4, 0, -1),
    PAIR(CFG_GESTURE_DIRS + 6, -1, -1), PAIR(CFG_GESTURE_DIRS + 8, -1, 0), PAIR(CFG_GESTURE_DIRS + 10, -1, 1),
    PAIR(CFG_GESTURE_DIRS + 12, 0, 1), PAIR(CFG_GESTURE_DIRS + 14, 1, 1), PAIR(CFG_GESTURE_DIRS + 16, 0, 0),

    PAIR(CFG_GESTURE_CLASSES + 0, 1, 0), PAIR(CFG_GESTURE_CLASSES + 2, 0, -1),
    PAIR(CFG_GESTURE_CLASSES + 4, -1, 0), PAIR(CFG_GESTURE_CLASSES + 6, 0, 1),
};
