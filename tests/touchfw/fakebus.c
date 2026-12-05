#include <errno.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <linux/gpio.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>

#define MS 1000000ull
#define US 1000ull
#define NEVER UINT64_MAX
#define BOOT_NS (28 * MS)
#define BOOT_ACK_NS (6 * MS)
#define CAL_NS 225270000ull
#define PULSE_NS 12130000ull
#define SCAN_ODD_NS 6720000ull
#define SCAN_EVEN_NS 7650000ull
#define SCAN_FULL_NS 12375000ull
#define P1_NS 9098000ull
#define P2_NS 12044000ull
#define OFFER_NS 33000000ull
#define FIRST_EV_NS (66 * MS)
#define BYTE_NS (90 * US)
#define CALL_NS US
#define STOP_EARLY_NS (175 * US)
#define QUIET_NS (60 * MS)
#define RESET_MIN_NS (5 * MS)
#define PAUSE_NS (100 * MS)
#define RESTORE_CHECK_NS (600 * MS)
#define FD_I2C 901
#define FD_CHIP 902
#define FD_RESET 903
#define FD_INT 904
#define DRIVER_LINK "/sys/bus/i2c/drivers/Hynitron-TS/1-005a"

int cstfw_main(int argc, char **argv);

enum { IDX_NONE, IDX_D040, IDX_REPORT, IDX_INFO, IDX_SENTINEL, IDX_STALE };

static struct {
    int stop, div, seed, bound, busy, touch_a, touch_b, ureset_c, ureset_ms, nack, spike, stuck, eat, garble, ram, edgeoffer;
    int noreset, hang, noapp, nackmode, nackreq, nackack, nackaddr, sig, sigat, load, intpull, resetedges, gpiofail;
} cfg = { 0, 0, 1, 0, 0, -1, -1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 };

static uint64_t vt = 1000000 * MS;
static FILE *lg;
static uint32_t rng_state = 1;
static int replaying, replay_counting, reset_edge;
static uint64_t edge_times[4096], z_times[256];
static int edge_count, z_count;

static int in_reset, alive, mode, divider, intl = 1, offer, offer_mode, offer_len, offer_shift, release_pending, idx;
static int info_row, ureset_active, hung, noapp_now;
static uint64_t app_t, boot_t, publish_t, frame_start, frames_since_cal, offer_end, pulse_end, ureset_t, ureset_boot;
static uint32_t counter, counter2, snap_c, snap_c2;
static uint8_t payload[270], report[28];
static int garbled;

static uint64_t first_release, last_release, last_mode_cmd_t, pause_after;
static int tool_releases, mode_cmds, nonentry_cmds, tool_int_last = -1, d040_writes, sub_reset;
static int violations, bus_calls, gpio_calls, eaten, exposures, exposures_now, served, late_checks, nack_armed, nacks;
static uint32_t last_c_returned;
static int have_c_returned, reset_since_c;
static char served_modes[4096];
static uint64_t last_poll_t, poll_gap, last_chip_reset_t;
static int resets_since_release, line_low, pulses, sig_sent, k_mode, k_req, k_ack, k_addr, check_n, check_pending;
static int cur_d040, prev_d040, prev_offer, gpio_sets, eh_n, eh_level0;
static uint64_t low_t, prev_end, eh_t[512];
static int eh_v[512];
static int64_t check_c[8];

static const uint8_t info_rows[7][4] = {
    { 0x0d, 0x00, 0x08, 0x00 }, { 0xe0, 0x01, 0xe0, 0x01 }, { 0xdc, 0x5f, 0xca, 0xca }, { 0x02, 0x03, 0x00, 0x00 },
    { 0x01, 0x4b, 0xa8, 0x00 }, { 0x01, 0x00, 0x00, 0x03 }, { 0x28, 0x8f, 0x09, 0x42 },
};

static uint32_t
rnd(void)
{
    rng_state ^= rng_state << 13;
    rng_state ^= rng_state >> 17;
    rng_state ^= rng_state << 5;
    return rng_state;
}

static int
chance(int permille)
{
    return permille > 0 && (int)(rnd() % 1000) < permille;
}

static void
logf_(const char *fmt, ...)
{
    va_list ap;

    if (!lg)
        return;
    fprintf(lg, "%.4f ", (double)(vt - 1000000 * MS) / MS);
    va_start(ap, fmt);
    vfprintf(lg, fmt, ap);
    va_end(ap);
    fputc('\n', lg);
}

static void
violation(const char *what)
{
    if (replaying)
        return;
    violations++;
    logf_("VIOLATION %s", what);
}


static void
set_int(int v)
{
    if (v == intl)
        return;
    intl = v;
    if (eh_n < 512) {
        eh_t[eh_n] = vt;
        eh_v[eh_n++] = v;
    }
    logf_("edge %c", v ? 'R' : 'F');
    if (replaying && replay_counting && !reset_edge && edge_count < 4096) {
        edge_times[edge_count++] = vt;
        printf("E %c %.4f\n", v ? 'R' : 'F', (double)(vt - 1000000 * MS) / MS);
    }
}

static uint64_t
period(void)
{
    if (frames_since_cal <= 3)
        return 0;
    return frames_since_cal < 200 ? P1_NS : P2_NS;
}

