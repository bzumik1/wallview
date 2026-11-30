#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/signalfd.h>
#include <sys/timerfd.h>
#include <time.h>
#include <unistd.h>
#include <drm_fourcc.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

#define MIN_CLOCK_KHZ 16000
#define MAX_CLOCK_KHZ 32000
#define MAX_SECONDS 60
#define PATTERN_SECONDS 5
#define RATE_TOLERANCE 0.02
#define RATE_CHECK_FLIPS 60
#define CPLL_KHZ 96000
#define MIN_MODE_SECONDS 2.0
#define MIN_HFP 12
#define MAX_HFP 295
#define MIN_HBP 15
#define MAX_HBP 37
#define MIN_VFP 2
#define MAX_VFP 12
#define MAX_HTOTAL 800
#define MIN_LINE_NS 21500
#define MIN_REFRESH_HZ 50.0
#define MAX_REFRESH_HZ 90.2

enum pattern {
    CHECKER_1X2,
    CHECKER_1X1,
    STRIPES_VERTICAL_1PX,
    STRIPES_HORIZONTAL_2PX,
    GREY_25,
    GREY_50,
    GREY_75,
    RAMPS,
    CROSSTALK,
    LINE_PAIRS,
    MOVING_BARS,
    EDGE_MARKERS,
    PATTERN_COUNT
};

static const char *pattern_names[PATTERN_COUNT] = {
    "checker 1x2 grey/black", "checker 1x1 grey/black", "vertical 1px stripes", "horizontal 2px stripes",
    "grey 25%", "grey 50%", "grey 75%", "grey and RGB ramps", "crosstalk boxes on grey", "1px line pairs",
    "moving bars", "edge markers",
};

#define CYCLED_PATTERNS EDGE_MARKERS

struct buffer {
    uint32_t handle, pitch, fb;
    uint64_t size;
    uint8_t *map;
};

struct output {
    int fd;
    uint32_t connector, crtc, plane;
    drmModeModeInfo original, requested, preferred;
    int has_preferred;
    uint32_t original_blob, requested_blob;
    struct buffer buffers[2];
    int front;
    uint32_t width, height;
};

static double started;

