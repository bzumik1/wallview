#include <errno.h>
#include <fcntl.h>
#include <linux/gpio.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <sched.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define FLASH_SIZE 7680
#define FD_BUS 1000
#define FD_GPIO 1001
#define FD_RESET 1002
#define FD_INT 1003
#define EXIT_KILLED 77
#define EXIT_VIOLATION 99
#define MS 1000000ull

enum mode { RESET_HELD, STARTING, LOADER, APPLICATION };

struct state {
    uint8_t flash[FLASH_SIZE];
    uint64_t trace;
    uint32_t transfers;
    uint32_t delays;
    int violation;
};

static struct state storage;
static struct state *const chip = &storage;
static jmp_buf stopped;
static FILE *report;
static enum mode mode = APPLICATION;
static uint64_t clock_ns = 1;
static uint64_t released_ns;
static uint8_t page_buffer[512];
static uint8_t registers[2];
static int page;
static int fault_at = -1;
static int fault_count;
static int kill_at = -1;
static int hang_at = -1;
static int torn_page = -1;
static int no_loader;
static int line_busy;
static uint32_t silent_checksum;
static int corrupt_at = -1;
static int corrupt_count;
static const char *chip_file;
static const char *trace_file;
static const char *driver_link;
static int chip_fd = -1;

static uint32_t
word(const uint8_t *p)
{
    return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24;
}

static uint32_t
flash_checksum(void)
{
    uint32_t sum = 0x55;

    for (int i = 0; i < 0x1dfc; i += 4)
        sum += word(chip->flash + i);
    return sum;
}

static void
note(const char *kind, const uint8_t *bytes, unsigned length)
{
    const char *p = kind;

    for (; *p; p++)
        chip->trace = (chip->trace ^ (uint8_t)*p) * 1099511628211ull;
    for (unsigned i = 0; i < length; i++)
        chip->trace = (chip->trace ^ bytes[i]) * 1099511628211ull;
    chip->trace = (chip->trace ^ (0x100 | length)) * 1099511628211ull;
    if (trace_file) {
        FILE *f = fopen(trace_file, "a");

        if (f) {
            fprintf(f, "%s", kind);
            for (unsigned i = 0; i < length; i++)
                fprintf(f, " %02x", bytes[i]);
            fprintf(f, "\n");
            fclose(f);
        }
    }
}

static void
save(void)
{
    if (chip_fd >= 0 && pwrite(chip_fd, chip->flash, FLASH_SIZE, 0) != FLASH_SIZE)
        _exit(98);
}

static void
stop(int code)
{
    if (report)
        longjmp(stopped, code);
    if (code == EXIT_KILLED)
        kill(getpid(), SIGKILL);
    _exit(code);
}

static void
violate(const char *what)
{
    fprintf(report ? report : stderr, "chip: %s\n", what);
    chip->violation = 1;
    stop(EXIT_VIOLATION);
}

static int
application_runs(void)
{
    uint32_t sum = flash_checksum();

    return corrupt_at >= 0 || (sum == word(chip->flash + 0x1dfc) && sum != silent_checksum);
}

static void
settle(void)
{
    if (mode == STARTING && clock_ns - released_ns >= 28 * MS)
        mode = APPLICATION;
}