static uint64_t
scan_time(void)
{
    if (frames_since_cal >= 1 && frames_since_cal <= 3)
        return SCAN_FULL_NS;
    return counter & 1 ? SCAN_ODD_NS : SCAN_EVEN_NS;
}

static int
touching(void)
{
    uint64_t a, b;

    if (cfg.touch_a < 0 || !first_release)
        return 0;
    a = first_release + (uint64_t)cfg.touch_a * MS;
    b = first_release + (uint64_t)cfg.touch_b * MS;
    return vt >= a && vt < b;
}

static void
next_frame(uint64_t t)
{
    uint64_t fs = frame_start + period();

    counter2++;
    if (fs < t)
        fs = t;
    frame_start = fs;
    counter++;
    frames_since_cal++;
    publish_t = fs + scan_time();
}

static void
build_payload(int m)
{
    int touch = touching();

    memset(payload, 0, sizeof(payload));
    if (m == 4) {
        for (int i = 0; i < 104; i++)
            payload[i] = (uint8_t)(0x13 + (i * 7) % 16);
        payload[104] = 0xb4;
        payload[105] = 0x00;
        payload[106] = 0x40;
        payload[107] = 0x0a;
        payload[108] = 0x0c;
        payload[109] = 0x15;
        payload[110] = 0x03;
        payload[111] = 0x9b;
        payload[112] = 0x04;
        payload[113] = 0x14;
        payload[114] = 0x06;
        for (int i = 123; i < 136; i++)
            payload[i] = (uint8_t)(0x96 + i % 6);
        for (int i = 136; i < 152; i++)
            payload[i] = (uint8_t)(1 + i % 8);
    } else {
        for (int i = 0; i < 104; i++) {
            if (m == 1) {
                payload[i] = (uint8_t)(150 + i % 7 + (int)(rnd() % 5) - 2 - (touch && (i == 50 || i == 51) ? 60 : 0));
            } else {
                int d = ((counter + i / 8) & 1) ? (int)(rnd() % 3) - 1 : 0;

                if (touch && (i == 50 || i == 51))
                    d = 60;
                payload[i] = (uint8_t)(d & 0xff);
                payload[104 + i] = (uint8_t)((d >> 8) & 0xff);
            }
        }
        payload[211] = 37;
        for (int i = 212; i < 254; i++)
            payload[i] = 0x10;
        for (int i = 254; i < 270; i++)
            payload[i] = (uint8_t)(0x90 + i % 8);
    }
    garbled = chance(cfg.garble);
    if (garbled)
        for (int i = 0; i < 270; i++)
            payload[i] = (uint8_t)rnd();
}

static void
start_offer(int m, int len)
{
    build_payload(m);
    offer = 1;
    offer_mode = m;
    offer_len = len;
    offer_shift = 0;
    offer_end = cfg.stuck ? NEVER : vt + OFFER_NS;
    publish_t = NEVER;
    if (cfg.edgeoffer)
        set_int(0);
    set_int(1);
    logf_("offer %d", m);
}

static void
end_offer(uint64_t t)
{
    offer = 0;
    set_int(0);
    next_frame(t);
}

static void
publish(void)
{
    uint64_t t = publish_t;

    switch (mode) {
    case 0:
    case 7:
        if (release_pending) {
            release_pending = 0;
            report[0] = 0;
            report[5] = 0;
            report[6] = 0xab;
            if (mode == 0) {
                set_int(0);
                pulse_end = t + PULSE_NS;
            }
        } else if (mode == 0 && touching()) {
            report[0] = 0x06;
            report[1] = 0x0e;
            report[2] = 0x0c;
            report[3] = 0x88;
            report[4] = 0x30;
            report[5] = 1;
            report[6] = 0xab;
            set_int(0);
            pulse_end = t + PULSE_NS;
        }
        next_frame(t);
        break;
    case 1:
    case 5:
        if (divider >= 2) {
            divider = 0;
            start_offer(mode, 270);
        } else {
            divider++;
            next_frame(t);
        }
        break;
    case 4:
        mode = 3;
        start_offer(4, 152);
        break;
    default:
        next_frame(t);
        break;
    }
}

static int
divider_policy(void)
{
    return cfg.div >= 0 ? cfg.div : (int)(rnd() % 256);
}

static void
app_start(void)
{
    alive = 1;
    mode = 0;
    counter = 1;
    counter2 = 0;
    frames_since_cal = 0;
    frame_start = app_t;
    publish_t = app_t + CAL_NS;
    release_pending = 1;
    for (int i = 1; i < 5; i++)
        report[i] = cfg.ram ? (uint8_t)rnd() : 0;
    set_int(1);
    logf_("app start");
    if (hung || noapp_now) {
        publish_t = NEVER;
        logf_(hung ? "app hung" : "no application");
    }
}

static void
chip_reset_at(uint64_t t, int unexpected)
{
    alive = 0;
    offer = 0;
    pulse_end = 0;
    publish_t = NEVER;
    boot_t = t;
    app_t = t + BOOT_NS;
    divider = divider_policy();
    idx = IDX_NONE;
    resets_since_release++;
    last_chip_reset_t = t;
    if (unexpected) {
        ureset_active = 1;
        ureset_boot = t;
        exposures_now = 0;
        logf_("unexpected reset");
    }
}