static double
now(void)
{
    struct timespec ts;

    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static void
say(const char *fmt, ...)
{
    va_list ap;

    printf("[%7.3f] ", now() - started);
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    putchar('\n');
    fflush(stdout);
}

static long
read_long(const char *path)
{
    FILE *f = fopen(path, "r");
    long value = -1;

    if (f) {
        if (fscanf(f, "%ld", &value) != 1)
            value = -1;
        fclose(f);
    }
    return value;
}

static void
read_word(const char *path, char *out, size_t size)
{
    FILE *f = fopen(path, "r");

    snprintf(out, size, "?");
    if (f) {
        if (fscanf(f, "%63s", out) != 1)
            snprintf(out, size, "?");
        fclose(f);
    }
}

static void
log_clocks(const char *when)
{
    char src_parent[64], mux_parent[64];

    read_word("/sys/kernel/debug/clk/dclk_vopb_src/clk_parent", src_parent, sizeof src_parent);
    read_word("/sys/kernel/debug/clk/dclk_vopb_mux/clk_parent", mux_parent, sizeof mux_parent);
    say("clocks %s: dclk_vopb=%ld dclk_vopb_src=%ld (parent %s) dclk_vopb_mux parent %s pll_cpll=%ld pll_npll=%ld pll_gpll=%ld",
        when,
        read_long("/sys/kernel/debug/clk/dclk_vopb/clk_rate"),
        read_long("/sys/kernel/debug/clk/dclk_vopb_src/clk_rate"), src_parent, mux_parent,
        read_long("/sys/kernel/debug/clk/pll_cpll/clk_rate"),
        read_long("/sys/kernel/debug/clk/pll_npll/clk_rate"),
        read_long("/sys/kernel/debug/clk/pll_gpll/clk_rate"));
}

static void
log_wifi(const char *when)
{
    FILE *f = fopen("/proc/net/wireless", "r");
    char line[256];

    while (f && fgets(line, sizeof line, f)) {
        char name[32];
        float link, level;

        if (sscanf(line, " %31[^:]: %*s %f %f", name, &link, &level) == 3) {
            say("wifi %s: %s link=%.0f level=%.0f", when, name, link, level);
        }
    }
    if (f)
        fclose(f);
}

static uint32_t
property_id(int fd, uint32_t object, uint32_t type, const char *name)
{
    drmModeObjectPropertiesPtr props = drmModeObjectGetProperties(fd, object, type);
    uint32_t id = 0;

    for (uint32_t i = 0; props && i < props->count_props && !id; i++) {
        drmModePropertyPtr prop = drmModeGetProperty(fd, props->props[i]);
        if (prop && !strcmp(prop->name, name))
            id = prop->prop_id;
        drmModeFreeProperty(prop);
    }
    drmModeFreeObjectProperties(props);
    return id;
}

static uint64_t
property_value(int fd, uint32_t object, uint32_t type, const char *name, int *found)
{
    drmModeObjectPropertiesPtr props = drmModeObjectGetProperties(fd, object, type);
    uint64_t value = 0;

    *found = 0;
    for (uint32_t i = 0; props && i < props->count_props && !*found; i++) {
        drmModePropertyPtr prop = drmModeGetProperty(fd, props->props[i]);
        if (prop && !strcmp(prop->name, name)) {
            value = props->prop_values[i];
            *found = 1;
        }
        drmModeFreeProperty(prop);
    }
    drmModeFreeObjectProperties(props);
    return value;
}

static int
open_kms_card(void)
{
    for (int i = 0; i < 8; i++) {
        char path[32];
        int fd;
        drmModeResPtr res;

        snprintf(path, sizeof path, "/dev/dri/card%d", i);
        fd = open(path, O_RDWR | O_CLOEXEC);
        if (fd < 0)
            continue;
        res = drmModeGetResources(fd);
        if (res && res->count_connectors > 0 && res->count_crtcs > 0) {
            drmModeFreeResources(res);
            say("kms device %s", path);
            return fd;
        }
        drmModeFreeResources(res);
        close(fd);
    }
    return -1;
}

static int
find_output(struct output *out)
{
    drmModeResPtr res = drmModeGetResources(out->fd);
    drmModePlaneResPtr planes;
    int ok = 0;

    for (int i = 0; res && i < res->count_connectors && !ok; i++) {
        drmModeConnectorPtr conn = drmModeGetConnector(out->fd, res->connectors[i]);
        if (conn && conn->connection == DRM_MODE_CONNECTED && conn->count_modes > 0) {
            int found;
            uint64_t crtc = property_value(out->fd, conn->connector_id, DRM_MODE_OBJECT_CONNECTOR, "CRTC_ID", &found);
            drmModeCrtcPtr c;

            out->connector = conn->connector_id;
            if (!found || !crtc) {
                drmModeEncoderPtr enc = drmModeGetEncoder(out->fd, conn->encoder_id);
                crtc = enc ? enc->crtc_id : 0;
                drmModeFreeEncoder(enc);
            }
            if (!crtc && res->count_crtcs > 0)
                crtc = res->crtcs[0];
            out->crtc = (uint32_t)crtc;
            c = drmModeGetCrtc(out->fd, out->crtc);
            if (c && c->mode_valid)
                out->original = c->mode;
            else
                out->original = conn->modes[0];
            for (int m = 0; m < conn->count_modes; m++)
                if (conn->modes[m].type & DRM_MODE_TYPE_PREFERRED) {
                    out->preferred = conn->modes[m];
                    out->has_preferred = 1;
                    if (!(c && c->mode_valid))
                        out->original = conn->modes[m];
                }
            drmModeFreeCrtc(c);
            ok = 1;
        }
        drmModeFreeConnector(conn);
    }
    planes = drmModeGetPlaneResources(out->fd);
    for (uint32_t i = 0; ok && planes && i < planes->count_planes && !out->plane; i++) {
        drmModePlanePtr p = drmModeGetPlane(out->fd, planes->planes[i]);
        int found;
        uint64_t type = property_value(out->fd, planes->planes[i], DRM_MODE_OBJECT_PLANE, "type", &found);
        int crtc_index = -1;

        for (int k = 0; res && k < res->count_crtcs; k++)
            if (res->crtcs[k] == out->crtc)
                crtc_index = k;
        if (p && found && type == DRM_PLANE_TYPE_PRIMARY && crtc_index >= 0 && (p->possible_crtcs & (1u << crtc_index)))
            out->plane = p->plane_id;
        drmModeFreePlane(p);
    }
    drmModeFreePlaneResources(planes);
    drmModeFreeResources(res);
    return ok && out->crtc && out->plane;
}

static int
create_buffer(struct output *out, struct buffer *b)
{
    struct drm_mode_create_dumb create = { .width = out->width, .height = out->height, .bpp = 32 };
    struct drm_mode_map_dumb map = { 0 };
    uint32_t handles[4] = { 0 }, pitches[4] = { 0 }, offsets[4] = { 0 };

    if (drmIoctl(out->fd, DRM_IOCTL_MODE_CREATE_DUMB, &create))
        return -1;
    b->handle = create.handle;
    b->pitch = create.pitch;
    b->size = create.size;
    handles[0] = b->handle;
    pitches[0] = b->pitch;
    if (drmModeAddFB2(out->fd, out->width, out->height, DRM_FORMAT_XRGB8888, handles, pitches, offsets, &b->fb, 0))
        return -1;
    map.handle = b->handle;
    if (drmIoctl(out->fd, DRM_IOCTL_MODE_MAP_DUMB, &map))
        return -1;
    b->map = mmap(NULL, b->size, PROT_READ | PROT_WRITE, MAP_SHARED, out->fd, map.offset);
    return b->map == MAP_FAILED ? -1 : 0;
}

static uint32_t
grey(unsigned level)
{
    return 0xff000000u | level << 16 | level << 8 | level;
}

static uint32_t
pixel(enum pattern p, uint32_t x, uint32_t y, uint32_t w, uint32_t h, unsigned frame)
{
    switch (p) {
    case CHECKER_1X2:
        return ((x + y / 2) & 1) ? grey(128) : grey(0);
    case CHECKER_1X1:
        return ((x + y) & 1) ? grey(128) : grey(0);
    case STRIPES_VERTICAL_1PX:
        return (x & 1) ? grey(255) : grey(0);
    case STRIPES_HORIZONTAL_2PX:
        return ((y / 2) & 1) ? grey(255) : grey(0);
    case GREY_25:
        return grey(64);
    case GREY_50:
        return grey(128);
    case GREY_75:
        return grey(192);
    case RAMPS: {
        unsigned step = x * 16 / w * 17;
        if (y < h / 4)
            return grey(step);
        if (y < h / 2)
            return 0xff000000u | step << 16;
        if (y < h * 3 / 4)
            return 0xff000000u | step << 8;
        return 0xff000000u | step;
    }
    case CROSSTALK:
        if (y >= h / 3 && y < h * 2 / 3 && x >= w / 12 && x < w / 12 + w / 3)
            return grey(0);
        if (y >= h / 3 && y < h * 2 / 3 && x >= w * 7 / 12 && x < w * 7 / 12 + w / 3)
            return grey(255);
        return grey(128);
    case LINE_PAIRS:
        if (y < h / 2)
            return (x & 1) ? grey(255) : grey(0);
        return (y & 1) ? grey(255) : grey(0);
    case EDGE_MARKERS: {
        static const uint32_t left[8] = { 0xffff0000u, 0xff00ff00u, 0xff0000ffu, 0xffffffffu,
                                          0xffff0000u, 0xff000000u, 0xff00ff00u, 0xff000000u };
        static const uint32_t right[8] = { 0xff000000u, 0xff00ffffu, 0xff000000u, 0xffff00ffu,
                                           0xffffffffu, 0xff00ffffu, 0xffff00ffu, 0xffffff00u };
        uint32_t background = y < h / 2 ? grey(0) : grey(128);
        if (y == 0 || y == h - 1)
            return grey(255);
        if ((y < 6 || y >= h - 6) && x % 8 == 0)
            return grey(255);
        if (x < 8)
            return left[x];
        if (x >= w - 8) {
            if (((y / 8) & 1) && x >= w - 4)
                return 0xffffff00u;
            return right[x - (w - 8)];
        }
        return background;
    }
    case MOVING_BARS: {
        unsigned shift = frame * 4;
        if (y < h / 2)
            return ((x + shift) / 40) & 1 ? grey(255) : grey(0);
        return ((y - h / 2 + shift) / 40) & 1 ? grey(255) : grey(32);
    }
    default:
        return grey(0);
    }
}

static void
draw(struct output *out, struct buffer *b, enum pattern p, unsigned frame)
{
    for (uint32_t y = 0; y < out->height; y++) {
        uint32_t *row = (uint32_t *)(b->map + (size_t)y * b->pitch);
        for (uint32_t x = 0; x < out->width; x++)
            row[x] = pixel(p, x, y, out->width, out->height, frame);
    }
}

static int
add(drmModeAtomicReqPtr req, int fd, uint32_t object, uint32_t type, const char *name, uint64_t value)
{
    uint32_t id = property_id(fd, object, type, name);

    if (!id) {
        say("missing property %s", name);
        return -1;
    }
    return drmModeAtomicAddProperty(req, object, id, value) < 0 ? -1 : 0;
}

static int
commit_mode(struct output *out, uint32_t blob, uint32_t fb, uint32_t flags)
{
    drmModeAtomicReqPtr req = drmModeAtomicAlloc();
    int ret = 0;

    if (!req)
        return -1;

    ret |= add(req, out->fd, out->connector, DRM_MODE_OBJECT_CONNECTOR, "CRTC_ID", out->crtc);
    ret |= add(req, out->fd, out->crtc, DRM_MODE_OBJECT_CRTC, "MODE_ID", blob);
    ret |= add(req, out->fd, out->crtc, DRM_MODE_OBJECT_CRTC, "ACTIVE", 1);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "FB_ID", fb);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "CRTC_ID", out->crtc);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "SRC_X", 0);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "SRC_Y", 0);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "SRC_W", (uint64_t)out->width << 16);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "SRC_H", (uint64_t)out->height << 16);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "CRTC_X", 0);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "CRTC_Y", 0);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "CRTC_W", out->width);
    ret |= add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "CRTC_H", out->height);
    if (!ret)
        ret = drmModeAtomicCommit(out->fd, req, flags | DRM_MODE_ATOMIC_ALLOW_MODESET, NULL);
    drmModeAtomicFree(req);
    return ret;
}

