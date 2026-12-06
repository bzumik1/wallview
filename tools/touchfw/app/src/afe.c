#include "app.h"
#include "cfg.h"
#include "hw.h"

static uint16_t cfg_pair(uint32_t high, uint32_t low)
{
    return (uint16_t)(((uint32_t)cfg_u8(high) << 8) | cfg_u8(low));
}

void cb_afe_loader(void)
{
    AFE_REG_108A = cfg_pair(CFG_AFE_MODE_9C, CFG_AFE_108A_LO);
    AFE_MODE = (uint16_t)(cfg_u8(CFG_AFE_MODE_9C) != 0 ? AFE_MODE_9C : AFE_MODE_PLAIN);
    AFE_CONVERSION_TIME = (uint16_t)cfg_u16(CFG_CONVERSION_TIME);
    AFE_REG_1088 = cfg_pair(CFG_AFE_1088_HI, CFG_AFE_1088_LO);
    AFE_GAIN = cfg_pair(CFG_AFE_GAIN_HI, CFG_AFE_GAIN_LO);
}