static void
advance(uint64_t t)
{
    for (;;) {
        uint64_t next = NEVER;
        int ev = 0;

        if (!alive && !in_reset && app_t <= t && app_t < next) {
            next = app_t;
            ev = 1;
        }
        if (ureset_t && ureset_t <= t && ureset_t < next) {
            next = ureset_t;
            ev = 2;
        }
        if (alive && offer && offer_end <= t && offer_end < next) {
            next = offer_end;
            ev = 3;
        }
        if (alive && pulse_end && pulse_end <= t && pulse_end < next) {
            next = pulse_end;
            ev = 4;
        }
        if (alive && !offer && publish_t <= t && publish_t < next) {
            next = publish_t;
            ev = 5;
        }
        if (!ev)
            break;
        if (next > vt)
            vt = next;
        switch (ev) {
        case 1:
            app_start();
            break;
        case 2:
            ureset_t = 0;
            set_int(cfg.intpull);
            chip_reset_at(next, 1);
            break;
        case 3:
            end_offer(next);
            break;
        case 4:
            pulse_end = 0;
            set_int(1);
            break;
        case 5:
            publish();
            break;
        }
    }
    if (t > vt)
        vt = t;
}

static void
tick(uint64_t ns)
{
    vt += ns;
    advance(vt);
}

static int
allowed_write(const uint8_t *d, int n)
{
    static const uint8_t rec_set[7][3] = {
        { 0xd1, 0x0a, 0 }, { 0xd1, 0x0c, 0 }, { 0xd1, 0x0d, 0 }, { 0x80, 0x01, 0 },
        { 0xd0, 0x40, 0 }, { 0xd0, 0x00, 0 }, { 0xd0, 0x00, 0xab },
    };
    static const uint8_t reset_set[9][2] = {
        { 0xd1, 0x01 }, { 0xd1, 0xf4 }, { 0xd1, 0xf8 }, { 0xd1, 0xfc }, { 0xd2, 0x00 },
        { 0xd2, 0x04 }, { 0xd2, 0x08 }, { 0xd2, 0x0c }, { 0xd1, 0x09 },
    };

    if (sub_reset) {
        for (int i = 0; i < 9; i++)
            if (n == 2 && d[0] == reset_set[i][0] && d[1] == reset_set[i][1])
                return 1;
        return 0;
    }
    for (int i = 0; i < 7; i++) {
        int len = rec_set[i][2] ? 3 : 2;

        if (n == len && !memcmp(d, rec_set[i], (size_t)len))
            return 1;
    }
    return 0;
}

static int
tail_chunks(int len, int n)
{
    static const int ends270[6] = { 104, 208, 212, 254, 262, 270 };
    static const int ends152[6] = { 104, 115, 123, 136, 144, 152 };
    const int *e = len == 270 ? ends270 : ends152;
    int k = 0;

    for (int i = 0; i < 6; i++)
        k += e[i] >= n + offer_shift;
    return k ? k : 1;
}

static void
write_msg(const uint8_t *d, int n, uint64_t t0)
{
    char hex[64] = "";

    for (int i = 0; i < n && i < 20; i++)
        snprintf(hex + 2 * i, sizeof(hex) - 2 * (size_t)i, "%02x", d[i]);
    logf_("w %s", hex);
    if (!allowed_write(d, n))
        violation("write outside the allowlist");
    if (n >= 1 && d[0] == 0xa0)
        violation("boot loader byte");
    if (n >= 2 && d[0] == 0xd0 && d[1] == 0x40 && tool_releases && t0 >= last_release + RESTORE_CHECK_NS)
        check_pending = 1;
    if (n == 2 && d[0] == 0xd1 && (d[1] == 0x0a || d[1] == 0x0c || d[1] == 0x0d)) {
        mode_cmds++;
        if (tool_int_last == 1 && !(mode_cmds == 1 && d[1] != 0x0c))
            violation("mode command sent on INT high");
        if (mode_cmds > 1 && ++nonentry_cmds == cfg.eat && alive && !offer && (mode == 1 || mode == 5))
            start_offer(mode, 270);
        last_mode_cmd_t = t0;
    }
    if (offer == 1) {
        if (cfg.stuck && !(n >= 2 && d[0] == 0x80 && d[1] == 0x01))
            return;
        if (n >= 2 && d[0] == 0x80 && d[1] == 0x01) {
            offer = 2;
            offer_shift = cfg.stop;
            offer_end = t0 + FIRST_EV_NS + 5 * OFFER_NS;
            return;
        }
        eaten++;
        logf_("eaten");
        if (n == 2 && d[0] == 0xd0)
            idx = IDX_STALE;
        end_offer(t0);
        return;
    }
    if (offer) {
        violation("write during a dump");
        end_offer(t0);
        if (!replaying)
            return;
    }
    if (noapp_now) {
        idx = IDX_SENTINEL;
        return;
    }
    if (n == 2 && d[0] == 0xd1) {
        switch (d[1]) {
        case 0x0a:
            mode = 1;
            break;
        case 0x0c:
            mode = 4;
            break;
        case 0x0d:
            mode = 5;
            break;
        case 0x09:
            mode = 0;
            break;
        case 0x01:
            mode = 7;
            break;
        case 0xf4:
        case 0xf8:
        case 0xfc:
            idx = IDX_INFO;
            info_row = (d[1] - 0xf4) / 4;
            return;
        default:
            violation("command outside the allowlist");
            break;
        }
        idx = IDX_NONE;
        return;
    }
    if (n == 2 && d[0] == 0xd2 && d[1] <= 0x0c && !(d[1] & 3)) {
        idx = IDX_INFO;
        info_row = 3 + d[1] / 4;
        return;
    }
    if (n >= 2 && d[0] == 0xd0 && d[1] == 0x40) {
        idx = IDX_D040;
        snap_c = counter;
        snap_c2 = counter2;
        return;
    }
    if (n == 2 && d[0] == 0xd0 && d[1] == 0x00) {
        idx = IDX_REPORT;
        return;
    }
    if (n == 3 && d[0] == 0xd0 && d[1] == 0x00 && d[2] == 0xab) {
        report[0] = 0xab;
        idx = IDX_NONE;
        return;
    }
    idx = IDX_SENTINEL;
}

