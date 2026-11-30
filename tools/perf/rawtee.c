#include <errno.h>
#include <fcntl.h>
#include <linux/input.h>
#include <linux/uinput.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>

#define BITS(n) (((n) + 8 * sizeof(long) - 1) / (8 * sizeof(long)))

static volatile sig_atomic_t stop;

static void
on_signal(int sig)
{
    (void)sig;
    stop = 1;
}

static int
test_bit(const unsigned long *bits, int n)
{
    return (bits[n / (8 * sizeof(long))] >> (n % (8 * sizeof(long)))) & 1;
}

static int
find_device(const char *prefix)
{
    for (int i = 0; i < 32; i++) {
        char path[32];
        char name[128] = "";
        int fd;

        snprintf(path, sizeof(path), "/dev/input/event%d", i);
        fd = open(path, O_RDONLY);
        if (fd < 0)
            continue;
        if (ioctl(fd, EVIOCGNAME(sizeof(name)), name) >= 0 && !strncmp(name, prefix, strlen(prefix)))
            return fd;
        close(fd);
    }
    return -1;
}

static int
clone_device(int in)
{
    unsigned long ev[BITS(EV_MAX + 1)] = { 0 };
    unsigned long abs[BITS(ABS_MAX + 1)] = { 0 };
    unsigned long key[BITS(KEY_MAX + 1)] = { 0 };
    unsigned long prop[BITS(INPUT_PROP_MAX + 1)] = { 0 };
    struct uinput_setup setup = { 0 };
    struct input_id id;
    int out = open("/dev/uinput", O_WRONLY | O_NONBLOCK);

    if (out < 0)
        return -1;
    ioctl(in, EVIOCGBIT(0, sizeof(ev)), ev);
    ioctl(in, EVIOCGBIT(EV_ABS, sizeof(abs)), abs);
    ioctl(in, EVIOCGBIT(EV_KEY, sizeof(key)), key);
    ioctl(in, EVIOCGPROP(sizeof(prop)), prop);
    for (int t = 0; t <= EV_MAX; t++)
        if (test_bit(ev, t))
            ioctl(out, UI_SET_EVBIT, t);
    for (int k = 0; k <= KEY_MAX; k++)
        if (test_bit(key, k))
            ioctl(out, UI_SET_KEYBIT, k);
    for (int p = 0; p <= INPUT_PROP_MAX; p++)
        if (test_bit(prop, p))
            ioctl(out, UI_SET_PROPBIT, p);
    for (int a = 0; a <= ABS_MAX; a++) {
        struct uinput_abs_setup s = { .code = (unsigned short)a };

        if (!test_bit(abs, a) || ioctl(in, EVIOCGABS(a), &s.absinfo) < 0)
            continue;
        ioctl(out, UI_SET_ABSBIT, a);
        ioctl(out, UI_ABS_SETUP, &s);
    }
    ioctl(in, EVIOCGID, &id);
    setup.id = id;
    snprintf(setup.name, sizeof(setup.name), "Hynitron tee");
    if (ioctl(out, UI_DEV_SETUP, &setup) < 0 || ioctl(out, UI_DEV_CREATE) < 0) {
        close(out);
        return -1;
    }
    return out;
}

int
main(int argc, char **argv)
{
    if (argc < 2) {
        fprintf(stderr, "usage: rawtee <log file>\n");
        return 2;
    }

    int in = find_device("Hynitron cst");
    if (in < 0) {
        fprintf(stderr, "rawtee: touchscreen not found\n");
        return 1;
    }
    int clock = CLOCK_MONOTONIC;
    ioctl(in, EVIOCSCLOCKID, &clock);
    if (ioctl(in, EVIOCGRAB, 1) < 0) {
        perror("rawtee: grab");
        return 1;
    }
    int out = clone_device(in);
    if (out < 0) {
        perror("rawtee: uinput");
        return 1;
    }
    FILE *log = fopen(argv[1], "ab");
    if (!log) {
        perror("rawtee: log");
        return 1;
    }
    signal(SIGTERM, on_signal);
    signal(SIGINT, on_signal);

    struct input_event e[64];
    while (!stop) {
        ssize_t n = read(in, e, sizeof(e));

        if (n < 0) {
            if (errno == EINTR)
                continue;
            break;
        }
        if (write(out, e, (size_t)n) != n)
            break;
        fwrite(e, 1, (size_t)n, log);
        for (size_t i = 0; i < (size_t)n / sizeof(e[0]); i++)
            if (e[i].type == EV_SYN && e[i].code == SYN_REPORT) {
                fflush(log);
                break;
            }
    }
    fclose(log);
    ioctl(out, UI_DEV_DESTROY);
    return 0;
}