static int
loader_write(const uint8_t *b, int n)
{
    unsigned reg = n >= 2 ? b[0] << 8 | b[1] : 0;

    if (n == 2 && (reg == 0xa003 || reg == 0xa005 || reg == 0xa000 || reg == 0xa008))
        return 0;
    if (n == 3 && reg == 0xa001 && b[2] == 0xaa)
        return 0;
    if (n == 3 && reg == 0xa001 && b[2] == 0x00)
        return 0;
    if (n == 3 && reg == 0xa003 && b[2] == 0x00)
        return 0;
    if (n == 3 && reg == 0xa006 && b[2] == 0x00) {
        memset(chip->flash, 0xff, FLASH_SIZE);
        save();
        return 0;
    }
    if (n == 3 && reg == 0xa006 && b[2] == 0xee)
        return 0;
    if (n == 4 && reg == 0xa014) {
        int offset = b[2] | b[3] << 8;

        if (offset % 512 || offset / 512 >= 15)
            violate("page outside the application selected");
        page = offset / 512;
        return 0;
    }
    if (n == 6 && reg >= 0xa018 && reg < 0xa218 && (reg - 0xa018) % 4 == 0) {
        memcpy(page_buffer + (reg - 0xa018), b + 2, 4);
        return 0;
    }
    if (n == 3 && reg == 0xa004 && b[2] == 0xee && page == torn_page) {
        memset(chip->flash + page * 512, 0xff, 512);
        memcpy(chip->flash + page * 512, page_buffer, 256);
        save();
        stop(EXIT_KILLED);
    }
    if (n == 3 && reg == 0xa004 && b[2] == 0xee) {
        memcpy(chip->flash + page * 512, page_buffer, 512);
        if (corrupt_at >= 0 && corrupt_at / 512 == page && corrupt_count > 0) {
            chip->flash[corrupt_at] ^= 1;
            corrupt_count--;
        }
        save();
        return 0;
    }
    violate("unknown boot loader command");
    return -1;
}

static void
loader_read(uint8_t *b, int n)
{
    unsigned reg = registers[0] << 8 | registers[1];
    uint32_t sum = flash_checksum();

    memset(b, 0, n);
    if (reg == 0xa003 || reg == 0xa005)
        b[0] = 0x55;
    else if (reg == 0xa000)
        b[0] = 0x01;
    else if (reg == 0xa008)
        for (int i = 0; i < n && i < 4; i++)
            b[i] = sum >> (8 * i);
}

static void
application_read(uint8_t *b, int n)
{
    unsigned reg = registers[0] << 8 | registers[1];

    if (reg == 0xd040) {
        uint8_t frame[11] = { 0, 0, 1, 2, 0, 0xa8, 0, 0, 0, 0, 0 };

        for (int i = 0; i < n; i++)
            b[i] = i < 11 ? frame[i] : 0;
        return;
    }
    for (int i = 0; i < n; i++)
        b[i] = reg >= 0xd1f4 && reg + i < 0xd210 ? chip->flash[0x1de4 + reg - 0xd1f4 + i] : 0xa5;
}

static int
transfer(struct i2c_msg *m)
{
    int number = chip->transfers++;
    int program = !(m->flags & I2C_M_RD) && m->len == 3 && m->buf[0] == 0xa0 && m->buf[1] == 0x04;

    settle();
    if (m->flags & I2C_M_RD) {
        uint8_t length[2] = { m->len >> 8, m->len & 0xff };

        note("r", length, 2);
    } else {
        note("w", m->buf, m->len);
    }
    if (number == kill_at) {
        if (program && mode == LOADER)
            memset(chip->flash + page * 512, 0xff, 512);
        save();
        stop(EXIT_KILLED);
    }
    if (number == hang_at) {
        for (;;)
            pause();
    }
    if (fault_at >= 0 && number >= fault_at && number - fault_at < fault_count)
        return -1;
    if (mode == RESET_HELD || (mode == APPLICATION && !application_runs()))
        return -1;
    if (mode == STARTING) {
        if (clock_ns - released_ns < 6 * MS || no_loader || (m->flags & I2C_M_RD))
            return -1;
        if (m->len != 3 || m->buf[0] != 0xa0 || m->buf[1] != 0x01 || m->buf[2] != 0xaa)
            return -1;
        mode = LOADER;
        return 0;
    }
    if (m->flags & I2C_M_RD) {
        if (mode == LOADER)
            loader_read(m->buf, m->len);
        else
            application_read(m->buf, m->len);
        return 0;
    }
    if (m->len >= 2)
        memcpy(registers, m->buf, 2);
    if (mode == LOADER)
        return loader_write(m->buf, m->len);
    if (m->len == 2 && m->buf[0] == 0xd1 && m->buf[1] == 0x0e) {
        mode = STARTING;
        released_ns = clock_ns;
    }
    return 0;
}

static int
chip_open(const char *path, int flags, ...)
{
    (void)flags;
    if (!strcmp(path, "/dev/i2c-1"))
        return FD_BUS;
    if (!strcmp(path, "/dev/gpiochip0"))
        return FD_GPIO;
    violate("unexpected device opened");
    return -1;
}

