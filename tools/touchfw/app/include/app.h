#ifndef APP_H
#define APP_H

void reset_handler(void);
void app_init(void);
void frame_loop(void);
void hardfault_handler(void);
void irq_spin(void);
void irq1_tick(void);
void irq3_ack(void);
void irq4_i2c(void);
void i2c_slave(void);

#endif
