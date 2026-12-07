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
#include "../../src/track.c"
#include "../../src/i2c.c"
#include "../../src/irq.c"

#define RAM_BASE 0x20000000u
#define RAM_SIZE 0xb00u
#define IO_BASE 0x40000000u
#define IO_SIZE 0x3000u
#define FLASH_SIZE 0x2000u

uint8_t cfg[CFG_SIZE];
static _Alignas(8) uint8_t ram[RAM_SIZE];
static _Alignas(8) uint8_t io[IO_SIZE];
static _Alignas(8) uint8_t flash[FLASH_SIZE];

#define HOST_BASE_AT_ACK 0x1df0u

#define REPORT_TRACKED 7u

static uint32_t report0_accesses;
static uint32_t ack_at;
static uint8_t report_seen[REPORT_TRACKED];
static uint32_t report_order;

static void note_report_writes(void)
{
    for (uint32_t i = 0; i < REPORT_TRACKED; i++) {
        if (ram[REPORT_ADDRESS - RAM_BASE + i] != report_seen[i]) {
            report_seen[i] = ram[REPORT_ADDRESS - RAM_BASE + i];
            report_order = report_order * 10u + i + 1u;
        }
    }
}

static void track_report_writes(void)
{
    memcpy(report_seen, &ram[REPORT_ADDRESS - RAM_BASE], REPORT_TRACKED);
    report_order = 0;
}

