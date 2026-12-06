#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../../src/div.c"
#include "../../src/row.c"
#include "../../src/afe.c"
#include "../../src/report.c"

#define RAM_BASE 0x20000000u
#define RAM_SIZE 0xb00u
#define IO_BASE 0x40000000u
#define IO_SIZE 0x3000u

uint8_t cfg[CFG_SIZE];
static _Alignas(8) uint8_t ram[RAM_SIZE];
static _Alignas(8) uint8_t io[IO_SIZE];

volatile uint8_t *host_address(uint32_t address)
{
    if (address - RAM_BASE < RAM_SIZE)
        return &ram[address - RAM_BASE];
    if (address - IO_BASE < IO_SIZE)
        return &io[address - IO_BASE];
    fprintf(stderr, "address %#" PRIx32 " is not mapped\n", address);
    abort();
}

static uint32_t hook_result;
static uint32_t hook_calls;

uint32_t rom_publish_hook(void)
{
    hook_calls++;
    return hook_result;
}

static long long next_number(void)
{
    long long value;
    if (scanf("%lli", &value) != 1) {
        fprintf(stderr, "missing number\n");
        exit(2);
    }
    return value;
}

static void run_div(void)
{
    int32_t a = (int32_t)(uint32_t)next_number();
    int32_t b = (int32_t)(uint32_t)next_number();
    uint64_t pair = __aeabi_idivmod(a, b);
    printf("%" PRId32 " %" PRId32 " %" PRId32 " %" PRId32 " %" PRId32 "\n", __aeabi_idiv(a, b),
           (int32_t)(uint32_t)pair, (int32_t)(uint32_t)(pair >> 32), cb_div(a, b), cb_mod(a, b));
}

static void run_udiv(void)
{
    uint32_t a = (uint32_t)next_number();
    uint32_t b = (uint32_t)next_number();
    uint64_t pair = __aeabi_uidivmod(a, b);
    printf("%" PRIu32 " %" PRIu32 " %" PRIu32 "\n", __aeabi_uidiv(a, b), (uint32_t)pair, (uint32_t)(pair >> 32));
}

static void read_bytes(volatile uint8_t *dst, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++)
        dst[i] = (uint8_t)next_number();
}

static void print_bytes(volatile const uint8_t *src, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++)
        printf(" %u", src[i]);
}

static void run_row(void)
{
    cfg[CFG_MARK_THRESHOLD] = (uint8_t)next_number();
    uint16_t neg = (uint16_t)next_number();
    cfg[CFG_NEG_MARK] = (uint8_t)neg;
    cfg[CFG_NEG_MARK + 1] = (uint8_t)(neg >> 8);
    cfg[CFG_ROW_FILTER] = (uint8_t)next_number();
    cfg[CFG_ROWS] = (uint8_t)next_number();
    FRAMES_SINCE_RESET = (uint8_t)next_number();
    PASS_MARKER = (uint8_t)next_number();
    uint32_t row = (uint32_t)next_number();
    uint16_t *samples = malloc(MAP_COLUMNS * sizeof *samples);
    for (uint32_t i = 0; i < MAP_COLUMNS; i++)
        samples[i] = (uint16_t)next_number();
    read_bytes(&REF_MAP[row * MAP_COLUMNS], MAP_COLUMNS);
    read_bytes(&HIST1[row * MAP_COLUMNS], MAP_COLUMNS);
    read_bytes(&HIST2[row * MAP_COLUMNS], MAP_COLUMNS);
    uint64_t *marks = malloc(sizeof *marks);
    *marks = (uint64_t)next_number();
    cb_row(samples, row, marks);
    for (uint32_t i = 0; i < MAP_COLUMNS; i++)
        printf("%s%u", i ? " " : "", samples[i]);
    print_bytes(&REF_MAP[row * MAP_COLUMNS], MAP_COLUMNS);
    print_bytes(&HIST1[row * MAP_COLUMNS], MAP_COLUMNS);
    print_bytes(&HIST2[row * MAP_COLUMNS], MAP_COLUMNS);
    printf(" %u %" PRIu64 "\n", PASS_MARKER, *marks);
    free(samples);
    free(marks);
}

static void run_afe(void)
{
    static const uint32_t offsets[] = {CFG_AFE_1088_LO, CFG_AFE_108A_LO, CFG_AFE_1088_HI, CFG_AFE_GAIN_LO,
                                       CFG_AFE_GAIN_HI, CFG_AFE_MODE_9C, CFG_CONVERSION_TIME,
                                       CFG_CONVERSION_TIME + 1};
    for (uint32_t i = 0; i < sizeof offsets / sizeof offsets[0]; i++)
        cfg[offsets[i]] = (uint8_t)next_number();
    memset(io, 0, sizeof io);
    cb_afe_loader();
    printf("%u %u %u %u %u\n", AFE_REG_108A, AFE_MODE, AFE_CONVERSION_TIME, AFE_REG_1088, AFE_GAIN);
}

static void set_report_state(void)
{
    cfg[CFG_INT_PIN] = (uint8_t)next_number();
    MODE = (uint8_t)next_number();
    INT_PORT = (uint8_t)next_number();
}

static void print_report_state(void)
{
    printf("%u %u %u %u %u %u %" PRIu32 "\n", INT_PORT, RECAL_MARK, REPORT_SENT, REPORT[0], REPORT[5], REPORT[6],
           hook_calls);
}

static void run_publish(void)
{
    set_report_state();
    hook_result = (uint32_t)next_number();
    RECAL_MARK = (uint8_t)next_number();
    REPORT_SENT = (uint8_t)next_number();
    QUIET_FRAMES = (uint8_t)next_number();
    REPORT[0] = 0x11;
    REPORT[5] = 0x55;
    REPORT[6] = 0x66;
    hook_calls = 0;
    publish();
    print_report_state();
}

static void run_release(void)
{
    set_report_state();
    hook_calls = 0;
    int_release();
    printf("%u\n", INT_PORT);
}

int main(void)
{
    char command[16];
    while (scanf("%15s", command) == 1) {
        if (strcmp(command, "div") == 0)
            run_div();
        else if (strcmp(command, "udiv") == 0)
            run_udiv();
        else if (strcmp(command, "row") == 0)
            run_row();
        else if (strcmp(command, "afe") == 0)
            run_afe();
        else if (strcmp(command, "publish") == 0)
            run_publish();
        else if (strcmp(command, "release") == 0)
            run_release();
        else
            return 2;
    }
    return 0;
}
