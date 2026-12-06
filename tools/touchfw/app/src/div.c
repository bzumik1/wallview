#include "app.h"

static uint64_t pair(uint32_t quotient, uint32_t remainder)
{
    return (uint64_t)quotient | ((uint64_t)remainder << 32);
}

static uint32_t quotient_of(uint64_t result)
{
    return (uint32_t)result;
}

static uint32_t remainder_of(uint64_t result)
{
    return (uint32_t)(result >> 32);
}

static uint64_t udivmod(uint32_t dividend, uint32_t divisor)
{
    if (divisor == 0 || divisor > dividend)
        return pair(0, dividend);
    uint32_t bit = 1;
    while (!(divisor & 0x80000000u) && (divisor << 1) <= dividend) {
        divisor <<= 1;
        bit <<= 1;
    }
    uint32_t quotient = 0;
    while (bit != 0) {
        if (dividend >= divisor) {
            dividend -= divisor;
            quotient |= bit;
        }
        divisor >>= 1;
        bit >>= 1;
    }
    return pair(quotient, dividend);
}

static uint32_t magnitude(int32_t value)
{
    return value < 0 ? 0u - (uint32_t)value : (uint32_t)value;
}

static uint64_t sdivmod(int32_t dividend, int32_t divisor)
{
    if (divisor == 0)
        return pair(0, (uint32_t)dividend);
    uint64_t result = udivmod(magnitude(dividend), magnitude(divisor));
    uint32_t quotient = quotient_of(result);
    uint32_t remainder = remainder_of(result);
    if ((dividend < 0) != (divisor < 0))
        quotient = 0u - quotient;
    if (dividend < 0)
        remainder = 0u - remainder;
    return pair(quotient, remainder);
}

int32_t __aeabi_idiv(int32_t a, int32_t b)
{
    return (int32_t)quotient_of(sdivmod(a, b));
}

uint32_t __aeabi_uidiv(uint32_t a, uint32_t b)
{
    return quotient_of(udivmod(a, b));
}

uint64_t __aeabi_idivmod(int32_t a, int32_t b)
{
    return sdivmod(a, b);
}

uint64_t __aeabi_uidivmod(uint32_t a, uint32_t b)
{
    return udivmod(a, b);
}

int32_t cb_div(int32_t a, int32_t b)
{
    if (b == 0)
        return 0;
    return (int32_t)quotient_of(sdivmod(a, b));
}

int32_t cb_mod(int32_t a, int32_t b)
{
    if (b == 0)
        return a;
    return (int32_t)remainder_of(sdivmod(a, b));
}
