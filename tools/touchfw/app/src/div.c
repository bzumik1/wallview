#include "app.h"
#include "hw.h"

static uint64_t pair(uint32_t quotient, uint32_t remainder)
{
    return (uint64_t)quotient | ((uint64_t)remainder << 32);
}

static uint32_t quotient_of(uint64_t result)
{
    return (uint32_t)result;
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

uint32_t __aeabi_uidiv(uint32_t a, uint32_t b)
{
    return quotient_of(udivmod(a, b));
}

uint64_t __aeabi_uidivmod(uint32_t a, uint32_t b)
{
    return udivmod(a, b);
}

#ifdef HOST_TEST
static uint32_t remainder_of(uint64_t result)
{
    return (uint32_t)(result >> 32);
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

uint64_t __aeabi_idivmod(int32_t a, int32_t b)
{
    return sdivmod(a, b);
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
#else
int32_t __aeabi_idiv(int32_t a, int32_t b)
{
    return (int32_t)__aeabi_idivmod(a, b);
}

__attribute__((naked)) uint64_t __aeabi_idivmod(int32_t a, int32_t b)
{
    __asm volatile(
        ".macro div_step i\n"
        ".Ldiv_s\\i:\n"
        "    lsrs r3, r0, #\\i\n"
        "    cmp r3, r1\n"
        "    blo 1f\n"
        "    lsls r3, r1, #\\i\n"
        "    subs r0, r0, r3\n"
        "1:  adcs r2, r2\n"
        ".endm\n"
        ".macro div_band shift, target\n"
        "    lsrs r3, r0, #\\shift\n"
        "    cmp r3, r1\n"
        "    blo \\target\n"
        ".endm\n"
        "    asrs r2, r0, #31\n"
        "    bmi .Ldiv_neg_a\n"
        "    div_band 1, .Ldiv_low\n"
        "    nop\n"
        "    div_band 4, .Ldiv_s3\n"
        "    div_band 8, .Ldiv_s7\n"
        "    div_band 14, .Ldiv_u14\n"
        "    div_band 20, .Ldiv_u20\n"
        "    div_band 26, .Ldiv_u26\n"
        "    cmp r1, #0\n"
        "    beq .Ldiv_zero\n"
        "    pad_cycles r3, 38\n"
        "    b .Ldiv_s30\n"
        "    div_step 7\n"
        "    div_step 6\n"
        "    div_step 5\n"
        "    div_step 4\n"
        "    div_step 3\n"
        "    div_step 2\n"
        "    div_step 1\n"
        "    cmp r0, r1\n"
        "    blo 3f\n"
        "    subs r1, r0, r1\n"
        "    lsls r0, r2, #1\n"
        "    adds r0, #1\n"
        "    nop\n"
        "    nop\n"
        "    bx lr\n"
        "3:  movs r1, r0\n"
        "    lsls r0, r2, #1\n"
        "    bx lr\n"
        ".Ldiv_low:\n"
        "    cmp r0, r1\n"
        "    blo 4f\n"
        "    subs r1, r0, r1\n"
        "    movs r0, #1\n"
        "    pad_cycles r3, 4\n"
        "    bx lr\n"
        "4:  bge .Ldiv_neg_b\n"
        "    movs r1, r0\n"
        "    movs r0, r2\n"
        "    bx lr\n"
        ".Ldiv_zero:\n"
        "    movs r1, r0\n"
        "    movs r0, #0\n"
        "    bx lr\n"
        ".Ldiv_neg_a:\n"
        "    cmp r1, #0\n"
        "    blt .Ldiv_neg_ab\n"
        "    mov r12, lr\n"
        "    negs r0, r0\n"
        "    movs r2, #0\n"
        "    pad_cycles r3, 3\n"
        "    bl .Ldiv_magnitudes\n"
        "    negs r0, r0\n"
        "    negs r1, r1\n"
        "    mov lr, r12\n"
        "    bx lr\n"
        ".Ldiv_u14:\n"
        "    pad_cycles r3, 14\n"
        "    b .Ldiv_s13\n"
        ".Ldiv_u20:\n"
        "    pad_cycles r3, 19\n"
        "    b .Ldiv_s19\n"
        ".Ldiv_u26:\n"
        "    pad_cycles r3, 24\n"
        "    b .Ldiv_s25\n"
        ".Ldiv_magnitudes:\n"
        "    div_band 4, .Ldiv_s3\n"
        "    div_band 8, .Ldiv_s7\n"
        "    div_band 14, .Ldiv_v14\n"
        "    div_band 20, .Ldiv_v20\n"
        "    div_band 26, .Ldiv_v26\n"
        "    cmp r1, #0\n"
        "    beq .Ldiv_zero\n"
        "    pad_cycles r3, 19\n"
        "    b .Ldiv_s31\n"
        ".Ldiv_neg_ab:\n"
        "    mov r12, lr\n"
        "    negs r0, r0\n"
        "    negs r1, r1\n"
        "    movs r2, #0\n"
        "    bl .Ldiv_magnitudes\n"
        "    negs r1, r1\n"
        "    mov lr, r12\n"
        "    bx lr\n"
        ".Ldiv_neg_b:\n"
        "    mov r12, lr\n"
        "    negs r1, r1\n"
        "    bl .Ldiv_magnitudes\n"
        "    negs r0, r0\n"
        "    mov lr, r12\n"
        "    bx lr\n"
        ".Ldiv_v14:\n"
        "    pad_cycles r3, 1\n"
        "    b .Ldiv_s13\n"
        ".Ldiv_v20:\n"
        "    pad_cycles r3, 6\n"
        "    b .Ldiv_s19\n"
        ".Ldiv_v26:\n"
        "    pad_cycles r3, 11\n"
        "    b .Ldiv_s25\n"
        "    div_step 31\n"
        "    div_step 30\n"
        "    div_step 29\n"
        "    div_step 28\n"
        "    div_step 27\n"
        "    div_step 26\n"
        "    div_step 25\n"
        "    div_step 24\n"
        "    div_step 23\n"
        "    div_step 22\n"
        "    div_step 21\n"
        "    div_step 20\n"
        "    div_step 19\n"
        "    div_step 18\n"
        "    div_step 17\n"
        "    div_step 16\n"
        "    div_step 15\n"
        "    div_step 14\n"
        "    div_step 13\n"
        "    div_step 12\n"
        "    div_step 11\n"
        "    div_step 10\n"
        "    div_step 9\n"
        "    div_step 8\n"
        "    b .Ldiv_s7\n"
        ".purgem div_step\n"
        ".purgem div_band\n"
);
}

__attribute__((naked)) int32_t cb_div(int32_t a, int32_t b)
{
    __asm volatile(
        "    cmp r1, #0\n"
        "    beq 1f\n"
        "    push {lr}\n"
        "    bl __aeabi_idivmod\n"
        "    pop {pc}\n"
        "1:  movs r0, #0\n"
        "    bx lr\n");
}

__attribute__((naked)) int32_t cb_mod(int32_t a, int32_t b)
{
    __asm volatile(
        "    cmp r1, #0\n"
        "    beq 1f\n"
        "    push {lr}\n"
        "    bl __aeabi_idivmod\n"
        "    movs r0, r1\n"
        "    pop {pc}\n"
        "1:  bx lr\n");
}
#endif
