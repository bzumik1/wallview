#include <errno.h>
#include <fcntl.h>
#include <linux/gpio.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define ADDR 0x5a
#define I2C_DEV "/dev/i2c-1"
#define GPIOCHIP "/dev/gpiochip0"
#define GPIOCHIP_LABEL "gpio0"
#define RESET_LINE 12
#define INT_LINE 13
#define DRIVER_LINK "/sys/bus/i2c/drivers/Hynitron-TS/1-005a"
#define NODES 104
#define DUMP_MAX 270
#define QUIET_NS 60000000ull
#define SUSPECT_PAUSE_NS 100000000ull
#define REPORT_MIN_NS 150000000ull
#define REPORT_MAX_NS 800000000ull
#define LATE_ENTRY_NS 400000000ull
#define RESTORE_READ_NS 600000000ull
#define DUMP_FALL_NS 400000000ull
#define STUCK_NS 1000000000ull
#define SNAP_WAIT_NS 1000000000ull
#define FAST_FALL_NS 10000000ull
#define RESTORE_FIRST_MAX 60
#define POLL_GAP_NS 8000000ull
#define SHIFT1 1
#define FRAME4_COUNTER 5
#ifndef CSTFW_RECORD_ONLY
#define IMAGE_SIZE 7680
#define PAGE_SIZE 512
#define VENDOR_CHECKSUM 0x99630e41u
#endif

static int i2c;
static int reset_fd = -1;
static int int_fd = -1;
static uint64_t quiet_until;
static int quiet_after_error;
static uint32_t prev_counter;
static int have_prev_counter;

#ifndef CSTFW_RECORD_ONLY
static const uint8_t ident[20] = {
    0x0d, 0x00, 0x08, 0x00,
    0xe0, 0x01, 0xe0, 0x01,
    0xdc, 0x5f, 0xca, 0xca,
    0x02, 0x03, 0x00, 0x00,
    0x01, 0x4b, 0xa8, 0x00,
};
#endif

static void
sleep_ms(int ms)
{
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };

    while (nanosleep(&ts, &ts) < 0 && errno == EINTR)
        ;
}

static void
sleep_ns(uint64_t ns)
{
    struct timespec ts = { (time_t)(ns / 1000000000ull), (long)(ns % 1000000000ull) };

    while (nanosleep(&ts, &ts) < 0 && errno == EINTR)
        ;
}

static uint64_t
now_ns(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + ts.tv_nsec;
}

static void
quiet_for(uint64_t ns)
{
    uint64_t t = now_ns() + ns;

    if (t > quiet_until)
        quiet_until = t;
}

static uint32_t
le32(const uint8_t *p)
{
    return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24;
}

static int
xfer(struct i2c_msg *m, int n)
{
    struct i2c_rdwr_ioctl_data d = { m, (uint32_t)n };
    uint64_t t;

    while ((t = now_ns()) < quiet_until)
        sleep_ns(quiet_until - t);
    if (ioctl(i2c, I2C_RDWR, &d) == n)
        return 0;
    if (quiet_after_error)
        quiet_for(SUSPECT_PAUSE_NS);
    return -1;
}

static int
wr(const uint8_t *buf, int len)
{
    struct i2c_msg m = { ADDR, 0, (uint16_t)len, (uint8_t *)buf };

    return xfer(&m, 1);
}

static int
rd(uint16_t reg, uint8_t *buf, int len)
{
    uint8_t r[2] = { reg >> 8, reg & 0xff };
    struct i2c_msg m = { ADDR, I2C_M_RD, (uint16_t)len, buf };

    if (wr(r, 2))
        return -1;
    return xfer(&m, 1);
}

