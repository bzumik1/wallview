#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../../src/div.c"
#include "../../src/row.c"
#include "../../src/afe.c"
#include "../../src/edge.c"
#include "../../src/report.c"
#include "../../src/stats.c"
#include "../../src/post.c"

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
static uint32_t delay_calls;
static uint32_t delay_units;
static uint32_t delay_int_port;
static uint32_t delay_feed;

void rom_delay(uint32_t units)
{
    delay_calls++;
    delay_units = units;
    delay_int_port = INT_PORT;
    delay_feed = WATCHDOG_FEED;
}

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

static void read_diff(void)
{
    for (uint32_t i = 0; i < MAP_NODES; i++)
        DIFF_AT(i) = (uint16_t)next_number();
}

static void print_diff(void)
{
    for (uint32_t i = 0; i < MAP_NODES; i++)
        printf(" %d", (int16_t)DIFF_AT(i));
}

static void reset_delay(void)
{
    delay_calls = 0;
    delay_units = 0;
    delay_int_port = 0;
    delay_feed = 0;
}

static void run_spread(void)
{
    ROW_SPREAD = 0x77;
    read_bytes(LINE_CAL, MAP_ROWS);
    read_bytes(COMP_MAP, MAP_NODES);
    row_spread_stat();
    printf("%u\n", ROW_SPREAD);
}

static void run_raised(void)
{
    FRAME_COUNTER = (uint32_t)next_number();
    PALM_HOLDOFF = (uint8_t)next_number();
    RAISED_FRAMES = (uint8_t)next_number();
    read_bytes(HIST1, MAP_NODES);
    raised_map_counter();
    printf("%u %u\n", RAISED_FRAMES, PALM_HOLDOFF);
}

#define STATS_BLOCK 0x20000890u
#define STATS_WORDS 12u

static void run_noise(void)
{
    ROW_SPREAD = (uint8_t)next_number();
    PALM_HOLDOFF = (uint8_t)next_number();
    NOISE_FLAG3 = (uint8_t)next_number();
    RAISED_FRAMES = (uint8_t)next_number();
    NEG_PEAK = (uint16_t)next_number();
    FLAGS = (uint8_t)next_number();
    FRAME_COUNTER = (uint32_t)next_number();
    QUIET_FRAMES = (uint8_t)next_number();
    DETECT_THR = (uint8_t)next_number();
    read_diff();
    for (uint32_t k = 0; k < STATS_WORDS; k++)
        RAM_U16(STATS_BLOCK + 2 * k) = (uint16_t)(0xa000 + k);
    WATCHDOG_FEED = 0xffff;
    reset_delay();
    noise_stat_cm();
    printf("%u %u %u %u %u %u %" PRIu32 " %" PRIu32 " %" PRIu32, PALM_HOLDOFF, RAISED_FRAMES, NEG_PEAK, FLAGS,
           QUIET_FRAMES, WATCHDOG_FEED, delay_calls, delay_units, delay_feed);
    for (uint32_t k = 0; k < STATS_WORDS; k++)
        printf(" %u", RAM_U16(STATS_BLOCK + 2 * k));
    print_diff();
    printf("\n");
}

static void run_prox(void)
{
    cfg[CFG_INT_PIN] = (uint8_t)next_number();
    cfg[CFG_ALT_CHANNELS] = (uint8_t)next_number();
    INT_PORT = (uint8_t)next_number();
    REPORT[REPORT_PROXIMITY] = (uint8_t)next_number();
    PROX_HOLD = (uint8_t)next_number();
    CAND_COUNT = (uint8_t)next_number();
    read_diff();
    reset_delay();
    proximity();
    printf("%u %u %u %" PRIu32 " %" PRIu32 " %" PRIu32 "\n", REPORT[REPORT_PROXIMITY], PROX_HOLD, INT_PORT, delay_calls,
           delay_units, delay_int_port);
}

static void run_edge(void)
{
    for (uint32_t i = 0; i < 4; i++)
        cfg[CFG_EDGE_X_NEAR + i] = (uint8_t)next_number();
    uint32_t off_u8 = (uint32_t)next_number();
    uint32_t axis = (uint32_t)next_number();
    int16_t *nodes = malloc(2 * sizeof *nodes);
    nodes[0] = (int16_t)next_number();
    nodes[1] = (int16_t)next_number();
    uint32_t row = (uint32_t)next_number();
    uint32_t col = (uint32_t)next_number();
    printf("%" PRIu32 "\n", cb_edge(off_u8, axis, &nodes[0], &nodes[1], row, col));
    free(nodes);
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
        else if (strcmp(command, "spread") == 0)
            run_spread();
        else if (strcmp(command, "raised") == 0)
            run_raised();
        else if (strcmp(command, "noise") == 0)
            run_noise();
        else if (strcmp(command, "prox") == 0)
            run_prox();
        else if (strcmp(command, "edge") == 0)
            run_edge();
        else
            return 2;
    }
    return 0;
}