static void
read_msg(uint8_t *b, int n, uint64_t t0, uint64_t t1)
{
    if (check_pending) {
        check_pending = 0;
        if (check_n < 8)
            check_c[check_n++] = idx == IDX_D040 && !offer ? (int64_t)snap_c : -1;
    }
    if (offer == 2) {
        for (int i = 0; i < n; i++)
            b[i] = offer_shift + i < offer_len ? payload[offer_shift + i] : 0xff;
        served++;
        if (strlen(served_modes) + 3 < sizeof(served_modes))
            snprintf(served_modes + strlen(served_modes), sizeof(served_modes) - strlen(served_modes), "%c",
                     garbled ? 'g' : offer_mode == 5 && n < 208 ? 'u' : '0' + offer_mode);
        logf_("served %d %d %d", offer_mode, n, offer_shift);
        offer = 3;
        offer_end = cfg.stuck ? NEVER : cfg.stop ? t1 - STOP_EARLY_NS : t1 + (uint64_t)tail_chunks(offer_len, n) * OFFER_NS;
        return;
    }
    if (offer == 1 && !prev_offer && t0 < prev_end + MS) {
        eaten++;
        logf_("offer started inside a transaction, read taken as a bad request");
        for (int i = 0; i < n; i++)
            b[i] = (uint8_t)rnd();
        idx = IDX_SENTINEL;
        end_offer(t1);
        return;
    }
    if (offer) {
        violation("read during an offer");
        memset(b, 0xa5, (size_t)n);
        if (offer == 1)
            end_offer(t1);
        return;
    }
    if (idx == IDX_D040) {
        uint8_t c[11];
        int sum;

        c[0] = (uint8_t)(snap_c >> 24);
        c[1] = (uint8_t)(snap_c >> 16);
        c[2] = (uint8_t)(snap_c >> 8);
        c[3] = (uint8_t)snap_c;
        sum = 0xa5 + c[0] + c[1] + c[2] + c[3];
        c[4] = (uint8_t)(sum >> 8);
        c[5] = (uint8_t)sum;
        c[6] = 2;
        c[7] = (uint8_t)snap_c2;
        c[8] = (uint8_t)(snap_c2 >> 8);
        c[9] = (uint8_t)(snap_c2 >> 16);
        c[10] = (uint8_t)(snap_c2 >> 24);
        for (int i = 0; i < n; i++)
            b[i] = i < 11 ? c[i] : 0xa5;
        if (have_c_returned && snap_c < last_c_returned && !reset_since_c)
            pause_after = t1 + PAUSE_NS;
        last_c_returned = snap_c;
        have_c_returned = 1;
        reset_since_c = 0;
        idx = IDX_SENTINEL;
        return;
    }
    for (int i = 0; i < n; i++) {
        if (idx == IDX_REPORT)
            b[i] = i < 28 ? report[i] : 0xa5;
        else if (idx == IDX_INFO)
            b[i] = i < 4 ? info_rows[info_row][i] : 0xa5;
        else if (idx == IDX_STALE)
            b[i] = (uint8_t)rnd();
        else
            b[i] = 0xa5;
    }
    idx = IDX_SENTINEL;
}

static int
chosen_nack(const uint8_t *d, int n)
{
    if (n == 2 && d[0] == 0xd1 && (d[1] == 0x0a || d[1] == 0x0c || d[1] == 0x0d))
        return ++k_mode == cfg.nackmode;
    if (n == 2 && d[0] == 0x80 && d[1] == 0x01)
        return ++k_req == cfg.nackreq;
    if (n == 3 && d[0] == 0xd0 && d[1] == 0x00 && d[2] == 0xab)
        return ++k_ack == cfg.nackack;
    if (n == 2 && d[0] == 0xd0)
        return ++k_addr == cfg.nackaddr;
    return 0;
}


