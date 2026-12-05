#ifndef FAKE_LINUX_I2C_DEV_H
#define FAKE_LINUX_I2C_DEV_H

#include <stdint.h>

struct i2c_msg;

struct i2c_rdwr_ioctl_data {
    struct i2c_msg *msgs;
    uint32_t nmsgs;
};

#define I2C_RDWR 0x0707

#endif