static int
commit_flip(struct output *out, uint32_t fb)
{
    drmModeAtomicReqPtr req = drmModeAtomicAlloc();
    int ret;

    if (!req)
        return -1;
    ret = add(req, out->fd, out->plane, DRM_MODE_OBJECT_PLANE, "FB_ID", fb);

    if (!ret)
        ret = drmModeAtomicCommit(out->fd, req, DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT, out);
    drmModeAtomicFree(req);
    return ret;
}

static void
log_mode(const char *what, const drmModeModeInfo *m)
{
    say("%s: \"%s\" clock=%u kHz h=%u/%u/%u/%u v=%u/%u/%u/%u vrefresh=%u (%.3f Hz)", what, m->name, m->clock,
        m->hdisplay, m->hsync_start, m->hsync_end, m->htotal, m->vdisplay, m->vsync_start, m->vsync_end, m->vtotal,
        m->vrefresh, m->clock * 1000.0 / ((double)m->htotal * m->vtotal));
}

static void
log_crtc(struct output *out, const char *when)
{
    drmModeCrtcPtr c = drmModeGetCrtc(out->fd, out->crtc);

    if (c && c->mode_valid)
        log_mode(when, &c->mode);
    else
        say("%s: crtc has no mode", when);
    drmModeFreeCrtc(c);
}

