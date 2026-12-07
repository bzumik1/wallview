#ifndef ROM_H
#define ROM_H

#include <stdint.h>

void rom_slots_init(void);
void rom_state_reset(void);
void rom_timer_load(uint32_t units);
void rom_i2c_init(void);
void rom_clock_afe_init(void);
void rom_nvic_init(void);
void rom_frame_start(void);
void rom_prescan_setup(void);
void rom_recal(void);
void rom_secondary_scan(void);
void rom_noise_listen(void);
void rom_main_scan(void);
void rom_ref_minus_raw(void);
void rom_baseline_drift(void);
void rom_key_handler(void);
void rom_detect(void (*hook)(void));
void rom_frame_period(void);
uint32_t rom_gesture(void);
void rom_report_build(void);
uint32_t rom_publish_hook(void);
void rom_mode6_stream(void);
void rom_irq3_line_done(void);
void rom_d1xx_dispatch(uint32_t command);
void rom_deep_sleep(uint32_t gpio_bit);
void rom_delay(uint32_t units);
uint32_t rom_trk_cost(uint16_t *cost, uint8_t *k, uint8_t *s2c);
void rom_trk_assign(const uint16_t *cost, uint8_t *c2s, uint32_t k, uint32_t n);
void rom_trk_update(uint32_t is_new, uint32_t slot, uint32_t candidate);
void rom_smooth(uint8_t *slot, uint32_t k);

#endif