static int
bus(struct i2c_msg *m)
{
    int rd = m->flags & I2C_M_RD;
    uint64_t t0, t1;

    tick(CALL_NS);
    t0 = vt;
    t1 = t0 + (uint64_t)(1 + m->len) * BYTE_NS;
    bus_calls++;
    if (rd)
        cur_d040 = prev_d040 && t0 < prev_end + MS;
    else
        cur_d040 = m->len >= 2 && m->buf[0] == 0xd0 && m->buf[1] == 0x40;
    if (!rd && cur_d040 && tool_releases && t0 >= last_release + RESTORE_CHECK_NS)
        late_checks++;
    if (!rd && m->len >= 2 && m->buf[0] == 0xd0 && m->buf[1] == 0x40 && cfg.ureset_c && ++d040_writes == cfg.ureset_c &&
        alive) {
        set_int(cfg.intpull);
        chip_reset_at(t0 - 10 * MS, 1);
    }
    if (tool_releases && t0 < last_release + QUIET_NS)
        violation("transaction within 60 ms of a reset release");
    if (t0 < pause_after)
        violation("transaction within 100 ms after a refused transfer, a bad check sum or a stepped counter");
    if (in_reset || !alive) {
        if (!in_reset && t0 >= boot_t + BOOT_ACK_NS && t0 < app_t) {
            if (ureset_active && boot_t == ureset_boot) {
                exposures++;
                if (++exposures_now > 1)
                    violation("second transaction in the boot window after an unexpected reset");
            } else {
                violation("transaction in the boot window");
            }
        }
        logf_("nack (chip not running)");
        vt = t1;
        advance(vt);
        pause_after = t1 + PAUSE_NS;
        errno = EIO;
        return -1;
    }
    if ((!rd && chosen_nack(m->buf, m->len)) || (nack_armed && chance(cfg.nack))) {
        nacks++;
        logf_("nack (injected)");
        vt = t1;
        advance(vt);
        pause_after = t1 + PAUSE_NS;
        errno = EIO;
        return -1;
    }
    if (rd) {
        read_msg(m->buf, m->len, t0, t1);
    } else {
        prev_offer = offer;
        write_msg(m->buf, m->len, t0);
        prev_d040 = cur_d040;
        prev_end = t1;
    }
    nack_armed = 1;
    vt = t1;
    advance(vt);
    return 0;
}

static void
gpio_set_reset(int v)
{
    tick(CALL_NS);
    gpio_calls++;
    if (!v) {
        if (line_low)
            return;
        line_low = 1;
        low_t = vt;
        pulses++;
        logf_("reset low");
        if (cfg.noreset && pulses >= cfg.noreset) {
            logf_("reset ignored by the chip");
            return;
        }
        in_reset = 1;
        alive = 0;
        offer = 0;
        pulse_end = 0;
        publish_t = NEVER;
        reset_edge = !cfg.resetedges;
        set_int(cfg.intpull);
        reset_edge = 0;
        return;
    }
    if (!line_low)
        return;
    line_low = 0;
    if (vt - low_t < RESET_MIN_NS)
        violation("reset pulse shorter than 5 ms");
    last_release = vt;
    if (!first_release) {
        first_release = vt;
        if (cfg.ureset_ms)
            ureset_t = vt + (uint64_t)cfg.ureset_ms * MS;
    }
    tool_releases++;
    reset_since_c = 1;
    late_checks = 0;
    check_n = 0;
    check_pending = 0;
    eh_n = 0;
    eh_level0 = intl;
    resets_since_release = 0;
    last_poll_t = 0;
    poll_gap = 0;
    pause_after = 0;
    logf_("reset release");
    if (!in_reset)
        return;
    in_reset = 0;
    hung = cfg.hang && pulses >= cfg.hang;
    noapp_now = cfg.noapp && pulses == cfg.noapp;
    chip_reset_at(vt, 0);
}

int
fake_ioctl(int fd, unsigned long req, ...)
{
    va_list ap;
    void *arg;

    va_start(ap, req);
    arg = va_arg(ap, void *);
    va_end(ap);
    if (fd == FD_I2C && req == I2C_RDWR) {
        struct i2c_rdwr_ioctl_data *d = arg;


        for (uint32_t i = 0; i < d->nmsgs; i++)
            if (bus(&d->msgs[i]))
                return -1;
        return (int)d->nmsgs;
    }
    if (fd == FD_CHIP && req == GPIO_GET_CHIPINFO_IOCTL) {
        struct gpiochip_info *c = arg;

        memset(c, 0, sizeof(*c));
        strcpy(c->label, "gpio0");
        c->lines = 32;
        return 0;
    }
    if (fd == FD_CHIP && req == GPIO_GET_LINEINFO_IOCTL) {
        struct gpioline_info *l = arg;

        l->flags = cfg.busy && l->line_offset == 12 ? GPIOLINE_FLAG_KERNEL : 0;
        strcpy(l->consumer, l->flags ? "reset" : "");
        return 0;
    }
    if (fd == FD_CHIP && req == GPIO_GET_LINEHANDLE_IOCTL) {
        struct gpiohandle_request *r = arg;

        gpio_calls++;
        r->fd = r->lineoffsets[0] == 12 ? FD_RESET : FD_INT;
        return 0;
    }
    if (fd == FD_INT && req == GPIOHANDLE_GET_LINE_VALUES_IOCTL) {
        struct gpiohandle_data *v = arg;

        tick(CALL_NS);
        gpio_calls++;
        v->values[0] = (uint8_t)intl;
        tool_int_last = intl;
        if (tool_releases && vt >= last_release + 150 * MS && vt <= last_release + RESTORE_CHECK_NS) {
            if (last_poll_t && vt - last_poll_t > poll_gap)
                poll_gap = vt - last_poll_t;
            last_poll_t = vt;
        }
        return 0;
    }
    if (fd == FD_RESET && req == GPIOHANDLE_SET_LINE_VALUES_IOCTL) {
        struct gpiohandle_data *v = arg;

        if (++gpio_sets == cfg.gpiofail) {
            tick(CALL_NS);
            logf_("reset line write %d refused", gpio_sets);
            errno = EIO;
            return -1;
        }
        gpio_set_reset(v->values[0]);
        return 0;
    }
    errno = EINVAL;
    return -1;
}