#ifndef CSTFW_RECORD_ONLY
static int
w3(uint8_t a, uint8_t b, uint8_t c)
{
    uint8_t buf[3] = { a, b, c };

    return wr(buf, 3);
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
wr5(const uint8_t *buf, int len)
{
    for (int i = 0; i < 5; i++) {
        if (wr(buf, len) == 0)
            return 0;
        sleep_ms(2);
    }
    return -1;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
rd5(uint16_t reg, uint8_t *buf, int len)
{
    for (int i = 0; i < 5; i++) {
        if (rd(reg, buf, len) == 0)
            return 0;
        sleep_ms(2);
    }
    return -1;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
w3r(uint8_t a, uint8_t b, uint8_t c)
{
    uint8_t buf[3] = { a, b, c };

    return wr5(buf, 3);
}
#endif

static int
line_set(int level)
{
    struct gpiohandle_data v = { .values = { (uint8_t)level } };

    for (int i = 0; i < 3; i++) {
        if (ioctl(reset_fd, GPIOHANDLE_SET_LINE_VALUES_IOCTL, &v) == 0)
            return 0;
        sleep_ms(1);
    }
    return -1;
}

static int
reset_pulse(int wait_ms)
{
    if (line_set(0)) {
        line_set(1);
        return -1;
    }
    sleep_ms(10);
    if (line_set(1))
        return -1;
    sleep_ms(wait_ms);
    return 0;
}

static int
open_line(int offset, uint32_t flags, const char *label, int *fd)
{
    struct gpiochip_info chipinfo = { 0 };
    struct gpioline_info line = { .line_offset = (uint32_t)offset };
    struct gpiohandle_request req = {
        .lineoffsets = { (uint32_t)offset },
        .flags = flags,
        .default_values = { 1 },
        .lines = 1,
    };
    int chip = open(GPIOCHIP, O_RDONLY);
    int rc = -1;

    if (chip < 0) {
        perror("cstfw: " GPIOCHIP);
        return -1;
    }
    if (ioctl(chip, GPIO_GET_CHIPINFO_IOCTL, &chipinfo) < 0 || strcmp(chipinfo.label, GPIOCHIP_LABEL)) {
        fprintf(stderr, "cstfw: %s is \"%s\", expected \"%s\"; line %d not touched\n", GPIOCHIP,
                chipinfo.label[0] ? chipinfo.label : "?", GPIOCHIP_LABEL, offset);
        goto out;
    }
    if (ioctl(chip, GPIO_GET_LINEINFO_IOCTL, &line) < 0 || (line.flags & GPIOLINE_FLAG_KERNEL)) {
        fprintf(stderr, "cstfw: line %d is in use (\"%s\"); is the driver still bound?\n", offset, line.consumer);
        goto out;
    }
    snprintf(req.consumer_label, sizeof(req.consumer_label), "%s", label);
    if (ioctl(chip, GPIO_GET_LINEHANDLE_IOCTL, &req) < 0) {
        perror("cstfw: gpio line");
        goto out;
    }
    *fd = req.fd;
    rc = 0;
out:
    close(chip);
    return rc;
}

static int
open_reset(void)
{
    return open_line(RESET_LINE, GPIOHANDLE_REQUEST_OUTPUT, "cstfw-reset", &reset_fd);
}

static int
info_read(uint8_t *out, int print)
{
    static const uint16_t regs[] = { 0xd1f4, 0xd1f8, 0xd1fc, 0xd200, 0xd204, 0xd208, 0xd20c };
    static const uint8_t start[2] = { 0xd1, 0x01 }, end[2] = { 0xd1, 0x09 };
    int rc = 0;

    if (wr(start, 2)) {
        perror("cstfw: info mode");
        return 1;
    }
    sleep_ms(10);
    for (unsigned i = 0; i < sizeof(regs) / sizeof(regs[0]); i++) {
        uint8_t b[4] = { 0 };

        if (rd(regs[i], b, 4)) {
            if (print)
                printf("%04x ERR\n", regs[i]);
            rc = 1;
            continue;
        }
        if (print)
            printf("%04x %02x %02x %02x %02x\n", regs[i], b[0], b[1], b[2], b[3]);
        if (out)
            memcpy(out + 4 * i, b, 4);
    }
    if (wr(end, 2))
        rc = 1;
    fflush(stdout);
    return rc;
}

#ifndef CSTFW_RECORD_ONLY
static int
enter_boot(void)
{
    uint8_t v = 0;

    if (reset_pulse(12))
        return -1;
    for (int i = 0; i < 30; i++) {
        int sent = w3(0xa0, 0x01, 0xaa) == 0;

        sleep_ms(6);
        if (!sent) {
            printf("try %d: A0 01 AA not acknowledged\n", i + 1);
            continue;
        }
        if (rd(0xa003, &v, 1)) {
            printf("try %d: 0xA003 read failed\n", i + 1);
            continue;
        }
        if (v == 0x55)
            return 0;
        printf("try %d: 0xA003 = %02x\n", i + 1, v);
    }
    return -1;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
boot_check(int read_checksum)
{
    int ok;

    if (open_reset())
        return 1;
    ok = enter_boot() == 0;
    printf("boot mode: %s\n", ok ? "entered (0xA003 = 0x55)" : "NOT entered");
    if (ok && read_checksum) {
        uint8_t a = 0, b[4] = { 0 };
        int have = rd(0xa000, &a, 1) == 0;

        printf("a000 %s%02x\n", have ? "" : "ERR ", a);
        if (have && a == 0x01 && rd(0xa008, b, 4) == 0)
            printf("a008 %02x %02x %02x %02x (checksum 0x%08x, vendor image 0x%08x)\n", b[0], b[1], b[2], b[3],
                   le32(b), VENDOR_CHECKSUM);
        else
            printf("no checksum available from the boot loader before programming\n");
    }
    if (reset_pulse(60))
        return 1;
    printf("after reset:\n");
    return info_read(NULL, 1) || !ok;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static uint32_t
image_checksum(const uint8_t *img)
{
    uint32_t sum = 0x55;

    for (int i = 0; i < 0x1dfc; i += 4)
        sum += le32(img + i);
    return sum;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
load_image(const char *path, uint8_t *img)
{
    FILE *f = fopen(path, "rb");
    size_t n;

    if (!f) {
        perror(path);
        return -1;
    }
    n = fread(img, 1, IMAGE_SIZE + 1, f);
    fclose(f);
    if (n != IMAGE_SIZE) {
        fprintf(stderr, "cstfw: %s: %zu bytes, expected %d\n", path, n, IMAGE_SIZE);
        return -1;
    }
    if (memcmp(img + 0x1de4, ident, sizeof(ident))) {
        fprintf(stderr, "cstfw: %s: trailer does not identify a CST226SE 13x8 480x480 project 0x4b01 image\n", path);
        return -1;
    }
    if (image_checksum(img) != le32(img + 0x1dfc)) {
        fprintf(stderr, "cstfw: %s: checksum 0x%08x does not match trailer 0x%08x\n", path, image_checksum(img),
                le32(img + 0x1dfc));
        return -1;
    }
    return 0;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
flash_once(const uint8_t *img)
{
    uint8_t v = 0, b[4] = { 0 };
    int ok;

    if (enter_boot()) {
        fprintf(stderr, "cstfw: boot mode not entered, nothing erased in this attempt\n");
        return -2;
    }
    if (w3r(0xa0, 0x06, 0x00))
        printf("A0 06 00 not acknowledged (continuing, as the vendor driver does)\n");
    for (int page = 0; page < IMAGE_SIZE / PAGE_SIZE; page++) {
        int offset = page * PAGE_SIZE;
        uint8_t sel[4] = { 0xa0, 0x14, offset & 0xff, offset >> 8 };

        if (wr5(sel, 4))
            return -1;
        for (int k = 0; k < PAGE_SIZE / 4; k++) {
            uint16_t reg = 0xa018 + 4 * k;
            uint8_t data[6] = { reg >> 8, reg & 0xff };

            memcpy(data + 2, img + offset + 4 * k, 4);
            if (wr5(data, 6))
                return -1;
        }
        if (w3r(0xa0, 0x04, 0xee))
            return -1;
        sleep_ms(600);
        ok = 0;
        for (int i = 0; i < 10 && !ok; i++) {
            ok = rd5(0xa005, &v, 1) == 0 && v == 0x55;
            if (!ok)
                sleep_ms(100);
        }
        if (!ok) {
            fprintf(stderr, "cstfw: page %d not acknowledged (0xA005 = %02x)\n", page, v);
            return -1;
        }
        printf("page %2d/%d written\n", page + 1, IMAGE_SIZE / PAGE_SIZE);
        fflush(stdout);
    }
    if (w3r(0xa0, 0x01, 0x00))
        return -1;
    if (w3r(0xa0, 0x03, 0x00))
        printf("A0 03 00 not acknowledged (continuing, as the vendor driver does)\n");
    sleep_ms(10);
    ok = 0;
    for (int i = 0; i < 10 && !ok; i++) {
        ok = rd5(0xa000, &v, 1) == 0 && v == 0x01;
        sleep_ms(4);
    }
    if (!ok) {
        fprintf(stderr, "cstfw: no checksum from the boot loader (0xA000 = %02x)\n", v);
        return -1;
    }
    if (rd5(0xa008, b, 4)) {
        fprintf(stderr, "cstfw: checksum read failed\n");
        return -1;
    }
    if (le32(b) != le32(img + 0x1dfc)) {
        fprintf(stderr, "cstfw: checksum 0x%08x, image 0x%08x\n", le32(b), le32(img + 0x1dfc));
        return -1;
    }
    if (w3r(0xa0, 0x06, 0xee))
        fprintf(stderr, "cstfw: A0 06 EE not acknowledged (continuing with reset)\n");
    sleep_ms(100);
    if (reset_pulse(30))
        return -1;
    return 0;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
flash(const char *path, int recover, uint32_t current)
{
    static uint8_t img[IMAGE_SIZE + 1];
    uint8_t chip[28];

    if (load_image(path, img))
        return 2;
    printf("image %s: version 0x%08x, checksum 0x%08x%s\n", path, le32(img + 0x1df8), le32(img + 0x1dfc),
           le32(img + 0x1dfc) == VENDOR_CHECKSUM ? " (vendor image)" : " (MODIFIED image)");
    if (recover) {
        if (le32(img + 0x1dfc) != VENDOR_CHECKSUM) {
            fprintf(stderr, "cstfw: --recover takes only the vendor image (checksum 0x%08x)\n", VENDOR_CHECKSUM);
            return 2;
        }
        printf("recover: chip not read first\n");
        if (open_reset())
            return 2;
    } else {
        if (open_reset())
            return 2;
        printf("chip before:\n");
        if (info_read(chip, 1)) {
            fprintf(stderr, "cstfw: chip info not readable; refusing to flash (use --recover with the vendor image)\n");
            return 3;
        }
        if (memcmp(chip, ident, sizeof(ident))) {
            fprintf(stderr, "cstfw: chip identification differs from the image; refusing to flash\n");
            return 3;
        }
        if (le32(chip + 24) != current) {
            fprintf(stderr, "cstfw: chip checksum 0x%08x, --current-checksum 0x%08x; refusing to flash\n",
                    le32(chip + 24), current);
            return 3;
        }
    }

    signal(SIGPIPE, SIG_IGN);
    signal(SIGHUP, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    signal(SIGTERM, SIG_IGN);
    signal(SIGQUIT, SIG_IGN);

    struct sched_param param = { .sched_priority = 50 };

    if (sched_setscheduler(0, SCHED_FIFO, &param))
        printf("SCHED_FIFO not set: %s\n", strerror(errno));
    if (mlockall(MCL_CURRENT | MCL_FUTURE))
        printf("mlockall failed: %s\n", strerror(errno));

    int erased = 0;

    for (int attempt = 1; attempt <= 5; attempt++) {
        int r;

        printf("attempt %d\n", attempt);
        fflush(stdout);
        r = flash_once(img);
        if (r == 0) {
            static const int waits[] = { 60, 200, 500 };

            printf("programmed and verified by the boot loader; chip after:\n");
            for (int i = 0; i < 3; i++) {
                if (i > 0 && reset_pulse(0))
                    break;
                sleep_ms(waits[i]);
                if (info_read(chip, 1) == 0 && memcmp(chip, ident, sizeof(ident)) == 0 &&
                    le32(chip + 24) == le32(img + 0x1dfc)) {
                    printf("cstfw: done and verified, checksum 0x%08x\n", le32(chip + 24));
                    return 0;
                }
            }
            fprintf(stderr, "cstfw: the new application does not answer as expected\n");
            return 4;
        }
        if (r != -2)
            erased = 1;
    }
    if (!erased) {
        fprintf(stderr, "cstfw: boot mode was never reached, nothing written\n");
        return 5;
    }
    fprintf(stderr, "cstfw: FAILED after 5 attempts. Do not power off and do not bind the driver;\n"
                    "       flash the vendor image with --recover.\n");
    return 1;
}
#endif

static int
reset_only(void)
{
    if (open_reset() || reset_pulse(60))
        return 1;
    printf("after reset:\n");
    return info_read(NULL, 1);
}

static void
ignore_signals(void)
{
    signal(SIGPIPE, SIG_IGN);
    signal(SIGHUP, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    signal(SIGTERM, SIG_IGN);
    signal(SIGQUIT, SIG_IGN);
}

static int
reset_release(uint64_t *at)
{
    if (line_set(0)) {
        line_set(1);
        return -1;
    }
    sleep_ms(10);
    if (line_set(1))
        return -1;
    *at = now_ns();
    return 0;
}

#ifndef CSTFW_RECORD_ONLY
static int
boot_probe(int delay_ms)
{
    uint8_t a003 = 0;
    uint64_t release = 0, before, sent_at;
    int sent, have;

    ignore_signals();
    if (open_reset())
        return 1;
    if (delay_ms >= 0) {
        if (reset_release(&release))
            return 1;
        sleep_ms(delay_ms);
    }
    before = now_ns();
    sent = w3(0xa0, 0x01, 0xaa) == 0;
    sent_at = now_ns();
    sleep_ms(6);
    have = rd(0xa003, &a003, 1) == 0;
    if (delay_ms >= 0)
        printf("boot-probe delay %d ms: A0 01 AA %s, transfer %.3f-%.3f ms after reset release; ", delay_ms,
               sent ? "acknowledged" : "NOT acknowledged", (before - release) / 1e6, (sent_at - release) / 1e6);
    else
        printf("boot-probe without reset: A0 01 AA %s; ", sent ? "acknowledged" : "NOT acknowledged");
    if (have)
        printf("0xA003 = %02x (%s)\n", a003,
               a003 == 0x55 ? "boot mode" : a003 == 0xa5 ? "application" : "other");
    else
        printf("0xA003 read failed\n");
    if (reset_pulse(60))
        return 1;
    printf("after reset:\n");
    return info_read(NULL, 1);
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
app_mode(void)
{
    uint8_t b[6];

    if (rd5(0xd040, b, 6))
        return 0;
    return ((0xa5 + b[0] + b[1] + b[2] + b[3]) & 0xffff) == (b[4] << 8 | b[5]);
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
boot_poll(int wdt)
{
    uint64_t t0, t;
    int last = -2, tries = 0;

    ignore_signals();
    if (open_reset())
        return 1;
    if (wdt) {
        static const uint8_t c[2] = { 0xd1, 0x0e };

        if (!app_mode()) {
            fprintf(stderr, "cstfw: 0xD040 does not answer like the application; D1 0E not sent\n");
            return 3;
        }
        if (wr(c, 2))
            printf("D1 0E not acknowledged\n");
    } else if (reset_release(&t0)) {
        return 1;
    }
    if (wdt)
        t0 = now_ns();
    while ((t = now_ns()) - t0 < 3000000000ull) {
        uint8_t a003 = 0;
        int state = -1;

        tries++;
        if (w3(0xa0, 0x01, 0xaa) == 0) {
            sleep_ms(1);
            if (rd(0xa003, &a003, 1) == 0)
                state = a003;
        } else {
            sleep_ms(1);
        }
        if (state != last) {
            if (state < 0)
                printf("%9.3f ms try %d: no acknowledge\n", (t - t0) / 1e6, tries);
            else
                printf("%9.3f ms try %d: 0xA003 = %02x\n", (t - t0) / 1e6, tries, state);
            last = state;
        }
        if (state == 0x55)
            break;
    }
    printf("boot-probe %s: %s after %d tries, %.3f ms after %s\n", wdt ? "wdt" : "poll",
           last == 0x55 ? "boot mode entered" : "boot mode NOT entered", tries, (t - t0) / 1e6,
           wdt ? "D1 0E" : "reset release");
    if (reset_pulse(60))
        return 1;
    printf("after reset:\n");
    return info_read(NULL, 1);
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
watch(int period_ms, int seconds, int cmd)
{
    struct gpiohandle_data v;
    uint64_t start, end, next, t;
    int level = -1;

    if (open_line(INT_LINE, GPIOHANDLE_REQUEST_INPUT, "cstfw-int", &int_fd))
        return 1;
    if (cmd) {
        uint8_t c[2] = { 0xd1, cmd & 0xff };

        if (open_reset())
            return 1;
        if (!app_mode()) {
            fprintf(stderr, "cstfw: 0xD040 does not answer like the application; command not sent\n");
            return 3;
        }
        t = now_ns();
        printf("K %llu d1%02x %s\n", (unsigned long long)t, cmd & 0xff, wr(c, 2) ? "ERR" : "sent");
    }
    start = now_ns();
    end = start + (uint64_t)seconds * 1000000000ull;
    next = start;
    printf("T %llu start period %d ms\n", (unsigned long long)start, period_ms);
    while ((t = now_ns()) < end) {
        if (ioctl(int_fd, GPIOHANDLE_GET_LINE_VALUES_IOCTL, &v) == 0 && v.values[0] != level) {
            level = v.values[0];
            printf("%c %llu\n", level ? 'R' : 'F', (unsigned long long)t);
        }
        if (period_ms && t >= next) {
            uint8_t b[11];

            next += (uint64_t)period_ms * 1000000ull;
            if (next <= t)
                next = t + (uint64_t)period_ms * 1000000ull;
            if (rd(0xd040, b, sizeof(b))) {
                printf("E %llu\n", (unsigned long long)t);
            } else {
                uint32_t c1 = (uint32_t)b[0] << 24 | b[1] << 16 | b[2] << 8 | b[3];
                int ok = ((0xa5 + b[0] + b[1] + b[2] + b[3]) & 0xffff) == (b[4] << 8 | b[5]);

                printf("C %llu %llu %lu %s %02x %lu\n", (unsigned long long)t, (unsigned long long)now_ns(),
                       (unsigned long)c1, ok ? "ok" : "BAD", b[6], (unsigned long)le32(b + 7));
            }
        }
        if (period_ms)
            usleep(100);
    }
    printf("T %llu end\n", (unsigned long long)now_ns());
    return 0;
}
#endif

#ifndef CSTFW_RECORD_ONLY
static int
peek(unsigned reg, unsigned len)
{
    uint8_t b[0x51];

    if (!app_mode()) {
        fprintf(stderr, "cstfw: 0xD040 does not answer like the application; not reading\n");
        return 3;
    }
    if (rd((uint16_t)reg, b, (int)len)) {
        printf("%04x ERR\n", reg);
        return 1;
    }
    printf("%04x", reg);
    for (unsigned i = 0; i < len; i++)
        printf(" %02x", b[i]);
    printf("\n");
    return 0;
}
#endif

static int
number(const char *s, int base, unsigned long lo, unsigned long hi, unsigned long *out)
{
    char *end;

    errno = 0;
    *out = strtoul(s, &end, base);
    return end != s && !*end && !errno && *out >= lo && *out <= hi;
}

struct rec {
    uint64_t release;
    uint64_t end;
    uint32_t last;
    uint32_t counter;
    int have_last;
    int bad;
    int dumps;
    int misses;
    int framing;
    int touch;
    int shift;
    int shift_logged;
    int frame4;
    int rc;
    int dump;
    int nbase;
    uint8_t base[10][NODES];
    uint8_t median[NODES];
};

enum { S0, S0T, S1, S4, S5, S15, S415, SCHEDULES };
enum { ENTRY_NONE, ENTRY_EARLY, ENTRY_LATE };

static const char *const sched_name[SCHEDULES] = { "0", "0t", "1", "4", "5", "15", "415" };
static const char *const entry_name[] = { "none", "early", "late" };
static int int_last = -1;
static uint64_t int_edge;

static uint64_t
real_ns(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_REALTIME, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + ts.tv_nsec;
}

static uint32_t
be32(const uint8_t *p)
{
    return (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3];
}

static int
int_read(void)
{
    struct gpiohandle_data v;
    uint64_t t;

    memset(&v, 0, sizeof(v));
    if (ioctl(int_fd, GPIOHANDLE_GET_LINE_VALUES_IOCTL, &v) < 0)
        return int_last;
    t = now_ns();
    if (v.values[0] != int_last) {
        int_last = v.values[0];
        int_edge = t;
        printf("%c %llu\n", int_last ? 'R' : 'F', (unsigned long long)t);
    }
    return int_last;
}

static int
wait_level(int level, uint64_t until)
{
    for (;;) {
        if (int_read() == level)
            return 1;
        if (now_ns() >= until)
            return 0;
        usleep(100);
    }
}

static void
pause_until(uint64_t until)
{
    while (now_ns() < until) {
        int_read();
        usleep(100);
    }
}

static void
hex_line(const uint8_t *b, int n)
{
    for (int i = 0; i < n; i++)
        printf("%02x", b[i]);
    printf("\n");
}

static void
note(const char *what, int value)
{
    printf("V %llu %s %d\n", (unsigned long long)now_ns(), what, value);
}

static int
rec_reset(struct rec *r, uint64_t quiet)
{
    if (reset_release(&r->release))
        return -1;
    printf("Z %llu reset\n", (unsigned long long)r->release);
    quiet_until = r->release + quiet;
    have_prev_counter = 0;
    r->have_last = 0;
    r->bad = 0;
    return 0;
}

static int
rec_counter(uint32_t *c, int *ok)
{
    uint8_t b[11];
    uint64_t t0 = now_ns(), t1;

    if (rd(0xd040, b, sizeof(b))) {
        printf("X %llu d040 %d\n", (unsigned long long)t0, errno);
        return -1;
    }
    t1 = now_ns();
    *c = be32(b);
    *ok = ((0xa5 + b[0] + b[1] + b[2] + b[3]) & 0xffff) == (b[4] << 8 | b[5]);
    if (!*ok || (have_prev_counter && *c < prev_counter))
        quiet_for(SUSPECT_PAUSE_NS);
    if (*ok) {
        prev_counter = *c;
        have_prev_counter = 1;
    }
    printf("C %llu %llu %lu %s %02x %lu\n", (unsigned long long)t0, (unsigned long long)t1, (unsigned long)*c,
           *ok ? "ok" : "BAD", b[6], (unsigned long)le32(b + 7));
    return 0;
}

static int
rec_suspect(struct rec *r, const char *why)
{
    uint32_t ref = r->have_last ? r->last : 0, c = 0;
    int ok = 0;

    printf("U %llu %s\n", (unsigned long long)now_ns(), why);
    quiet_for(SUSPECT_PAUSE_NS);
    pause_until(quiet_until);
    if (r->dump && !wait_level(0, now_ns() + STUCK_NS)) {
        r->rc = 8;
        return 8;
    }
    if (rec_counter(&c, &ok) || !ok || c <= ref) {
        r->rc = 8;
        return 8;
    }
    r->last = c;
    r->counter = c;
    r->have_last = 1;
    r->bad = 0;
    return 0;
}

static int
rec_track(struct rec *r)
{
    uint32_t c = 0;
    int ok = 0;

    if (rec_counter(&c, &ok))
        return rec_suspect(r, "nack");
    if (!ok)
        return ++r->bad >= 2 ? rec_suspect(r, "bad") : 0;
    if (r->have_last && c < r->last)
        return rec_suspect(r, "step");
    r->last = c;
    r->counter = c;
    r->have_last = 1;
    r->bad = 0;
    return 0;
}

static int
mode_cmd(struct rec *r, int code)
{
    uint8_t c[2] = { 0xd1, (uint8_t)code };

    for (int i = 0; i < 3; i++) {
        uint64_t t;

        pause_until(quiet_until);
        if (r->dump && !wait_level(0, now_ns() + STUCK_NS)) {
            r->rc = 6;
            return -1;
        }
        t = now_ns();
        if (!wr(c, 2)) {
            printf("K %llu d1%02x sent\n", (unsigned long long)t, code);
            r->dump = 1;
            return 0;
        }
        printf("K %llu d1%02x ERR\n", (unsigned long long)t, code);
        if (rec_suspect(r, "nack"))
            return -1;
    }
    r->rc = 7;
    return -1;
}

static int
all_zero(const uint8_t *b, int from, int to)
{
    for (int i = from; i <= to; i++)
        if (b[i])
            return 0;
    return 1;
}

static int
classify(const uint8_t *b, int len, int *shift)
{
    int a5 = 1, small = 0;

    for (int i = 0; i < len; i++)
        a5 &= b[i] == 0xa5;
    if (a5)
        return -1;
    *shift = 0;
    if (len == 152) {
        if (b[104] == 0xb4 && b[105] == 0x00 && b[106] == 0x40)
            return 4;
        if (all_zero(b, 104, 151))
            return 1;
        *shift = SHIFT1;
        if (b[103] == 0xb4 && b[104] == 0x00 && b[105] == 0x40)
            return 4;
        return all_zero(b, 103, 150) ? 1 : -1;
    }
    for (int i = 0; i < NODES - 1; i++)
        small += b[i] <= 2 || b[i] >= 253;
    if (all_zero(b, 208, 210))
        return all_zero(b, 104, 207) && small < 90 ? 1 : 5;
    *shift = SHIFT1;
    if (all_zero(b, 207, 209))
        return all_zero(b, 103, 206) && small < 90 ? 1 : 5;
    return -1;
}

static int
median10(const struct rec *r, int node)
{
    uint8_t v[10];

    for (int k = 0; k < 10; k++) {
        int j = k;

        while (j > 0 && v[j - 1] > r->base[k][node]) {
            v[j] = v[j - 1];
            j--;
        }
        v[j] = r->base[k][node];
    }
    return (v[4] + v[5]) / 2;
}

static int
touch_nodes(struct rec *r, int mode, const uint8_t *b, int shift)
{
    int n = 0;

    for (int i = shift; i < NODES; i++) {
        if (mode == 5) {
            int16_t v = (int16_t)(b[i - shift] | b[NODES + i - shift] << 8);

            n += v >= 37 || v <= -37;
        } else if (r->nbase == 10) {
            int d = b[i - shift] - r->median[i];

            n += d >= 24 || d <= -24;
        }
    }
    if (mode == 1 && r->nbase < 10) {
        for (int i = shift; i < NODES; i++)
            r->base[r->nbase][i] = b[i - shift];
        if (++r->nbase == 10)
            for (int i = 0; i < NODES; i++)
                r->median[i] = (uint8_t)median10(r, i);
    }
    return n;
}

static int
rec_dump(struct rec *r, int mode, int len, int *actual)
{
    static const uint8_t req[2] = { 0x80, 0x01 };
    uint8_t b[DUMP_MAX];
    struct i2c_msg m = { ADDR, I2C_M_RD, (uint16_t)len, b };
    uint64_t t0, t1, t2, tf = 0;
    int cls, shift = 0, n;

    memset(b, 0, sizeof(b));
    *actual = 0;
    pause_until(quiet_until);
    if (int_read() != 1) {
        printf("M %llu\n", (unsigned long long)now_ns());
        if (++r->misses >= 10)
            r->rc = 7;
        return r->rc;
    }
    t0 = now_ns();
    if (wr(req, sizeof(req))) {
        printf("X %llu req %d\n", (unsigned long long)t0, errno);
        wait_level(0, now_ns() + STUCK_NS);
        return rec_suspect(r, "nack");
    }
    t1 = now_ns();
    if (xfer(&m, 1)) {
        printf("X %llu read %d\n", (unsigned long long)t1, errno);
        wait_level(0, now_ns() + STUCK_NS);
        return rec_suspect(r, "nack");
    }
    t2 = now_ns();
    if (wait_level(0, t2 + DUMP_FALL_NS))
        tf = int_edge;
    cls = classify(b, len, &shift);
    printf("P %d %llu %llu %llu %llu %d ", cls > 0 && shift >= 0 ? cls : 0, (unsigned long long)t0,
           (unsigned long long)t1, (unsigned long long)t2, (unsigned long long)tf, len);
    hex_line(b, len);
    r->misses = 0;
    if (!tf && !wait_level(0, t2 + STUCK_NS)) {
        r->rc = 6;
        return 6;
    }
    if (cls < 0 || shift < 0) {
        note("framing", mode);
        if (++r->framing >= 3)
            r->rc = 5;
    } else {
        r->framing = 0;
        *actual = cls;
        if (cls != mode)
            note("eaten", mode);
        if (shift && !r->shift_logged++)
            note("shift1", cls);
        r->shift += shift;
        if ((tf && tf - t2 < FAST_FALL_NS) != shift && len == (cls == 4 ? 152 : 270))
            note("stopmodel", cls);
        if (cls != 4 && len == 270 && (b[211 - shift] < 37 || b[211 - shift] > 80))
            note("detect_thr", b[211 - shift]);
        n = cls == 4 || len != 270 ? 0 : touch_nodes(r, cls, b, shift);
        if (n) {
            r->touch++;
            printf("W %llu nodes %d\n", (unsigned long long)now_ns(), n);
        }
        if (cls != 4 && len == 270)
            r->dumps++;
    }
    if (r->rc)
        return r->rc;
    r->counter = 0;
    if (rec_track(r))
        return r->rc;
    if (*actual == 1 && len == 270 && r->counter == FRAME4_COUNTER)
        r->frame4 = 1;
    return 0;
}

static int
rec_report(struct rec *r, int touch)
{
    static const uint8_t ack[3] = { 0xd0, 0x00, 0xab };
    uint8_t b[28];
    uint64_t t0 = now_ns(), t1;

    if (rd(0xd000, b, sizeof(b))) {
        printf("X %llu report %d\n", (unsigned long long)t0, errno);
        return rec_suspect(r, "nack");
    }
    t1 = now_ns();
    printf("D %llu %llu ", (unsigned long long)t0, (unsigned long long)t1);
    hex_line(b, sizeof(b));
    if (wr(ack, sizeof(ack))) {
        printf("A %llu ERR\n", (unsigned long long)now_ns());
        return rec_suspect(r, "nack");
    }
    printf("A %llu sent\n", (unsigned long long)now_ns());
    if (touch && ((b[5] & 0x7f) || int_edge > r->release + REPORT_MAX_NS)) {
        r->touch++;
        printf("W %llu report %d\n", (unsigned long long)now_ns(), b[5] & 0x7f);
    }
    return 0;
}

static int
release_seen(const struct rec *q)
{
    uint64_t last = now_ns(), gap = 0;

    while (last < q->release + RESTORE_READ_NS) {
        uint64_t t;

        if (int_read() == 0)
            return 1;
        usleep(100);
        t = now_ns();
        if (t - last > gap)
            gap = t - last;
        last = t;
    }
    note("norelease", (int)(gap / 1000000ull));
    return gap >= POLL_GAP_NS ? -1 : 0;
}

static int
rec_restore(void)
{
    struct rec q;
    uint32_t c[3] = { 0, 0, 0 };
    int ok = 1, seen;

    memset(&q, 0, sizeof(q));
    if (rec_reset(&q, QUIET_NS))
        return 4;
    pause_until(q.release + REPORT_MIN_NS);
    seen = release_seen(&q);
    if (seen > 0)
        rec_report(&q, 0);
    else if (!seen)
        ok = 0;
    for (int i = 0; ok && i < 3; i++) {
        int good = 0;

        pause_until(q.release + RESTORE_READ_NS + (uint64_t)i * 100000000ull);
        pause_until(quiet_until);
        if (rec_counter(&c[i], &good) || !good || c[i] >= 200 || (!i && c[i] > RESTORE_FIRST_MAX) ||
            (i && c[i] < c[i - 1] + 5))
            ok = 0;
    }
    printf("T %llu %llu restore %s\n", (unsigned long long)now_ns(), (unsigned long long)real_ns(), ok ? "ok" : "FAIL");
    return ok ? 0 : 4;
}

static int
rec_first_offer(struct rec *r, int code, int need_end)
{
    uint64_t limit;

    if (mode_cmd(r, code))
        return -1;
    limit = now_ns() + STUCK_NS + REPORT_MAX_NS;
    if (int_read() == 0) {
        if (!need_end)
            return 0;
        if (!wait_level(1, limit < r->end ? limit : r->end))
            return -1;
    }
    if (!wait_level(0, limit)) {
        r->rc = 6;
        return -1;
    }
    return 0;
}

static int
rec_snapshot(struct rec *r)
{
    for (int i = 0; i < 2; i++) {
        int actual = 0;

        if (mode_cmd(r, 0x0c))
            return -1;
        if (!wait_level(1, now_ns() + SNAP_WAIT_NS)) {
            note("nosnap", 4);
            return 0;
        }
        if (rec_dump(r, 4, 152, &actual) || actual == 4)
            return r->rc;
    }
    return 0;
}

static void
rec_loop0(struct rec *r, int timed)
{
    uint64_t period = timed ? 200000000ull : 100000000ull, next = now_ns() + period;
    int handled = int_read() == 0;

    while (!r->rc && now_ns() < r->end) {
        int level = int_read();

        if (level == 0 && !handled) {
            handled = 1;
            if (rec_report(r, 1))
                break;
            if (!timed) {
                if (rec_track(r))
                    break;
                next = now_ns() + period;
            }
        } else if (level == 1) {
            handled = 0;
        }
        if (now_ns() >= next) {
            if (rec_track(r))
                break;
            next = now_ns() + period;
        }
        usleep(100);
    }
}

static void
rec_loop_dump(struct rec *r, int sched, int maxd)
{
    int mode = sched == S5 ? 5 : 1;

    if (sched == S4 || sched == S415) {
        if (rec_first_offer(r, 0x0a, 1) || rec_snapshot(r) || sched == S4)
            return;
        if (mode_cmd(r, 0x0a))
            return;
    } else if (rec_first_offer(r, sched == S5 ? 0x0d : 0x0a, 0)) {
        return;
    }
    while (!r->rc && r->dumps < maxd && now_ns() < r->end) {
        int before = r->dumps, actual = 0;

        if (!wait_level(1, r->end))
            break;
        if (rec_dump(r, mode, 270, &actual))
            break;
        if (actual == 1 || actual == 5)
            mode = actual;
        if ((sched == S15 || sched == S415) && r->dumps > before) {
            if (mode_cmd(r, mode == 1 ? 0x0d : 0x0a))
                break;
            mode = mode == 1 ? 5 : 1;
        }
    }
    if (r->rc)
        return;
    if (!wait_level(0, now_ns() + SNAP_WAIT_NS))
        note("nosnap", 4);
    else
        rec_snapshot(r);
}

static const char *
rec_reason(const struct rec *r, int maxd)
{
    switch (r->rc) {
    case 5:
        return "framing";
    case 6:
        return "stuck";
    case 7:
        return "misses";
    case 8:
        return "chipreset";
    }
    return maxd && r->dumps >= maxd ? "count" : "cap";
}

static int
record_run(int sched, int cap, int maxd, int entry)
{
    static struct rec r;
    uint32_t c = 0;
    int ok = 0;

    memset(&r, 0, sizeof(r));
    ignore_signals();
    quiet_after_error = 1;
    if (open_line(INT_LINE, GPIOHANDLE_REQUEST_INPUT, "cstfw-int", &int_fd) || open_reset())
        return 2;
    printf("T %llu %llu start record %s %d %d %s\n", (unsigned long long)now_ns(), (unsigned long long)real_ns(),
           sched_name[sched], cap, maxd, entry_name[entry]);
    if (rec_reset(&r, QUIET_NS))
        return 1;
    pause_until(r.release + QUIET_NS);
    for (int i = 0; i < 3 && !ok; i++)
        if (rec_counter(&c, &ok) || !ok)
            quiet_for(SUSPECT_PAUSE_NS);
    if (!ok) {
        printf("T %llu %llu end notapp 0 touch=0 shift1=0 frame4=no\n", (unsigned long long)now_ns(),
               (unsigned long long)real_ns());
        return rec_restore() ? 4 : 3;
    }
    r.last = c;
    r.have_last = 1;
    if (entry != ENTRY_EARLY) {
        pause_until(r.release + REPORT_MIN_NS);
        if (wait_level(0, r.release + REPORT_MAX_NS))
            rec_report(&r, 0);
        else
            note("norelease", 0);
        pause_until(r.release + LATE_ENTRY_NS);
    }
    r.end = now_ns() + (uint64_t)cap * 1000000000ull;
    if (!r.rc) {
        if (sched == S0 || sched == S0T)
            rec_loop0(&r, sched == S0T);
        else
            rec_loop_dump(&r, sched, maxd);
    }
    printf("T %llu %llu end %s %d touch=%d shift1=%d frame4=%s\n", (unsigned long long)now_ns(),
           (unsigned long long)real_ns(), rec_reason(&r, maxd), r.dumps, r.touch, r.shift, r.frame4 ? "yes" : "no");
    return rec_restore() ? 4 : r.rc;
}

static int
restore_run(void)
{
    ignore_signals();
    quiet_after_error = 1;
    if (open_line(INT_LINE, GPIOHANDLE_REQUEST_INPUT, "cstfw-int", &int_fd) || open_reset())
        return 2;
    return rec_restore();
}

static int
record_main(int argc, char **argv, int run)
{
    unsigned long cap = 0, maxd = 0;
    int sched = -1, entry = -1;

    if (argc == 2 && !strcmp(argv[1], "restore"))
        return run ? restore_run() : 0;
    if (argc != 6 || strcmp(argv[1], "record"))
        return -1;
    for (int i = 0; i < SCHEDULES; i++)
        if (!strcmp(argv[2], sched_name[i]))
            sched = i;
    for (int i = 0; i < 3; i++)
        if (!strcmp(argv[5], entry_name[i]))
            entry = i;
    if (sched < 0 || entry < 0 || !number(argv[3], 10, 1, 600, &cap) || !number(argv[4], 10, 0, 5000, &maxd))
        return -1;
    if (sched == S0 || sched == S0T) {
        if (maxd != 0 || entry != ENTRY_NONE)
            return -1;
    } else if (entry == ENTRY_NONE || (sched == S4 ? maxd != 1 : maxd < 1)) {
        return -1;
    }
    return run ? record_run(sched, (int)cap, (int)maxd, entry) : 0;
}

#ifndef CSTFW_RECORD_ONLY
static int
probe_main(int argc, char **argv, int run)
{
    unsigned long a = 0, b = 0, c = 0;

    if (argc == 3 && !strcmp(argv[1], "boot-probe")) {
        if (!strcmp(argv[2], "noreset"))
            return run ? boot_probe(-1) : 0;
        if (!strcmp(argv[2], "poll") || !strcmp(argv[2], "wdt"))
            return run ? boot_poll(!strcmp(argv[2], "wdt")) : 0;
        if (number(argv[2], 10, 0, 1000, &a))
            return run ? boot_probe((int)a) : 0;
        return -1;
    }
    if ((argc == 4 || argc == 5) && !strcmp(argv[1], "watch") && number(argv[2], 10, 0, 1000, &a) &&
        number(argv[3], 10, 1, 120, &b)) {
        if (argc == 5 && (!number(argv[4], 16, 0xd105, 0xd10e, &c) ||
                          (c != 0xd105 && c != 0xd106 && c != 0xd109 && c != 0xd10a && c != 0xd10e)))
            return -1;
        return run ? watch((int)a, (int)b, (int)c) : 0;
    }
    if (argc == 4 && !strcmp(argv[1], "peek") && number(argv[2], 16, 0xd000, 0xd240, &a) &&
        number(argv[3], 10, 1, 0x51, &b)) {
        unsigned long base = a >= 0xd220 ? 0xd220 : a >= 0xd1f0 ? 0xd1f0 : 0xd000;
        unsigned long top = base == 0xd220 ? 0xd240 : base == 0xd1f0 ? 0xd213 : 0xd050;

        if (a > top || a - base + b > 0x51)
            return -1;
        return run ? peek((unsigned)a, (unsigned)b) : 0;
    }
    return -1;
}
#endif

enum { K_NONE, K_FLASH, K_RECOVER, K_INFO, K_BOOTCHECK, K_BOOTSUM, K_RESET, K_PROBE, K_RECORD };

static int
command_kind(int argc, char **argv)
{
    if (argc >= 2 && !strcmp(argv[1], "reset"))
        return K_RESET;
    if (argc >= 2 && (!strcmp(argv[1], "record") || !strcmp(argv[1], "restore")))
        return K_RECORD;
#ifndef CSTFW_RECORD_ONLY
    if (argc == 6 && !strcmp(argv[1], "flash") && !strcmp(argv[3], "--current-checksum") &&
        !strcmp(argv[5], "--erase-and-program"))
        return K_FLASH;
    if (argc == 5 && !strcmp(argv[1], "flash") && !strcmp(argv[3], "--recover") &&
        !strcmp(argv[4], "--erase-and-program"))
        return K_RECOVER;
    if (argc == 2 && !strcmp(argv[1], "info"))
        return K_INFO;
    if (argc == 2 && !strcmp(argv[1], "boot-check"))
        return K_BOOTCHECK;
    if (argc == 2 && !strcmp(argv[1], "boot-checksum"))
        return K_BOOTSUM;
    if (argc >= 2 && (!strcmp(argv[1], "boot-probe") || !strcmp(argv[1], "watch") || !strcmp(argv[1], "peek")))
        return K_PROBE;
#endif
    return K_NONE;
}

int
main(int argc, char **argv)
{
    int kind = command_kind(argc, argv);
#ifndef CSTFW_RECORD_ONLY
    unsigned long current = 0;
#endif

    if ((kind == K_RESET && argc != 2) || (kind == K_RECORD && record_main(argc, argv, 0) < 0)
#ifndef CSTFW_RECORD_ONLY
        || (kind == K_PROBE && probe_main(argc, argv, 0) < 0)
#endif
    ) {
        fprintf(stderr, "cstfw: bad arguments for %s\n", argv[1]);
        return 2;
    }
    if (kind == K_NONE) {
#ifdef CSTFW_RECORD_ONLY
        fprintf(stderr, "usage: cstfw-rec reset|restore\n"
                        "       cstfw-rec record <0|0t|1|4|5|15|415> <cap 1-600 s> <max dumps 0-5000> <none|early|late>\n");
#else
        fprintf(stderr, "usage: cstfw info|boot-check|boot-checksum\n"
                        "       cstfw flash <image> --current-checksum <0x...> --erase-and-program\n"
                        "       cstfw flash <vendor image> --recover --erase-and-program\n"
                        "       cstfw reset|boot-probe <0-1000 ms>|boot-probe noreset|poll|wdt\n"
                        "       cstfw watch <0-1000 ms> <1-120 s> [0xd105|0xd106|0xd109|0xd10a|0xd10e]\n"
                        "       cstfw peek <0xd000-0xd050|0xd1f0-0xd213|0xd220-0xd240> <1-81>\n"
                        "       cstfw restore|record <0|0t|1|4|5|15|415> <cap 1-600 s> <max dumps 0-5000> <none|early|late>\n");
#endif
        return 2;
    }
#ifndef CSTFW_RECORD_ONLY
    if (kind == K_FLASH) {
        char *end;

        errno = 0;
        current = strtoul(argv[4], &end, 16);
        if (strncmp(argv[4], "0x", 2) || end == argv[4] + 2 || *end || errno || current > 0xffffffffUL) {
            fprintf(stderr, "cstfw: --current-checksum must be 0x followed by up to 8 hex digits\n");
            return 2;
        }
    }
#endif
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (access(DRIVER_LINK, F_OK) == 0) {
        fprintf(stderr, "cstfw: driver still bound, unbind first: echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/unbind\n");
        return 2;
    }
    i2c = open(I2C_DEV, O_RDWR);
    if (i2c < 0) {
        perror("cstfw: " I2C_DEV);
        return 2;
    }
    switch (kind) {
#ifndef CSTFW_RECORD_ONLY
    case K_FLASH:
    case K_RECOVER:
        return flash(argv[2], kind == K_RECOVER, (uint32_t)current);
    case K_INFO:
        return info_read(NULL, 1);
    case K_BOOTCHECK:
    case K_BOOTSUM:
        return boot_check(kind == K_BOOTSUM);
    case K_PROBE:
        return probe_main(argc, argv, 1);
#endif
    case K_RESET:
        return reset_only();
    case K_RECORD:
        return record_main(argc, argv, 1);
    }
    return 2;
}
