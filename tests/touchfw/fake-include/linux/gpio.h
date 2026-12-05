#ifndef FAKE_LINUX_GPIO_H
#define FAKE_LINUX_GPIO_H

#include <stdint.h>

#define GPIOHANDLES_MAX 64
#define GPIOLINE_FLAG_KERNEL (1UL << 0)
#define GPIOHANDLE_REQUEST_INPUT (1UL << 0)
#define GPIOHANDLE_REQUEST_OUTPUT (1UL << 1)

struct gpiochip_info {
    char name[32];
    char label[32];
    uint32_t lines;
};

struct gpioline_info {
    uint32_t line_offset;
    uint32_t flags;
    char name[32];
    char consumer[32];
};

struct gpiohandle_request {
    uint32_t lineoffsets[GPIOHANDLES_MAX];
    uint32_t flags;
    uint8_t default_values[GPIOHANDLES_MAX];
    char consumer_label[32];
    uint32_t lines;
    int fd;
};

struct gpiohandle_data {
    uint8_t values[GPIOHANDLES_MAX];
};

#define GPIO_GET_CHIPINFO_IOCTL 0xb401
#define GPIO_GET_LINEINFO_IOCTL 0xb402
#define GPIO_GET_LINEHANDLE_IOCTL 0xb403
#define GPIOHANDLE_GET_LINE_VALUES_IOCTL 0xb408
#define GPIOHANDLE_SET_LINE_VALUES_IOCTL 0xb409

#endif