int
fake_open(const char *path, int flags, ...)
{
    (void)flags;
    if (!strcmp(path, "/dev/i2c-1"))
        return FD_I2C;
    if (!strcmp(path, "/dev/gpiochip0"))
        return FD_CHIP;
    errno = ENOENT;
    return -1;
}

int
fake_access(const char *path, int how)
{
    (void)how;
    if (!strcmp(path, DRIVER_LINK) && cfg.bound)
        return 0;
    errno = ENOENT;
    return -1;
}

int
fake_clock_gettime(clockid_t clk, struct timespec *ts)
{
    uint64_t t;

    tick(CALL_NS);
    t = clk == CLOCK_REALTIME ? vt + 1764000000ull * 1000000000ull : vt;
    ts->tv_sec = (time_t)(t / 1000000000ull);
    ts->tv_nsec = (long)(t % 1000000000ull);
    return 0;
}

static int
release_pulse(void)
{
    uint64_t a = last_release + 150 * MS, b = last_release + RESTORE_CHECK_NS;
    int level = eh_level0;

    for (int i = 0; i < eh_n; i++) {
        if (eh_t[i] <= a)
            level = eh_v[i];
        else if (eh_t[i] <= b && !eh_v[i])
            return 1;
    }
    return !level;
}

static int
check_should_pass(void)
{
    if ((!release_pulse() && poll_gap < 8 * MS) || check_n != 3)
        return 0;
    for (int i = 0; i < 3; i++)
        if (check_c[i] < 0 || check_c[i] >= 200 || (!i && check_c[i] > 60) || (i && check_c[i] < check_c[i - 1] + 5))
            return 0;
    return 1;
}

static void
summary(const char *rc)
{
    if (!lg)
        return;
    fprintf(lg, "summary rc=%s violations=%d bus=%d gpio=%d served=%d eaten=%d exposures=%d nacks=%d modes=%s\n", rc,
            violations, bus_calls, gpio_calls, served, eaten, exposures, nacks, served_modes);
    fclose(lg);
    lg = NULL;
}

static int
state_io(int save)
{
    const char *path = getenv("FAKEBUS_STATE");
    FILE *f = path ? fopen(path, save ? "wb" : "rb") : NULL;
    struct {
        void *p;
        size_t n;
    } v[] = {
        { &vt, sizeof(vt) }, { &in_reset, sizeof(in_reset) }, { &alive, sizeof(alive) }, { &mode, sizeof(mode) },
        { &divider, sizeof(divider) }, { &intl, sizeof(intl) }, { &offer, sizeof(offer) },
        { &offer_mode, sizeof(offer_mode) }, { &offer_len, sizeof(offer_len) }, { &offer_shift, sizeof(offer_shift) },
        { &release_pending, sizeof(release_pending) }, { &idx, sizeof(idx) }, { &info_row, sizeof(info_row) },
        { &app_t, sizeof(app_t) }, { &boot_t, sizeof(boot_t) }, { &publish_t, sizeof(publish_t) },
        { &frame_start, sizeof(frame_start) }, { &frames_since_cal, sizeof(frames_since_cal) },
        { &offer_end, sizeof(offer_end) }, { &pulse_end, sizeof(pulse_end) }, { &counter, sizeof(counter) },
        { &counter2, sizeof(counter2) }, { &snap_c, sizeof(snap_c) }, { &snap_c2, sizeof(snap_c2) },
        { payload, sizeof(payload) }, { report, sizeof(report) }, { &garbled, sizeof(garbled) },
        { &rng_state, sizeof(rng_state) },
    };
    size_t done = 0, count = sizeof(v) / sizeof(v[0]);

    if (!f)
        return -1;
    for (size_t i = 0; i < count; i++)
        done += save ? fwrite(v[i].p, v[i].n, 1, f) : fread(v[i].p, v[i].n, 1, f);
    fclose(f);
    return done == count ? 0 : -1;
}

static void
deliver_signal(void)
{
    if (!cfg.sig || sig_sent || !first_release || vt < first_release + (uint64_t)cfg.sigat * MS || !offer)
        return;
    sig_sent = 1;
    logf_("signal %d in mode %d, offer state %d", cfg.sig, mode, offer);
    if (cfg.sig == SIGKILL) {
        if (state_io(1))
            violation("chip state not saved");
        summary("killed");
    }
    fflush(NULL);
    raise(cfg.sig);
    logf_("signal %d ignored", cfg.sig);
}

static void
sleep_virtual(uint64_t ns)
{
    if (chance(cfg.spike))
        ns += 45 * MS;
    vt += ns;
    advance(vt);
    deliver_signal();
}

int
fake_nanosleep(const struct timespec *req, struct timespec *rem)
{
    sleep_virtual((uint64_t)req->tv_sec * 1000000000ull + (uint64_t)req->tv_nsec);
    if (rem)
        memset(rem, 0, sizeof(*rem));
    return 0;
}

