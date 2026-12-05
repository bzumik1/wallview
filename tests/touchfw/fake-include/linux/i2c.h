#ifndef FAKE_LINUX_I2C_H
#define FAKE_LINUX_I2C_H

#include <stdint.h>

struct i2c_msg {
    uint16_t addr;
    uint16_t flags;
    uint16_t len;
    uint8_t *buf;
};

#define I2C_M_RD 0x0001

#endif