volatile uint8_t *host_address(uint32_t address)
{
    if (address == REPORT_ADDRESS) {
        note_report_writes();
        report0_accesses++;
        if (report0_accesses == ack_at) {
            ram[REPORT_ADDRESS - RAM_BASE] = REPORT_ACK;
            report_seen[0] = REPORT_ACK;
            memcpy(&ram[0x20000aec - RAM_BASE], &(uint32_t){HOST_BASE_AT_ACK}, 4);
        }
    }
    if (address - RAM_BASE < RAM_SIZE)
        return &ram[address - RAM_BASE];
    if (address - IO_BASE < IO_SIZE)
        return &io[address - IO_BASE];
    if (address < FLASH_SIZE)
        return &flash[address];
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

static uint32_t build_calls;
static uint32_t build_base;
static uint32_t build_int_port;
static uint32_t build_sent;
static uint32_t build_passes;

void rom_report_build(void)
{
    build_calls++;
    build_base = I2C_BASE;
    build_int_port = INT_PORT;
    build_sent = REPORT_SENT;
    build_passes = report0_accesses;
}

#define TRK_SCALARS 9u
#define TRK_SCRATCH 84u
#define TRK_CALL_FIELDS 5u
#define TRK_MAX_CALLS 64u

static struct {
    uint32_t cost_result;
    uint32_t cost_live;
    uint8_t cost_s2c[6];
    uint8_t assign_c2s[6];
    int32_t smooth_dx;
    int32_t smooth_dy;
    uint32_t gesture_result;
} script;

static uint32_t trk_calls[TRK_MAX_CALLS][TRK_CALL_FIELDS];
static uint32_t trk_call_count;

static void log_call(uint32_t kind, uint32_t a, uint32_t b, uint32_t c, uint32_t d)
{
    if (trk_call_count == TRK_MAX_CALLS) {
        fprintf(stderr, "too many calls\n");
        abort();
    }
    uint32_t *call = trk_calls[trk_call_count++];
    call[0] = kind;
    call[1] = a;
    call[2] = b;
    call[3] = c;
    call[4] = d;
}

static uint32_t scratch_offset(const void *pointer)
{
    return (uint32_t)((const volatile uint8_t *)pointer - &RAW_DIFF[0]);
}

uint32_t rom_trk_cost(uint16_t *cost, uint8_t *k, uint8_t *s2c)
{
    log_call(1, scratch_offset(cost), scratch_offset(s2c), 0, 0);
    *k = (uint8_t)script.cost_live;
    memcpy(s2c, script.cost_s2c, sizeof script.cost_s2c);
    return script.cost_result;
}

void rom_trk_assign(const uint16_t *cost, uint8_t *c2s, uint32_t k, uint32_t n)
{
    log_call(2, scratch_offset(cost), scratch_offset(c2s), k, n);
    memcpy(c2s, script.assign_c2s, sizeof script.assign_c2s);
}

void rom_trk_update(uint32_t is_new, uint32_t slot, uint32_t candidate)
{
    log_call(3, is_new, slot, candidate, 0);
}

void rom_smooth(uint8_t *slot, uint32_t k)
{
    uint32_t offset = (uint32_t)((volatile uint8_t *)slot - &SLOT_RECORDS[0]);
    uint32_t s = offset / SLOT_SIZE;
    log_call(4, s, k, offset % SLOT_SIZE, 0);
    SLOT_U16(s, SLOT_POS_X) = (uint16_t)(SLOT_U16(s, SLOT_POS_X) + script.smooth_dx);
    SLOT_U16(s, SLOT_POS_Y) = (uint16_t)(SLOT_U16(s, SLOT_POS_Y) + script.smooth_dy);
}

uint32_t rom_gesture(void)
{
    log_call(5, 0, 0, 0, 0);
    return script.gesture_result;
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

static void run_publish(void)
{
    set_report_state();
    hook_result = (uint32_t)next_number();
    RECAL_MARK = (uint8_t)next_number();
    REPORT_SENT = (uint8_t)next_number();
    QUIET_FRAMES = (uint8_t)next_number();
    TOUCH_COUNT = (uint8_t)next_number();
    cfg[CFG_KEY_REPORT] = (uint8_t)next_number();
    KEY_COUNT = (uint8_t)next_number();
    KEY_STATE = (uint8_t)next_number();
    GESTURE_STATE = (uint8_t)next_number();
    PALM_HOLDOFF = (uint8_t)next_number();
    uint8_t report0 = (uint8_t)next_number();
    uint32_t ack = (uint32_t)next_number();
    for (uint32_t i = 0; i < 7; i++)
        REPORT[i] = (uint8_t)(0x11 * (i + 1));
    REPORT[0] = report0;
    I2C_BASE = 0x1234;
    hook_calls = 0;
    build_calls = 0;
    build_base = 0;
    build_int_port = 0;
    build_sent = 0;
    build_passes = 0;
    reset_delay();
    report0_accesses = 0;
    ack_at = ack;
    track_report_writes();
    publish();
    note_report_writes();
    ack_at = 0;
    uint32_t accesses = report0_accesses;
    printf("%u %u %u", INT_PORT, RECAL_MARK, REPORT_SENT);
    print_bytes(REPORT, 7);
    printf(" %" PRIu32 " %" PRIu32 " %" PRIu32 " %" PRIu32 " %" PRIu32 " %" PRIu32 " %" PRIu32 " %" PRIu32
           " %" PRIu32 " %" PRIu32 " %" PRIu32 " %" PRIu32 "\n",
           hook_calls, delay_calls, delay_units, delay_int_port, build_calls, build_base, build_int_port, build_sent,
           build_passes, I2C_BASE, accesses, report_order);
}

static void run_release(void)
{
    set_report_state();
    hook_calls = 0;
    int_release();
    printf("%u\n", INT_PORT);
}

static volatile uint8_t *trk_scalar(uint32_t k)
{
    static const uint32_t addresses[TRK_SCALARS] = {0x20000ab2, 0x20000a1f, 0x20000a23, 0x20000a49, 0x20000006,
                                                    0x20000a71, 0x20000a1e, 0x20000a1d, 0x20000a31};
    return host_address(addresses[k]);
}

static void run_trk(void)
{
    uint32_t function = (uint32_t)next_number();
    uint32_t a = (uint32_t)next_number();
    uint32_t b = (uint32_t)next_number();
    memset(cfg, 0, sizeof cfg);
    uint32_t pairs = (uint32_t)next_number();
    for (uint32_t i = 0; i < pairs; i++) {
        uint32_t offset = (uint32_t)next_number();
        cfg[offset] = (uint8_t)next_number();
    }
    for (uint32_t k = 0; k < TRK_SCALARS; k++) {
        if (k == 4)
            NO_CAND_FRAMES = (uint16_t)next_number();
        else
            *trk_scalar(k) = (uint8_t)next_number();
    }
    read_bytes(SLOT_RECORDS, 6 * SLOT_SIZE);
    read_bytes(CANDIDATES, 6 * CAND_SIZE);
    read_bytes(RAW_DIFF, TRK_SCRATCH);
    script.cost_result = (uint32_t)next_number();
    script.cost_live = (uint32_t)next_number();
    for (uint32_t i = 0; i < 6; i++)
        script.cost_s2c[i] = (uint8_t)next_number();
    for (uint32_t i = 0; i < 6; i++)
        script.assign_c2s[i] = (uint8_t)next_number();
    script.smooth_dx = (int32_t)next_number();
    script.smooth_dy = (int32_t)next_number();
    script.gesture_result = (uint32_t)next_number();
    trk_call_count = 0;
    uint32_t result = 0;
    if (function == 0)
        tracker();
    else if (function == 1)
        result = trk_rule(a, b);
    else if (function == 2)
        trk_smooth_post(a);
    else
        gesture_post();
    printf("%" PRIu32, result);
    for (uint32_t k = 0; k < TRK_SCALARS; k++)
        printf(" %u", k == 4 ? NO_CAND_FRAMES : *trk_scalar(k));
    print_bytes(SLOT_RECORDS, 6 * SLOT_SIZE);
    print_bytes(RAW_DIFF, TRK_SCRATCH);
    printf(" %" PRIu32, trk_call_count);
    for (uint32_t i = 0; i < trk_call_count; i++)
        for (uint32_t f = 0; f < TRK_CALL_FIELDS; f++)
            printf(" %" PRIu32, trk_calls[i][f]);
    printf("\n");
}

#define I2C_WINDOW 0x20000010u
#define I2C_WINDOW_SIZE 0x200u
#define I2C_MAX_CALLS 64u

static uint32_t i2c_calls[I2C_MAX_CALLS][3];
static uint32_t i2c_call_count;

static void log_i2c_call(uint32_t kind, uint32_t value)
{
    if (i2c_call_count == I2C_MAX_CALLS) {
        fprintf(stderr, "too many calls\n");
        abort();
    }
    uint32_t *call = i2c_calls[i2c_call_count++];
    call[0] = kind;
    call[1] = value;
    call[2] = TICK;
}

void rom_d1xx_dispatch(uint32_t command)
{
    log_i2c_call(1, command);
}

void rom_timer_load(uint32_t units)
{
    log_i2c_call(2, units);
}

void rom_irq3_line_done(void)
{
    abort();
}

static void run_i2c(void)
{
    for (uint32_t i = 0; i < FLASH_SIZE; i++)
        flash[i] = (uint8_t)(i * 7u + 3u);
    i2c_call_count = 0;
    read_bytes(MEMBYTES(I2C_WINDOW), I2C_WINDOW_SIZE);
    FLAGS = (uint8_t)next_number();
    I2C_BASE = (uint32_t)next_number();
    I2C_INDEX = (uint32_t)next_number();
    I2C_BYTE_COUNT = (uint8_t)next_number();
    FRAME_COUNTER = (uint32_t)next_number();
    TICK = (uint8_t)next_number();
    HALT_FLAG = (uint8_t)next_number();
    I2C_CONTROL = (uint16_t)next_number();
    uint32_t events = (uint32_t)next_number();
    for (uint32_t e = 0; e < events; e++) {
        I2C_EVENT = (uint16_t)next_number();
        I2C_DATA = (uint16_t)next_number();
        irq4_i2c();
        printf("%s%u %u %" PRIu32 " %" PRIu32 " %u %u %u", e ? " " : "", I2C_EVENT, I2C_DATA, I2C_BASE, I2C_INDEX,
               I2C_BYTE_COUNT, FLAGS, I2C_CONTROL);
    }
    printf(" %u %u", TICK, HALT_FLAG);
    print_bytes(MEMBYTES(I2C_WINDOW), I2C_WINDOW_SIZE);
    printf(" %" PRIu32, i2c_call_count);
    for (uint32_t i = 0; i < i2c_call_count; i++)
        printf(" %" PRIu32 " %" PRIu32 " %" PRIu32, i2c_calls[i][0], i2c_calls[i][1], i2c_calls[i][2]);
    printf("\n");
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
        else if (strcmp(command, "trk") == 0)
            run_trk();
        else if (strcmp(command, "i2c") == 0)
            run_i2c();
        else
            return 2;
    }
    return 0;
}
