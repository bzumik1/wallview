#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <linux/uinput.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define STEP_MS 8

static int fd;

static void
emit(int type, int code, int value)
{
    struct input_event ev = { .type = type, .code = code, .value = value };
    if (write(fd, &ev, sizeof(ev)) != sizeof(ev))
        exit(1);
}

static void
sleep_ms(int ms)
{
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    nanosleep(&ts, NULL);
}

static void
sleep_until(const struct timespec *start, long offset_ms)
{
    struct timespec at = *start;
    at.tv_sec += offset_ms / 1000;
    at.tv_nsec += (offset_ms % 1000) * 1000000L;
    if (at.tv_nsec >= 1000000000L) {
        at.tv_sec++;
        at.tv_nsec -= 1000000000L;
    }
    while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &at, NULL))
        ;
}

static void
setup_abs(int code, int max)
{
    struct uinput_abs_setup abs = { .code = code, .absinfo = { .minimum = 0, .maximum = max } };
    ioctl(fd, UI_ABS_SETUP, &abs);
}

static int
clamp(int v)
{
    return v < 0 ? 0 : v > 479 ? 479 : v;
}

static void
contact(int x, int y, int down)
{
    x = clamp(x);
    y = clamp(y);
    if (down) {
        emit(EV_ABS, ABS_MT_SLOT, 0);
        emit(EV_ABS, ABS_MT_TRACKING_ID, 1);
    }
    emit(EV_ABS, ABS_MT_POSITION_X, x);
    emit(EV_ABS, ABS_MT_POSITION_Y, y);
    emit(EV_ABS, ABS_X, x);
    emit(EV_ABS, ABS_Y, y);
    if (down)
        emit(EV_KEY, BTN_TOUCH, 1);
    emit(EV_SYN, SYN_REPORT, 0);
}

static void
release(void)
{
    emit(EV_ABS, ABS_MT_TRACKING_ID, -1);
    emit(EV_KEY, BTN_TOUCH, 0);
    emit(EV_SYN, SYN_REPORT, 0);
}

static void
mark(const char *what)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    fprintf(stderr, "%s %ld.%06ld\n", what, (long)ts.tv_sec, ts.tv_nsec / 1000);
}

static void
line(int x0, int y0, int x1, int y1, int duration_ms)
{
    int steps = duration_ms / STEP_MS;
    struct timespec start;

    clock_gettime(CLOCK_MONOTONIC, &start);
    mark("down");
    contact(x0, y0, 1);
    for (int i = 1; i <= steps; i++) {
        sleep_until(&start, (long)i * STEP_MS);
        contact(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps, 0);
    }
    release();
    mark("up");
}

static void
arc(int cx, int cy, int r, double from_deg, double to_deg, int duration_ms)
{
    int steps = duration_ms / STEP_MS;
    double from = from_deg * M_PI / 180, to = to_deg * M_PI / 180;
    struct timespec start;

    clock_gettime(CLOCK_MONOTONIC, &start);
    mark("down");
    contact(cx + (int)lround(r * cos(from)), cy + (int)lround(r * sin(from)), 1);
    for (int i = 1; i <= steps; i++) {
        double a = from + (to - from) * i / steps;
        sleep_until(&start, (long)i * STEP_MS);
        contact(cx + (int)lround(r * cos(a)), cy + (int)lround(r * sin(a)), 0);
    }
    release();
    mark("up");
}

static void
tap(int x, int y, int hold_ms)
{
    mark("down");
    contact(x, y, 1);
    sleep_ms(hold_ms);
    release();
    mark("up");
}

static int
usage(void)
{
    fprintf(stderr,
        "usage: touchplay scroll [repeat] [x [distance [duration_ms]]]\n"
        "       touchplay tap [repeat] [x y [hold_ms]]\n"
        "       touchplay hswipe [repeat] [y [distance [duration_ms]]]\n"
        "       touchplay arc [repeat] [cx cy r [sweep_deg [duration_ms]]]\n");
    return 2;
}

static int
arg(int argc, char **argv, int i, int fallback, int min, int max)
{
    char *end;
    long value;

    if (argc <= i)
        return fallback;
    errno = 0;
    value = strtol(argv[i], &end, 10);
    if (errno || end == argv[i] || *end || value < min || value > max)
        exit(usage());
    return (int)value;
}

int
main(int argc, char **argv)
{
    const char *mode = argc > 1 ? argv[1] : "scroll";
    int repeat = arg(argc, argv, 2, 4, 1, INT_MAX);
    struct uinput_setup setup = { .id = { .bustype = BUS_VIRTUAL, .vendor = 0x1, .product = 0x1 } };

    if (strcmp(mode, "scroll") && strcmp(mode, "tap") && strcmp(mode, "hswipe") && strcmp(mode, "arc"))
        return usage();
    fd = open("/dev/uinput", O_WRONLY | O_NONBLOCK);
    if (fd < 0)
        return 1;
    ioctl(fd, UI_SET_EVBIT, EV_KEY);
    ioctl(fd, UI_SET_KEYBIT, BTN_TOUCH);
    ioctl(fd, UI_SET_EVBIT, EV_ABS);
    ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT);
    setup_abs(ABS_X, 479);
    setup_abs(ABS_Y, 479);
    setup_abs(ABS_MT_SLOT, 0);
    setup_abs(ABS_MT_TRACKING_ID, 65535);
    setup_abs(ABS_MT_POSITION_X, 479);
    setup_abs(ABS_MT_POSITION_Y, 479);
    strcpy(setup.name, "wallview-touchplay");
    ioctl(fd, UI_DEV_SETUP, &setup);
    ioctl(fd, UI_DEV_CREATE);
    sleep(2);

    for (int i = 0; i < repeat; i++) {
        if (!strcmp(mode, "tap")) {
            tap(arg(argc, argv, 3, 240, 0, 479), arg(argc, argv, 4, 240, 0, 479), arg(argc, argv, 5, 30, 0, INT_MAX));
            sleep_ms(1500);
        } else if (!strcmp(mode, "hswipe")) {
            int y = arg(argc, argv, 3, 240, 0, 479), distance = arg(argc, argv, 4, 240, 0, 479);
            int duration = arg(argc, argv, 5, 200, 0, INT_MAX);
            int left = (480 - distance) / 2, right = left + distance;
            line(right, y, left, y, duration);
            sleep_ms(1200);
            line(left, y, right, y, duration);
            sleep_ms(1200);
        } else if (!strcmp(mode, "arc")) {
            int cx = arg(argc, argv, 3, 240, 0, 479), cy = arg(argc, argv, 4, 240, 0, 479), r = arg(argc, argv, 5, 138, 1, 479);
            int sweep = arg(argc, argv, 6, 90, 1, 360), duration = arg(argc, argv, 7, 250, 0, INT_MAX);
            arc(cx, cy, r, 270 - sweep / 2.0, 270 + sweep / 2.0, duration);
            sleep_ms(1200);
            arc(cx, cy, r, 270 + sweep / 2.0, 270 - sweep / 2.0, duration);
            sleep_ms(1200);
        } else {
            int x = arg(argc, argv, 3, 240, 0, 479), distance = arg(argc, argv, 4, 280, 0, 479);
            int duration = arg(argc, argv, 5, 250, 0, INT_MAX);
            int bottom = 260 + distance / 2, top = 260 - distance / 2;
            line(x, bottom, x, top, duration);
            sleep_ms(1200);
            line(x, top, x, bottom, duration);
            sleep_ms(1200);
        }
    }
    sleep(1);
    ioctl(fd, UI_DEV_DESTROY);
    return 0;
}
