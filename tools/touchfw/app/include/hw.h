#ifndef HW_H
#define HW_H

#include <stdint.h>

#define MEM8(a) (*(volatile uint8_t *)(uintptr_t)(a))
#define MEM16(a) (*(volatile uint16_t *)(uintptr_t)(a))
#define MEM32(a) (*(volatile uint32_t *)(uintptr_t)(a))
#define MEMBYTES(a) ((volatile uint8_t *)(uintptr_t)(a))

#define TIMER_STATUS MEM16(0x40000202)
#define WATCHDOG_FEED MEM16(0x40000204)
#define GPIO_PORT(n) MEM8(0x40001000 + (n))
#define AFE_REG_1036 MEM8(0x40001036)
#define AFE_IRQ_STATUS MEM16(0x40001084)
#define I2C_CONTROL MEM16(0x40002002)
#define I2C_EVENT MEM16(0x40002004)
#define I2C_DATA MEM16(0x40002006)
#define SCB_AIRCR MEM32(0xE000ED0C)

#define AIRCR_SYSRESETREQ 0x05fa0004u
#define I2C_CONTROL_IRQ_ENABLE 0x80u
#define AFE_IRQ_ACK 0x80u

static inline void wait_for_interrupt(void)
{
    __asm volatile("wfi" ::: "memory");
}

#endif
