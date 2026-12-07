#ifndef APP_H
#define APP_H

#include <stdint.h>

void reset_handler(void);
void app_init(void);
void mode_loop(void);
void hardfault_handler(void);
void irq_spin(void);
void irq1_tick(void);
void irq2_gpio(void);
void irq3_afe(void);
void irq4_i2c(void);
void i2c_slave(void);

int32_t cb_div(int32_t a, int32_t b);
int32_t cb_mod(int32_t a, int32_t b);
void cb_row(uint16_t *samples, uint32_t row, uint64_t *marks);
void cb_afe_loader(void);
uint32_t cb_edge(uint32_t off_u8, uint32_t axis, const int16_t *peak, const int16_t *inner, uint32_t row,
                 uint32_t col);

int32_t __aeabi_idiv(int32_t a, int32_t b);
uint32_t __aeabi_uidiv(uint32_t a, uint32_t b);
uint64_t __aeabi_idivmod(int32_t a, int32_t b);
uint64_t __aeabi_uidivmod(uint32_t a, uint32_t b);

void int_level(int high);
void int_release(uint32_t mode);
void publish(void);

void row_spread_stat(void);
void raised_map_counter(void);
void noise_stat_cm(void);
void proximity(void);
void gesture_post(void);

uint32_t trk_rule(uint32_t slot, uint32_t candidate);
void trk_smooth_post(uint32_t matched);
void tracker(void);

#endif
