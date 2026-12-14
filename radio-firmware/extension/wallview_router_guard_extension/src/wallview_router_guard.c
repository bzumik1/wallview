#include "app/framework/include/af.h"
#include "btl_interface.h"
#include "em_device.h"
#include "sl_iostream.h"
#include "sl_udelay.h"
#include "sl_status.h"

#include <stdbool.h>
#include <stdint.h>

#define GUARD_MAGIC                 0x57565247UL
#define GUARD_BOOT_LIMIT            3U
#define GUARD_STABLE_UPTIME_MS      60000UL
#define GUARD_PRINT_DRAIN_US        5000U
#define GUARD_DEVICE_FAMILY         0x80UL
#define GUARD_SWCAPA0_ZIGBEE_LEVEL2 0x2UL
#define GUARD_SWCAPA1_RFMCUEN       0x1UL

typedef struct {
  uint32_t magic;
  uint32_t boots;
  uint32_t boots_inverted;
} guard_state_t;

typedef enum {
  RESTART_FRESH,
  RESTART_LOOP,
  RESTART_NEUTRAL
} guard_restart_t;

static guard_state_t guard_state __attribute__((section(".noinit")));
static sl_zigbee_af_event_t guard_stable_event;

extern sl_status_t __real_sli_zigbee_stack_init(void);

static guard_restart_t guard_classify_restart(void)
{
  switch (halGetResetInfo()) {
    case RESET_POWERON:
    case RESET_EXTERNAL:
    case RESET_BROWNOUT:
    case RESET_BOOTLOADER:
      return RESTART_FRESH;
    case RESET_WATCHDOG:
    case RESET_SOFTWARE:
    case RESET_CRASH:
    case RESET_FATAL:
    case RESET_FAULT:
    case RESET_FLASH:
      return RESTART_LOOP;
    default:
      return RESTART_NEUTRAL;
  }
}

static void guard_store_boots(uint32_t boots)
{
  guard_state.magic = GUARD_MAGIC;
  guard_state.boots = boots;
  guard_state.boots_inverted = ~boots;
}

static uint32_t guard_count_boot(void)
{
  uint32_t boots = 0U;
  bool valid = guard_state.magic == GUARD_MAGIC
               && guard_state.boots_inverted == ~guard_state.boots
               && guard_state.boots <= GUARD_BOOT_LIMIT;

  if (valid) {
    switch (guard_classify_restart()) {
      case RESTART_LOOP:
        boots = guard_state.boots + 1U;
        break;
      case RESTART_NEUTRAL:
        boots = guard_state.boots;
        break;
      case RESTART_FRESH:
        break;
    }
  }

  guard_store_boots(boots);
  return boots;
}

static bool guard_hardware_allows_router(uint32_t family, uint32_t swcapa0, uint32_t swcapa1)
{
  return family == GUARD_DEVICE_FAMILY
         && (swcapa1 & GUARD_SWCAPA1_RFMCUEN) != 0U
         && (swcapa0 & GUARD_SWCAPA0_ZIGBEE_LEVEL2) != 0U;
}

static void guard_stable_handler(sl_zigbee_af_event_t *event)
{
  sl_zigbee_af_event_set_inactive(event);
  guard_store_boots(0U);
}

void wallview_router_guard_init(uint8_t init_level)
{
  (void)init_level;
  sl_zigbee_af_event_init(&guard_stable_event, guard_stable_handler);
  sl_zigbee_af_event_set_delay_ms(&guard_stable_event, GUARD_STABLE_UPTIME_MS);
}

sl_status_t __wrap_sli_zigbee_stack_init(void)
{
  uint32_t family = (DEVINFO->LEGACY & _DEVINFO_LEGACY_DEVICEFAMILY_MASK) >> _DEVINFO_LEGACY_DEVICEFAMILY_SHIFT;
  uint32_t swcapa0 = DEVINFO->SWCAPA0;
  uint32_t swcapa1 = DEVINFO->SWCAPA1;
  uint32_t boots = guard_count_boot();
  bool refuse = !guard_hardware_allows_router(family, swcapa0, swcapa1)
                || boots >= GUARD_BOOT_LIMIT;

#ifdef WALLVIEW_ROUTER_GUARD_REPORT_ONLY
  refuse = true;
#endif

  sl_iostream_printf(SL_IOSTREAM_STDOUT,
                     "wallview-guard family=%02x swcapa0=%08lx swcapa1=%08lx boots=%u\r\n",
                     (unsigned int)family,
                     (unsigned long)swcapa0,
                     (unsigned long)swcapa1,
                     (unsigned int)boots);

  if (refuse) {
    guard_store_boots(0U);
    sl_udelay_wait(GUARD_PRINT_DRAIN_US);
    bootloader_rebootAndInstall();
    for (;;) {
    }
  }

  return __real_sli_zigbee_stack_init();
}