static int
chip_close(int fd)
{
    (void)fd;
    return 0;
}

static int
chip_access(const char *path, int how)
{
    (void)path;
    if (driver_link)
        return access(driver_link, how);
    errno = ENOENT;
    return -1;
}

static int
chip_ioctl(int fd, unsigned long request, void *argument)
{
    if (fd == FD_BUS && request == I2C_RDWR) {
        struct i2c_rdwr_ioctl_data *d = argument;

        for (unsigned i = 0; i < d->nmsgs; i++) {
            if (transfer(&d->msgs[i])) {
                errno = EREMOTEIO;
                return -1;
            }
        }
        return d->nmsgs;
    }
    if (fd == FD_GPIO && request == GPIO_GET_CHIPINFO_IOCTL) {
        strcpy(((struct gpiochip_info *)argument)->label, "gpio0");
        return 0;
    }
    if (fd == FD_GPIO && request == GPIO_GET_LINEINFO_IOCTL)
        return 0;
    if (fd == FD_GPIO && request == GPIO_GET_LINEHANDLE_IOCTL) {
        struct gpiohandle_request *r = argument;
        int reset = r->lineoffsets[0] == 12;

        if (reset && (line_busy || (chip_fd >= 0 && flock(chip_fd, LOCK_EX | LOCK_NB)))) {
            errno = EBUSY;
            return -1;
        }
        r->fd = reset ? FD_RESET : FD_INT;
        return 0;
    }
    if (fd == FD_RESET && request == GPIOHANDLE_SET_LINE_VALUES_IOCTL) {
        uint8_t level = ((struct gpiohandle_data *)argument)->values[0];

        note("reset", &level, 1);
        mode = level ? STARTING : RESET_HELD;
        released_ns = clock_ns;
        return 0;
    }
    if (fd == FD_INT && request == GPIOHANDLE_GET_LINE_VALUES_IOCTL) {
        ((struct gpiohandle_data *)argument)->values[0] = 1;
        clock_ns += 100000;
        return 0;
    }
    violate("unexpected ioctl");
    return -1;
}

static int
chip_nanosleep(const struct timespec *want, struct timespec *left)
{
    uint64_t ns = want->tv_sec * 1000 * MS + want->tv_nsec;
    uint8_t bytes[8];

    (void)left;
    for (int i = 0; i < 8; i++)
        bytes[i] = ns >> (8 * i);
    note("sleep", bytes, 8);
    chip->delays++;
    clock_ns += ns;
    return 0;
}

static int
chip_usleep(unsigned us)
{
    struct timespec ts = { 0, us * 1000L };

    return chip_nanosleep(&ts, NULL);
}

static int
chip_clock(int id, struct timespec *ts)
{
    (void)id;
    clock_ns += 1000;
    ts->tv_sec = clock_ns / (1000 * MS);
    ts->tv_nsec = clock_ns % (1000 * MS);
    return 0;
}

static int
chip_scheduler(int pid, int policy, const struct sched_param *param)
{
    (void)pid;
    (void)policy;
    (void)param;
    return 0;
}

static void
chip_signal(int number, void (*handler)(int))
{
    if (!report)
        signal(number, handler);
}

#define open chip_open
#define close chip_close
#define access chip_access
#define ioctl(fd, request, argument) chip_ioctl(fd, request, argument)
#define nanosleep chip_nanosleep
#define usleep chip_usleep
#define clock_gettime chip_clock
#define sched_setscheduler chip_scheduler
#define mlockall(flags) 0
#define signal chip_signal
#define main cstfw_main
#include SOURCE
#undef open
#undef close
#undef access
#undef ioctl
#undef nanosleep
#undef usleep
#undef clock_gettime
#undef sched_setscheduler
#undef mlockall
#undef signal
#undef main

static uint8_t vendor[FLASH_SIZE];
static uint8_t candidate[FLASH_SIZE];
static const char *vendor_path;
static const char *candidate_path;
static char candidate_checksum[16];
static int failures;

static void
read_image(const char *path, uint8_t *image)
{
    FILE *f = fopen(path, "rb");

    if (!f || fread(image, 1, FLASH_SIZE, f) != FLASH_SIZE) {
        fprintf(stderr, "chip: cannot read %s\n", path);
        exit(2);
    }
    fclose(f);
}