struct flip_stats {
    double last, first, min, max, sum;
    unsigned count, sequence_first, sequence_last;
    int pending;
};

static struct flip_stats stats;

static void
on_flip(int fd, unsigned sequence, unsigned sec, unsigned usec, void *data)
{
    double t = sec + usec / 1e6;

    (void)fd;
    (void)data;
    stats.pending = 0;
    if (stats.count == 0) {
        stats.first = t;
        stats.sequence_first = sequence;
    }
    stats.sequence_last = sequence;
    if (stats.count > 0) {
        double gap = t - stats.last;
        stats.sum += gap;
        if (stats.count == 1 || gap < stats.min)
            stats.min = gap;
        if (gap > stats.max)
            stats.max = gap;
    }
    stats.last = t;
    stats.count++;
}

static double
vblank_rate(void)
{
    if (stats.count < 2 || stats.last <= stats.first)
        return 0;
    return (stats.sequence_last - stats.sequence_first) / (stats.last - stats.first);
}

static unsigned
missed_vblanks(void)
{
    unsigned vblanks = stats.sequence_last - stats.sequence_first;

    return stats.count > 1 && vblanks > stats.count - 1 ? vblanks - (stats.count - 1) : 0;
}

static void
hold_mode_at_least(double since)
{
    while (now() - since < MIN_MODE_SECONDS) {
        double left = MIN_MODE_SECONDS - (now() - since);
        struct timespec ts = { .tv_sec = (time_t)left, .tv_nsec = (long)((left - (time_t)left) * 1e9) };
        nanosleep(&ts, NULL);
    }
}

