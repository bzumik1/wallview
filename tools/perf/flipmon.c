#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

#define MAX_PLANES 16
#define LATE_SAMPLE_US 2000

static int
is_cursor_plane(int fd, uint32_t plane)
{
    drmModeObjectPropertiesPtr props = drmModeObjectGetProperties(fd, plane, DRM_MODE_OBJECT_PLANE);
    int cursor = 0;

    for (uint32_t j = 0; props && j < props->count_props; j++) {
        drmModePropertyPtr prop = drmModeGetProperty(fd, props->props[j]);
        if (prop && !strcmp(prop->name, "type") && props->prop_values[j] == DRM_PLANE_TYPE_CURSOR)
            cursor = 1;
        drmModeFreeProperty(prop);
    }
    drmModeFreeObjectProperties(props);
    return cursor;
}

static int
content_planes(int fd, uint32_t *ids)
{
    drmModePlaneResPtr planes = drmModeGetPlaneResources(fd);
    int count = 0;

    for (uint32_t i = 0; planes && i < planes->count_planes; i++) {
        if (is_cursor_plane(fd, planes->planes[i]))
            continue;
        if (count == MAX_PLANES) {
            fprintf(stderr, "more than %d planes, the rest are not watched\n", MAX_PLANES);
            break;
        }
        ids[count++] = planes->planes[i];
    }
    drmModeFreePlaneResources(planes);
    return count;
}

static uint32_t
changed_plane(int fd, const uint32_t *ids, uint32_t *last, int count, int *first)
{
    uint32_t changed = 0;

    for (int i = 0; i < count; i++) {
        drmModePlanePtr p = drmModeGetPlane(fd, ids[i]);
        uint32_t fb = p ? p->fb_id : 0;

        if (fb && fb != last[i] && !changed)
            changed = ids[i];
        last[i] = fb;
        drmModeFreePlane(p);
    }
    if (*first) {
        *first = 0;
        return 0;
    }
    return changed;
}

int
main(int argc, char **argv)
{
    int seconds = argc > 1 ? atoi(argv[1]) : 10;
    int fd = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
    int times = getenv("FLIPMON_TIMES") != NULL;
    uint32_t ids[MAX_PLANES], last[MAX_PLANES] = { 0 };
    uint32_t sequence = 0;
    int count, first = 1, skipped = 0, late = 0;
    int vblanks = 0, flips = 0, idle_run = 0, longest_gap = 0, gaps[8] = { 0 };

    if (fd >= 0)
        drmSetClientCap(fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1);
    if (fd < 0 || !(count = content_planes(fd, ids))) {
        fprintf(stderr, "no planes\n");
        return 1;
    }
    for (int total = seconds * 60; vblanks < total; vblanks++) {
        drmVBlank vbl = { .request = { .type = DRM_VBLANK_RELATIVE, .sequence = 1 } };
        struct timespec now;
        long long behind;
        uint32_t plane;

        if (drmWaitVBlank(fd, &vbl))
            return 1;
        if (vblanks && vbl.reply.sequence - sequence > 1) {
            skipped += vbl.reply.sequence - sequence - 1;
            if (times)
                fprintf(stderr, "skip %ld.%06ld %u\n", (long)vbl.reply.tval_sec, (long)vbl.reply.tval_usec,
                        vbl.reply.sequence - sequence - 1);
        }
        sequence = vbl.reply.sequence;
        plane = changed_plane(fd, ids, last, count, &first);
        clock_gettime(CLOCK_MONOTONIC, &now);
        behind = (now.tv_sec - (long long)vbl.reply.tval_sec) * 1000000 + now.tv_nsec / 1000 - vbl.reply.tval_usec;
        if (behind > LATE_SAMPLE_US) {
            late++;
            if (times)
                fprintf(stderr, "late %ld.%06ld %lld\n", (long)vbl.reply.tval_sec, (long)vbl.reply.tval_usec, behind / 1000);
        }
        if (plane) {
            if (times)
                fprintf(stderr, "flip %ld.%06ld plane %u\n", (long)vbl.reply.tval_sec, (long)vbl.reply.tval_usec, plane);
            flips++;
            gaps[idle_run < 7 ? idle_run : 7]++;
            if (idle_run > longest_gap)
                longest_gap = idle_run;
            idle_run = 0;
        } else {
            idle_run++;
        }
    }
    printf("{\"vblanks\":%d,\"flips\":%d,\"skippedVblanks\":%d,\"lateSamples\":%d,\"longestGapVblanks\":%d,\"gapHistogram\":[%d,%d,%d,%d,%d,%d,%d,%d]}\n",
           vblanks, flips, skipped, late, longest_gap, gaps[0], gaps[1], gaps[2], gaps[3], gaps[4], gaps[5], gaps[6], gaps[7]);
    return 0;
}