static int
run_writer(int argc, const char **arguments)
{
    char *argv[8] = { (char *)"cstfw" };
    int code;

    for (int i = 0; i < argc; i++)
        argv[i + 1] = (char *)arguments[i];
    chip->trace = 14695981039346656037ull;
    chip->transfers = 0;
    chip->delays = 0;
    chip->violation = 0;
    mode = APPLICATION;
    clock_ns = 1;
    memset(page_buffer, 0, sizeof(page_buffer));
    code = setjmp(stopped);
    return code ? code : cstfw_main(argc + 1, argv);
}

static void
check(int good, const char *name, const char *fault, int at, int rc)
{
    if (good)
        return;
    fprintf(report, "FAIL %s %s %d rc %d\n", name, fault, at, rc);
    failures++;
}

static void
recover_after(const char *name, int at)
{
    const char *arguments[] = { "flash", vendor_path, "--recover", "--erase-and-program" };
    int rc;

    fault_at = kill_at = torn_page = -1;
    rc = run_writer(4, arguments);
    check(rc == 0 && !memcmp(chip->flash, vendor, FLASH_SIZE), name, "recover after", at, rc);
}

static void
scenario(const char *name, const char *fault, int at, const uint8_t *before, const uint8_t *image, int argc,
         const char **arguments)
{
    int rc;

    memcpy(chip->flash, before, FLASH_SIZE);
    fault_at = kill_at = torn_page = -1;
    if (!strcmp(fault, "kill"))
        kill_at = at;
    else if (!strcmp(fault, "torn"))
        torn_page = at;
    else if (strcmp(fault, "none"))
        fault_at = at;
    fault_count = !strcmp(fault, "once") ? 1 : !strcmp(fault, "burst") ? 5 : 1 << 30;
    rc = run_writer(argc, arguments);
    fprintf(report, "%s %s %d rc %d transfers %u delays %u trace %016llx\n", name, fault, at, rc, chip->transfers,
           chip->delays, (unsigned long long)chip->trace);
    check(!chip->violation, name, fault, at, rc);
    if (!image) {
        check(!memcmp(chip->flash, before, FLASH_SIZE), name, fault, at, rc);
        return;
    }
    check(rc != 0 || !memcmp(chip->flash, image, FLASH_SIZE), name, fault, at, rc);
    if (rc == 2 || rc == 3 || rc == 5)
        check(!memcmp(chip->flash, before, FLASH_SIZE), name, fault, at, rc);
    if (strcmp(fault, "none"))
        recover_after(name, at);
}

static void
sweep(const char *name, const uint8_t *before, const uint8_t *image, int argc, const char **arguments)
{
    static const char *faults[] = { "once", "burst", "dead", "kill" };
    int transfers;

    scenario(name, "none", 0, before, image, argc, arguments);
    transfers = chip->transfers;
    for (unsigned f = 0; f < 4; f++)
        for (int at = 0; at < transfers; at++)
            scenario(name, faults[f], at, before, image, argc, arguments);
    for (int torn = 0; image && torn < FLASH_SIZE / 512; torn++)
        scenario(name, "torn", torn, before, image, argc, arguments);
}

static void
corrupt(int argc, const char **arguments)
{
    static const int bytes[] = { 0, 511, 512, 4000, 0x1dfb, 0x1dfc, 0x1dff };
    static const int counts[] = { 1, 4, 5 };

    for (unsigned i = 0; i < 7; i++)
        for (int c = 0; c < 3; c++) {
            corrupt_at = bytes[i];
            corrupt_count = counts[c];
            scenario("corrupt", "none", bytes[i], vendor, candidate, argc, arguments);
            corrupt_at = -1;
            recover_after("corrupt", bytes[i]);
        }
}

