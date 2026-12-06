#ifndef HW_H
#define HW_H

#include <stdint.h>

#ifdef HOST_TEST
volatile uint8_t *host_address(uint32_t address);
#define MEM8(a) (*(volatile uint8_t *)host_address(a))
#define MEM16(a) (*(volatile uint16_t *)(volatile void *)host_address(a))
#define MEM32(a) (*(volatile uint32_t *)(volatile void *)host_address(a))
#define MEMBYTES(a) (host_address(a))
#else
#define MEM8(a) (*(volatile uint8_t *)(uintptr_t)(a))
#define MEM16(a) (*(volatile uint16_t *)(uintptr_t)(a))
#define MEM32(a) (*(volatile uint32_t *)(uintptr_t)(a))
#define MEMBYTES(a) ((volatile uint8_t *)(uintptr_t)(a))
#endif

#define TIMER_STATUS MEM16(0x40000202)
#define WATCHDOG_FEED MEM16(0x40000204)
#define GPIO_PORT(n) MEM8(0x40001000 + (n))
#define INT_PORT GPIO_PORT(0)
#define AFE_REG_1036 MEM8(0x40001036)
#define AFE_GAIN MEM16(0x4000106e)
#define AFE_MODE MEM16(0x40001082)
#define AFE_IRQ_STATUS MEM16(0x40001084)
#define AFE_CONVERSION_TIME MEM16(0x40001086)
#define AFE_REG_1088 MEM16(0x40001088)
#define AFE_REG_108A MEM16(0x4000108a)
#define I2C_CONTROL MEM16(0x40002002)
#define I2C_EVENT MEM16(0x40002004)
#define I2C_DATA MEM16(0x40002006)
#define SCB_AIRCR MEM32(0xE000ED0C)

#define AIRCR_SYSRESETREQ 0x05fa0004u
#define I2C_CONTROL_IRQ_ENABLE 0x80u
#define AFE_IRQ_ACK 0x80u
#define AFE_MODE_PLAIN 0x102u
#define AFE_MODE_9C 0x122u

#ifndef HOST_TEST
static inline void wait_for_interrupt(void)
{
    __asm volatile("wfi" ::: "memory");
}
#endif

#endif
