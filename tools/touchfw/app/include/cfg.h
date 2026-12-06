#ifndef CFG_H
#define CFG_H

#include <stdint.h>

#define CFG_SIZE 0x34cu
#define CFG_INT_PIN 0x26u
#define CFG_LINEARITY_Y 0x200u
#define CFG_LINEARITY_X 0x220u
#define CFG_GESTURE_DIRS 0x232u
#define CFG_GESTURE_TEMPLATES 0x244u
#define CFG_GESTURE_CLASSES 0x320u

extern const uint8_t cfg[CFG_SIZE];

#endif