static int
run_sweep(void)
{
    const char *flash[] = { "flash", candidate_path, "--current-checksum", "0x99630e41", "--erase-and-program" };
    const char *back[] = { "flash", vendor_path, "--current-checksum", candidate_checksum, "--erase-and-program" };
    const char *recover[] = { "flash", vendor_path, "--recover", "--erase-and-program" };
    const char *info[] = { "info" }, *boot[] = { "boot-check" }, *sum[] = { "boot-checksum" }, *reset[] = { "reset" };
    const char *probe[] = { "boot-probe", "12" }, *noreset[] = { "boot-probe", "noreset" };
    const char *poll[] = { "boot-probe", "poll" }, *wdt[] = { "boot-probe", "wdt" };
    const char *watch[] = { "watch", "10", "1", "0xd109" }, *peek[] = { "peek", "0xd1f4", "4" };
    const char *sleeping[] = { "watch", "0", "1", "0xd105" };
    static uint8_t erased[FLASH_SIZE];
    int rc;

    sprintf(candidate_checksum, "0x%08x", word(candidate + 0x1dfc));
    memset(erased, 0xff, FLASH_SIZE);
    sweep("flash", vendor, candidate, 5, flash);
    sweep("back", candidate, vendor, 5, back);
    sweep("recover", erased, vendor, 4, recover);
    sweep("info", vendor, NULL, 1, info);
    sweep("boot-check", vendor, NULL, 1, boot);
    sweep("boot-checksum", vendor, NULL, 1, sum);
    sweep("reset", vendor, NULL, 1, reset);
    sweep("boot-probe", vendor, NULL, 2, probe);
    sweep("boot-probe-noreset", vendor, NULL, 2, noreset);
    sweep("boot-probe-poll", vendor, NULL, 2, poll);
    sweep("boot-probe-wdt", vendor, NULL, 2, wdt);
    sweep("peek", vendor, NULL, 3, peek);
    scenario("watch", "none", 0, vendor, NULL, 4, watch);
    scenario("sleep", "none", 0, vendor, NULL, 4, sleeping);
    scenario("refused", "none", 0, erased, candidate, 5, flash);
    corrupt(5, flash);
    silent_checksum = word(candidate + 0x1dfc);
    scenario("silent", "none", 0, vendor, candidate, 5, flash);
    recover_after("silent", 0);
    silent_checksum = 0;
    no_loader = 1;
    scenario("no-loader", "none", 0, erased, vendor, 4, recover);
    no_loader = 0;
    line_busy = 1;
    memcpy(chip->flash, vendor, FLASH_SIZE);
    rc = run_writer(4, recover);
    check(rc == 2 && chip->transfers == 0 && chip->delays == 0, "second", "instance", 0, rc);
    line_busy = 0;
    return failures ? 1 : 0;
}

static void
read_faults(const char *path)
{
    FILE *f = path ? fopen(path, "r") : NULL;
    char line[64];
    unsigned value;

    if (!f)
        return;
    while (fgets(line, sizeof(line), f)) {
        if (sscanf(line, "fail %d %d", &fault_at, &fault_count) == 2)
            continue;
        if (sscanf(line, "kill %d", &kill_at) == 1 || sscanf(line, "hang %d", &hang_at) == 1 ||
            sscanf(line, "torn %d", &torn_page) == 1)
            continue;
        if (sscanf(line, "silent %x", &value) == 1)
            silent_checksum = value;
        else if (!strncmp(line, "no-loader", 9))
            no_loader = 1;
    }
    fclose(f);
}

int
main(int argc, char **argv)
{
    if (argc == 4 && !strcmp(argv[1], "sweep")) {
        report = fdopen(dup(1), "w");
        if (!report || !freopen("/dev/null", "w", stdout) || !freopen("/dev/null", "w", stderr))
            return 98;
        vendor_path = argv[2];
        candidate_path = argv[3];
        read_image(vendor_path, vendor);
        read_image(candidate_path, candidate);
        return run_sweep() | (fclose(report) != 0);
    }
    chip_file = getenv("CHIP_FILE");
    trace_file = getenv("CHIP_TRACE");
    driver_link = getenv("CHIP_DRIVER");
    read_faults(getenv("CHIP_FAULTS"));
    chip_fd = chip_file ? open(chip_file, O_RDWR) : -1;
    if (chip_fd < 0 || pread(chip_fd, chip->flash, FLASH_SIZE, 0) != FLASH_SIZE) {
        fprintf(stderr, "chip: CHIP_FILE is not a flash image\n");
        return 98;
    }
    return cstfw_main(argc, argv);
}