int
fake_usleep(useconds_t us)
{
    sleep_virtual((uint64_t)us * US);
    return 0;
}

static void
randomize(void)
{
    rng_state = (uint32_t)cfg.seed * 2654435761u + 7;
    cfg.stop = (int)(rnd() % 2);
    cfg.div = (int)(rnd() % 4);
    cfg.ram = (int)(rnd() % 2);
    cfg.nack = (int)(rnd() % 4) == 0 ? (int)(rnd() % 30) : 0;
    cfg.spike = (int)(rnd() % 3) == 0 ? (int)(rnd() % 5) : 0;
    cfg.garble = (int)(rnd() % 4) == 0 ? (int)(rnd() % 300) : 0;
    cfg.eat = (int)(rnd() % 3) == 0 ? 1 + (int)(rnd() % 6) : 0;
    if ((int)(rnd() % 3) == 0) {
        cfg.touch_a = 400 + (int)(rnd() % 1500);
        cfg.touch_b = cfg.touch_a + 200 + (int)(rnd() % 1500);
    }
    if ((int)(rnd() % 4) == 0)
        cfg.ureset_ms = 300 + (int)(rnd() % 2500);
    if ((int)(rnd() % 5) == 0)
        cfg.ureset_c = 1 + (int)(rnd() % 12);
    if ((int)(rnd() % 12) == 0)
        cfg.stuck = 1;
    cfg.intpull = (int)(rnd() % 2);
    if ((int)(rnd() % 20) == 0 && !cfg.stuck)
        cfg.noreset = 1 + (int)(rnd() % 2);
    if ((int)(rnd() % 20) == 0)
        cfg.hang = 1 + (int)(rnd() % 2);
    if ((int)(rnd() % 20) == 0)
        cfg.noapp = 1 + (int)(rnd() % 2);
    if ((int)(rnd() % 30) == 0)
        cfg.gpiofail = 1 + (int)(rnd() % 6);
    switch ((int)(rnd() % 24)) {
    case 0:
        cfg.nackmode = 1 + (int)(rnd() % 6);
        break;
    case 1:
        cfg.nackreq = 1 + (int)(rnd() % 6);
        break;
    case 2:
        cfg.nackack = 1 + (int)(rnd() % 3);
        break;
    case 3:
        cfg.nackaddr = 2 + (int)(rnd() % 10);
        break;
    }
}

static void
parse_cfg(const char *s)
{
    char buf[512];
    int want_random = 0;

    snprintf(buf, sizeof(buf), "%s", s ? s : "");
    for (char *tok = strtok(buf, ","); tok; tok = strtok(NULL, ",")) {
        char *eq = strchr(tok, '=');
        int v;

        if (!eq)
            continue;
        *eq = 0;
        v = atoi(eq + 1);
        if (!strcmp(tok, "stop"))
            cfg.stop = v;
        else if (!strcmp(tok, "div"))
            cfg.div = v;
        else if (!strcmp(tok, "seed"))
            cfg.seed = v;
        else if (!strcmp(tok, "bound"))
            cfg.bound = v;
        else if (!strcmp(tok, "busy"))
            cfg.busy = v;
        else if (!strcmp(tok, "touch")) {
            cfg.touch_a = v;
            cfg.touch_b = strchr(eq + 1, ':') ? atoi(strchr(eq + 1, ':') + 1) : v + 1000;
        } else if (!strcmp(tok, "ureset_c"))
            cfg.ureset_c = v;
        else if (!strcmp(tok, "ureset_ms"))
            cfg.ureset_ms = v;
        else if (!strcmp(tok, "nack"))
            cfg.nack = v;
        else if (!strcmp(tok, "spike"))
            cfg.spike = v;
        else if (!strcmp(tok, "stuck"))
            cfg.stuck = v;
        else if (!strcmp(tok, "eat"))
            cfg.eat = v;
        else if (!strcmp(tok, "garble"))
            cfg.garble = v;
        else if (!strcmp(tok, "ram"))
            cfg.ram = v;
        else if (!strcmp(tok, "edgeoffer"))
            cfg.edgeoffer = v;
        else if (!strcmp(tok, "noreset"))
            cfg.noreset = v;
        else if (!strcmp(tok, "hang"))
            cfg.hang = v;
        else if (!strcmp(tok, "noapp"))
            cfg.noapp = v;
        else if (!strcmp(tok, "nackmode"))
            cfg.nackmode = v;
        else if (!strcmp(tok, "nackreq"))
            cfg.nackreq = v;
        else if (!strcmp(tok, "nackack"))
            cfg.nackack = v;
        else if (!strcmp(tok, "nackaddr"))
            cfg.nackaddr = v;
        else if (!strcmp(tok, "sig"))
            cfg.sig = v;
        else if (!strcmp(tok, "sigat"))
            cfg.sigat = v;
        else if (!strcmp(tok, "load"))
            cfg.load = v;
        else if (!strcmp(tok, "intpull"))
            cfg.intpull = v;
        else if (!strcmp(tok, "resetedges"))
            cfg.resetedges = v;
        else if (!strcmp(tok, "gpiofail"))
            cfg.gpiofail = v;
        else if (!strcmp(tok, "random"))
            want_random = v;
    }
    if (want_random)
        randomize();
    rng_state = (uint32_t)cfg.seed * 2246822519u + 3;
}