static long
max_hbp_for(long clock_khz)
{
    if (clock_khz < 19200)
        return 28;
    if (clock_khz < 24000)
        return 31;
    if (clock_khz < 32000)
        return 36;
    return MAX_HBP;
}

static void
usage(const char *argv0)
{
    fprintf(stderr,
            "usage: %s <clock-kHz %d..%d> <seconds 1..%d> [<hfp %d..%d> <hsa> <hbp %d..%d> <vfp %d..%d> [<pattern 1..%d>]]\n"
            "hsa, vsa and vbp must stay as in the panel's mode; without a pattern the patterns cycle every %d s\n",
            argv0, MIN_CLOCK_KHZ, MAX_CLOCK_KHZ, MAX_SECONDS, MIN_HFP, MAX_HFP, MIN_HBP, MAX_HBP, MIN_VFP, MAX_VFP,
            PATTERN_COUNT, PATTERN_SECONDS);
}

int
main(int argc, char **argv)
{
    struct output out = { 0 };
    long clock_khz, seconds, hfp = -1, hsa = -1, hbp = -1, vfp = -1, pinned = -1;
    sigset_t mask;
    int sfd, tfd, failed = 0, reverted = 0, current_pattern = CHECKER_1X2;
    double committed = 0;
    long restored_rate, cpll_before, gpll_before, npll_before;
    char src_parent_before[64], mux_parent_before[64], src_parent_during[64], mux_parent_during[64];
    struct itimerspec deadline = { 0 };
    drmEventContext events = { .version = 2, .page_flip_handler = on_flip };
    double expected_hz, measured_hz = 0;
    unsigned frame = 0;
    char *end;

    started = now();
    if (argc != 3 && argc != 7 && argc != 8) {
        usage(argv[0]);
        return 2;
    }
    clock_khz = strtol(argv[1], &end, 10);
    if (*end || clock_khz < MIN_CLOCK_KHZ || clock_khz > MAX_CLOCK_KHZ) {
        usage(argv[0]);
        return 2;
    }
    if (CPLL_KHZ % clock_khz && !getenv("REFRESHTEST_ANY_CLOCK")) {
        fprintf(stderr, "%ld kHz is not 96000 kHz divided by an integer; set REFRESHTEST_ANY_CLOCK=1 to try it anyway\n", clock_khz);
        return 2;
    }
    seconds = strtol(argv[2], &end, 10);
    if (*end || seconds < 1 || seconds > MAX_SECONDS) {
        usage(argv[0]);
        return 2;
    }
    if (argc >= 7) {
        long *fields[4] = { &hfp, &hsa, &hbp, &vfp };
        for (int i = 0; i < 4; i++) {
            *fields[i] = strtol(argv[3 + i], &end, 10);
            if (*end || *fields[i] < 0) {
                usage(argv[0]);
                return 2;
            }
        }
        if (hfp < MIN_HFP || hfp > MAX_HFP || hbp < MIN_HBP || hbp > MAX_HBP || vfp < MIN_VFP || vfp > MAX_VFP) {
            usage(argv[0]);
            return 2;
        }
        if (getenv("REFRESHTEST_ANY_CLOCK")) {
            fprintf(stderr, "timing arguments are refused with REFRESHTEST_ANY_CLOCK\n");
            return 2;
        }
        if (hbp > max_hbp_for(clock_khz)) {
            fprintf(stderr, "hbp %ld is above %ld at %ld kHz, where the DSI host has no time for low power in the back porch\n",
                    hbp, max_hbp_for(clock_khz), clock_khz);
            return 2;
        }
    }
    if (argc == 8) {
        pinned = strtol(argv[7], &end, 10);
        if (*end || pinned < 1 || pinned > PATTERN_COUNT) {
            usage(argv[0]);
            return 2;
        }
        pinned--;
    }

    sigemptyset(&mask);
    sigaddset(&mask, SIGINT);
    sigaddset(&mask, SIGTERM);
    sigaddset(&mask, SIGHUP);
    sigaddset(&mask, SIGQUIT);
    sigaddset(&mask, SIGPIPE);
    if (sigprocmask(SIG_BLOCK, &mask, NULL) || (sfd = signalfd(-1, &mask, SFD_CLOEXEC)) < 0) {
        perror("signalfd");
        return 1;
    }
    tfd = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC);
    if (tfd < 0) {
        perror("timerfd");
        return 1;
    }

    out.fd = open_kms_card();
    if (out.fd < 0) {
        say("no kms device");
        return 1;
    }
    if (drmSetClientCap(out.fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1) || drmSetClientCap(out.fd, DRM_CLIENT_CAP_ATOMIC, 1)) {
        say("atomic not supported");
        return 1;
    }
    if (drmSetMaster(out.fd)) {
        say("drm master refused (%s): another process holds the display", strerror(errno));
        return 1;
    }
    if (!find_output(&out)) {
        say("no connected output with a primary plane");
        return 1;
    }
    if (!out.has_preferred || out.original.clock != out.preferred.clock || out.original.htotal != out.preferred.htotal ||
        out.original.vtotal != out.preferred.vtotal || out.original.hsync_start != out.preferred.hsync_start ||
        out.original.hsync_end != out.preferred.hsync_end || out.original.vsync_start != out.preferred.vsync_start ||
        out.original.vsync_end != out.preferred.vsync_end) {
        log_mode("current mode", &out.original);
        say("the current mode is not the panel's preferred mode, refusing");
        return 1;
    }
    out.width = out.original.hdisplay;
    out.height = out.original.vdisplay;
    out.requested = out.original;
    out.requested.clock = (uint32_t)clock_khz;
    if (hfp >= 0) {
        uint16_t vsa = out.original.vsync_end - out.original.vsync_start;
        uint16_t vbp = out.original.vtotal - out.original.vsync_end;
        if (hsa != out.original.hsync_end - out.original.hsync_start) {
            say("hsa %ld differs from the panel's %d, refusing", hsa, out.original.hsync_end - out.original.hsync_start);
            return 2;
        }
        out.requested.hsync_start = out.requested.hdisplay + hfp;
        out.requested.hsync_end = out.requested.hsync_start + hsa;
        out.requested.htotal = out.requested.hsync_end + hbp;
        out.requested.vsync_start = out.requested.vdisplay + vfp;
        out.requested.vsync_end = out.requested.vsync_start + vsa;
        out.requested.vtotal = out.requested.vsync_end + vbp;
    }
    if (out.requested.htotal > MAX_HTOTAL ||
        (double)out.requested.htotal * 1e6 / out.requested.clock < MIN_LINE_NS - 0.5) {
        log_mode("rejected mode", &out.requested);
        say("line too long or shorter than %d ns, refusing", MIN_LINE_NS);
        return 2;
    }
    {
        double hz = out.requested.clock * 1000.0 / ((double)out.requested.htotal * out.requested.vtotal);
        if (hz < MIN_REFRESH_HZ || hz > MAX_REFRESH_HZ) {
            log_mode("rejected mode", &out.requested);
            say("refresh %.3f Hz outside %.0f..%.1f Hz, refusing", hz, MIN_REFRESH_HZ, MAX_REFRESH_HZ);
            return 2;
        }
    }
    out.requested.vrefresh = (uint32_t)lround(clock_khz * 1000.0 / ((double)out.requested.htotal * out.requested.vtotal));
    out.requested.type &= ~DRM_MODE_TYPE_PREFERRED;
    snprintf(out.requested.name, sizeof out.requested.name, "%ux%u@%u", out.width, out.height, out.requested.vrefresh);
    expected_hz = clock_khz * 1000.0 / ((double)out.requested.htotal * out.requested.vtotal);
    log_mode("original mode", &out.original);
    log_mode("requested mode", &out.requested);
    log_clocks("before");
    cpll_before = read_long("/sys/kernel/debug/clk/pll_cpll/clk_rate");
    gpll_before = read_long("/sys/kernel/debug/clk/pll_gpll/clk_rate");
    npll_before = read_long("/sys/kernel/debug/clk/pll_npll/clk_rate");
    read_word("/sys/kernel/debug/clk/dclk_vopb_src/clk_parent", src_parent_before, sizeof src_parent_before);
    read_word("/sys/kernel/debug/clk/dclk_vopb_mux/clk_parent", mux_parent_before, sizeof mux_parent_before);
    if (strcmp(src_parent_before, "cpll")) {
        say("dclk_vopb_src parent is %s, not cpll, refusing", src_parent_before);
        return 1;
    }
    log_wifi("before");

    if (drmModeCreatePropertyBlob(out.fd, &out.original, sizeof out.original, &out.original_blob) ||
        drmModeCreatePropertyBlob(out.fd, &out.requested, sizeof out.requested, &out.requested_blob)) {
        say("mode blob failed");
        return 1;
    }
    if (create_buffer(&out, &out.buffers[0]) || create_buffer(&out, &out.buffers[1])) {
        say("buffer allocation failed");
        return 1;
    }
    if (pinned >= 0)
        current_pattern = (int)pinned;
    draw(&out, &out.buffers[0], (enum pattern)current_pattern, 0);
    draw(&out, &out.buffers[1], (enum pattern)current_pattern, 0);

    if (commit_mode(&out, out.requested_blob, out.buffers[0].fb, DRM_MODE_ATOMIC_TEST_ONLY)) {
        say("test-only commit of the requested mode refused: %s", strerror(errno));
        return 1;
    }
    if (commit_mode(&out, out.original_blob, out.buffers[0].fb, DRM_MODE_ATOMIC_TEST_ONLY)) {
        say("test-only commit of the original mode refused: %s", strerror(errno));
        return 1;
    }
    say("test-only commits passed");
    say("pattern %d: %s%s", current_pattern + 1, pattern_names[current_pattern], pinned >= 0 ? " (pinned)" : "");

    deadline.it_value.tv_sec = seconds;
    if (timerfd_settime(tfd, 0, &deadline, NULL)) {
        perror("timerfd_settime");
        return 1;
    }

    if (commit_mode(&out, out.requested_blob, out.buffers[0].fb, 0)) {
        committed = now();
        say("commit of the requested mode failed: %s", strerror(errno));
        failed = 1;
    } else {
        committed = now();
        say("requested mode committed");
        log_crtc(&out, "read-back mode");
        log_clocks("during");
        read_word("/sys/kernel/debug/clk/dclk_vopb_src/clk_parent", src_parent_during, sizeof src_parent_during);
        read_word("/sys/kernel/debug/clk/dclk_vopb_mux/clk_parent", mux_parent_during, sizeof mux_parent_during);
        if (read_long("/sys/kernel/debug/clk/dclk_vopb/clk_rate") != clock_khz * 1000 ||
            read_long("/sys/kernel/debug/clk/pll_cpll/clk_rate") != cpll_before ||
            read_long("/sys/kernel/debug/clk/pll_gpll/clk_rate") != gpll_before ||
            read_long("/sys/kernel/debug/clk/pll_npll/clk_rate") != npll_before ||
            strcmp(src_parent_during, src_parent_before) || strcmp(mux_parent_during, mux_parent_before)) {
            say("dclk_vopb is not the requested clock, a PLL changed or a clock parent changed, reverting");
            failed = 1;
        }
        out.front = 0;
        if (!failed) {
            if (commit_flip(&out, out.buffers[1].fb)) {
                say("first flip failed: %s", strerror(errno));
                failed = 1;
            } else {
                stats.pending = 1;
                out.front = 1;
            }
        }
    }

    while (!failed) {
        struct pollfd fds[3] = {
            { .fd = out.fd, .events = POLLIN },
            { .fd = tfd, .events = POLLIN },
            { .fd = sfd, .events = POLLIN },
        };
        int pattern = pinned >= 0 ? (int)pinned : (int)((now() - started) / PATTERN_SECONDS) % CYCLED_PATTERNS;
        int r = poll(fds, 3, 1000);

        if (r < 0 && errno != EINTR) {
            say("poll failed: %s", strerror(errno));
            failed = 1;
            break;
        }
        if (fds[2].revents & POLLIN) {
            struct signalfd_siginfo si;
            if (read(sfd, &si, sizeof si) > 0)
                say("signal %u, reverting", si.ssi_signo);
            break;
        }
        if (fds[1].revents & POLLIN) {
            say("time is up, reverting");
            break;
        }
        if (r == 0) {
            say("no flip completed within 1 s, reverting");
            failed = 1;
            break;
        }
        if (fds[0].revents & POLLIN) {
            drmHandleEvent(out.fd, &events);
            if (stats.count == RATE_CHECK_FLIPS) {
                measured_hz = vblank_rate();
                say("measured %.3f Hz over %u flips (%u missed vblanks), expected %.3f Hz", measured_hz, stats.count,
                    missed_vblanks(), expected_hz);
                log_wifi("during");
                if (fabs(measured_hz - expected_hz) / expected_hz > RATE_TOLERANCE) {
                    say("measured rate off by more than %.0f %%, reverting", RATE_TOLERANCE * 100);
                    failed = 1;
                    break;
                }
            }
            if (!stats.pending) {
                struct buffer *back = &out.buffers[out.front ^ 1];
                if (pattern != current_pattern) {
                    say("pattern %d: %s", pattern + 1, pattern_names[pattern]);
                    current_pattern = pattern;
                    draw(&out, &out.buffers[0], (enum pattern)pattern, frame);
                    draw(&out, &out.buffers[1], (enum pattern)pattern, frame);
                } else if (pattern == MOVING_BARS) {
                    draw(&out, back, MOVING_BARS, frame);
                }
                frame++;
                if (commit_flip(&out, back->fb)) {
                    say("flip failed: %s", strerror(errno));
                    failed = 1;
                    break;
                }
                stats.pending = 1;
                out.front ^= 1;
            }
        }
    }

    while (stats.pending) {
        struct pollfd pfd = { .fd = out.fd, .events = POLLIN };
        if (poll(&pfd, 1, 500) <= 0)
            break;
        drmHandleEvent(out.fd, &events);
    }
    hold_mode_at_least(committed);
    if (commit_mode(&out, out.original_blob, out.buffers[out.front].fb, 0)) {
        say("revert commit failed: %s; closing the device so the console restores the preferred mode", strerror(errno));
    } else {
        reverted = 1;
        say("original mode restored");
    }
    log_crtc(&out, "read-back mode after revert");
    log_clocks("after");
    restored_rate = read_long("/sys/kernel/debug/clk/dclk_vopb/clk_rate");
    if (restored_rate != (long)out.original.clock * 1000) {
        say("dclk_vopb after revert is %ld Hz, expected %ld Hz", restored_rate, (long)out.original.clock * 1000);
        failed = 1;
    }
    if (stats.count > 1)
        measured_hz = vblank_rate();
    printf("{\"requestedClockKHz\":%ld,\"expectedHz\":%.3f,\"measuredHz\":%.3f,\"flips\":%u,\"missedVblanks\":%u,\"minGapMs\":%.3f,"
           "\"maxGapMs\":%.3f,\"meanGapMs\":%.3f,\"reverted\":%s,\"failed\":%s}\n",
           clock_khz, expected_hz, measured_hz, stats.count, missed_vblanks(), stats.min * 1000, stats.max * 1000,
           stats.count > 1 ? stats.sum / (stats.count - 1) * 1000 : 0, reverted ? "true" : "false",
           failed ? "true" : "false");
    fflush(stdout);
    drmDropMaster(out.fd);
    close(out.fd);
    return failed || !reverted;
}