static int
replay(const char *path)
{
    FILE *f = fopen(path, "r");
    char line[2048];
    uint64_t base = vt;

    if (!f)
        return 2;
    replaying = 1;
    while (fgets(line, sizeof(line), f)) {
        double off;
        char anchor[16], op[8], arg[1024] = "";
        uint64_t t, at = base;
        int k;

        if (sscanf(line, "%15s %lf %7s %1023s", anchor, &off, op, arg) < 3)
            continue;
        k = atoi(anchor + 1);
        if (anchor[0] == 'E') {
            uint64_t limit = vt + 2000 * MS;

            while (edge_count <= k && vt < limit)
                advance(vt + 10 * US);
            if (edge_count <= k) {
                printf("MISSING %d\n", k);
                continue;
            }
            at = edge_times[k];
        } else if (anchor[0] == 'Z') {
            at = k < z_count ? z_times[k] : vt;
        }
        t = at + (uint64_t)(off * MS);
        if (t > vt)
            advance(t);
        if (!strcmp(op, "Z")) {
            if (z_count < 256)
                z_times[z_count++] = vt;
            replay_counting = 1;
            gpio_set_reset(0);
            advance(vt + (uint64_t)(atof(arg) * MS));
            gpio_set_reset(1);
        } else if (!strcmp(op, "W") || !strcmp(op, "R")) {
            uint8_t b[512];
            struct i2c_msg m = { 0x5a, 0, 0, b };
            int len = 0;

            if (op[0] == 'W') {
                for (size_t i = 0; i + 1 < strlen(arg) && len < 512; i += 2) {
                    unsigned v;

                    sscanf(arg + i, "%2x", &v);
                    b[len++] = (uint8_t)v;
                }
            } else {
                len = atoi(arg);
                m.flags = I2C_M_RD;
            }
            m.len = (uint16_t)len;
            if (bus(&m)) {
                printf("N %.4f\n", (double)(vt - 1000000 * MS) / MS);
            } else if (op[0] == 'R') {
                printf("S %.4f %d ", (double)(vt - 1000000 * MS) / MS, len);
                for (int i = 0; i < len; i++)
                    printf("%02x", b[i]);
                printf("\n");
            }
        } else if (!strcmp(op, "END")) {
            break;
        }
    }
    fclose(f);
    return 0;
}

int
main(int argc, char **argv)
{
    char rcs[16];
    int rc, broken;

    parse_cfg(getenv("FAKEBUS"));
    lg = fopen(getenv("FAKEBUS_LOG") ? getenv("FAKEBUS_LOG") : "/dev/null", "w");
    alive = 1;
    mode = 0;
    counter = 4000;
    counter2 = 3999;
    frames_since_cal = 500;
    frame_start = vt;
    publish_t = vt + SCAN_ODD_NS;
    logf_("cfg stop=%d div=%d ram=%d nack=%d spike=%d garble=%d eat=%d touch=%d:%d ureset_ms=%d ureset_c=%d stuck=%d "
          "intpull=%d noreset=%d hang=%d noapp=%d nackmode=%d nackreq=%d nackack=%d nackaddr=%d",
          cfg.stop, cfg.div, cfg.ram, cfg.nack, cfg.spike, cfg.garble, cfg.eat, cfg.touch_a, cfg.touch_b, cfg.ureset_ms,
          cfg.ureset_c, cfg.stuck, cfg.intpull, cfg.noreset, cfg.hang, cfg.noapp, cfg.nackmode, cfg.nackreq, cfg.nackack,
          cfg.nackaddr);
    if (cfg.load) {
        if (state_io(0))
            violation("no saved chip state");
        logf_("state loaded: mode %d, offer state %d, counter %u", mode, offer, counter);
        vt += 1000 * MS;
        advance(vt);
    }
    if (argc >= 3 && !strcmp(argv[1], "--replay"))
        return replay(argv[2]);
    sub_reset = argc >= 2 && !strcmp(argv[1], "reset");
    rc = cstfw_main(argc, argv);
    broken = (cfg.noreset && pulses >= cfg.noreset && !resets_since_release &&
              !(alive && mode == 0 && last_chip_reset_t + 1000 * MS >= last_release)) ||
             hung || noapp_now;
    if (!sub_reset && tool_releases) {
        if (last_mode_cmd_t > last_release)
            violation("mode command after the last reset");
        if (!late_checks && release_pulse())
            violation("no restore check after the last reset");
        ureset_t = 0;
        if (check_should_pass() && rc == 4)
            violation("restore check reported failed although the chip answered as restored");
        if (!check_should_pass() && rc != 4)
            violation("restore check reported ok although the chip did not answer as restored");
        advance(vt + 1000 * MS);
        if (broken && check_should_pass())
            violation("restore check would pass on a chip whose reset had no effect");
        if (!broken && (!alive || mode != 0))
            violation("chip not back in mode 0 at exit");
    }
    if (!tool_releases && mode_cmds)
        violation("mode command without a reset");
    if (line_low)
        violation("reset line left low at exit");
    snprintf(rcs, sizeof(rcs), "%d", rc);
    summary(rcs);
    return rc;
}
