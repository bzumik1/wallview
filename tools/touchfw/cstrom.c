/*
 * cstrom — read CST226SE memory through the trampoline window (register band 0xC000).
 * Runs on the panel while the chip runs the trampoline image (NORMAL app mode, NOT boot mode).
 * Refuses while the kernel driver is bound.
 *
 * Window: reading register 0xC000 + (addr/64) returns 64 bytes at absolute address `addr`
 * (addr a multiple of 64, 0 <= addr < 0x10000). Flash is 0x0000-0x1DFF, factory code ~0x8000-0xE000.
 *
 * SAFETY NOTES (from review):
 *  - NEVER send data bytes to the 0xC000 band: with index 0, trailing bytes would be stored at
 *    page*64 (handler data-write path). This tool only ever writes the 2-byte address, never data.
 *  - Address MUST be 64-aligned and < 0x10000: otherwise the computed register can leave the band
 *    (e.g. 0x44380 -> 0xD10E watchdog reset, 0x44140 -> 0xD105 sleep). Bounds enforced below.
 *  - The firmware main loop can reset the window base to RAM 0x20000010 mid-transaction when it
 *    publishes a touch report and the (unbound) host does not ACK. So every read is taken twice and
 *    accepted only if the two agree; and the D040 frame counter is checked around a dump to catch a
 *    reset. Keep the panel untouched (no finger / kiosk showing a harmless page) during reads.
 */
#include <fcntl.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define ADDR 0x5a
#define I2C_DEV "/dev/i2c-1"
#define DRIVER_LINK "/sys/bus/i2c/drivers/Hynitron-TS/1-005a"
#define WIN 64
#define BAND 0xC000
#define MAXADDR 0x10000
#define RETRIES 5
#define IMAGE_SIZE 7680

static int i2c;

static int
xfer(struct i2c_msg *m, int n)
{
    struct i2c_rdwr_ioctl_data d = { m, (uint32_t)n };

    return ioctl(i2c, I2C_RDWR, &d) == n ? 0 : -1;
}

/* write 2-byte register address, repeated-START, then read len bytes */
static int
rd(uint16_t reg, uint8_t *buf, int len)
{
    uint8_t r[2] = { reg >> 8, reg & 0xff };
    struct i2c_msg m[2] = { { ADDR, 0, 2, r }, { ADDR, I2C_M_RD, (uint16_t)len, buf } };

    return xfer(m, 2);
}

/* one 64-byte window read at an absolute address; -2 if the address is out of the safe band */
static int
read_at(uint32_t addr, uint8_t *buf)
{
    if (addr % WIN || addr >= MAXADDR)
        return -2;
    return rd((uint16_t)(BAND + addr / WIN), buf, WIN);
}

/* read a window twice (up to RETRIES) and accept only a matching pair; 1 = unstable, <0 = I/O/bounds */
static int
read_verified(uint32_t addr, uint8_t *buf)
{
    uint8_t a[WIN], b[WIN];

    for (int t = 0; t < RETRIES; t++) {
        int r1 = read_at(addr, a);
        int r2 = read_at(addr, b);

        if (r1 || r2)
            return r1 ? r1 : r2;
        if (!memcmp(a, b, WIN)) {
            memcpy(buf, a, WIN);
            return 0;
        }
    }
    return 1;
}

/* D040: 32-bit frame counter (big endian), rises each scanned frame, restarts at 0 on reset */
static long
frames(void)
{
    uint8_t b[4] = { 0 };

    if (rd(0xd040, b, 4))
        return -1;
    return ((long)b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3];
}

static int
selftest(const char *image)
{
    uint8_t img[IMAGE_SIZE], buf[WIN];
    FILE *f = fopen(image, "rb");

    if (!f || fread(img, 1, IMAGE_SIZE, f) != IMAGE_SIZE) {
        fprintf(stderr, "cstrom: %s: cannot read %d bytes\n", image, IMAGE_SIZE);
        return 1;
    }
    fclose(f);
    for (uint32_t a = 0; a < IMAGE_SIZE; a += WIN) {
        int r = read_verified(a, buf);

        if (r) {
            printf("selftest: %s @0x%04x\n", r == 1 ? "UNSTABLE (window moved; keep panel untouched)" : "read FAILED", a);
            return 1;
        }
        if (memcmp(buf, img + a, WIN)) {
            printf("selftest: MISMATCH @0x%04x\n", a);
            for (int k = 0; k < WIN; k++)
                if (buf[k] != img[a + k]) {
                    printf("  first diff @0x%04x chip=%02x image=%02x\n", a + k, buf[k], img[a + k]);
                    break;
                }
            return 1;
        }
    }
    printf("selftest: PASS — window reads flash byte-exact vs %s; read mechanism verified\n", image);
    return 0;
}

static int
dump(uint32_t start, uint32_t end, const char *out)
{
    uint8_t buf[WIN];
    FILE *f;
    long f0, f1;

    if (start % WIN || end % WIN || start >= end || end > MAXADDR) {
        fprintf(stderr, "cstrom: bad range; need 64-aligned start<end<=0x10000\n");
        return 2;
    }
    f0 = frames();
    f = fopen(out, "wb");
    if (!f) {
        perror(out);
        return 1;
    }
    for (uint32_t a = start; a < end; a += WIN) {
        int r = read_verified(a, buf);

        if (r) {
            fprintf(stderr, "cstrom: @0x%04x %s; stopping\n",
                    a, r == 1 ? "UNSTABLE window (keep panel untouched, retry)" : "read FAILED (chip reset?)");
            fclose(f);
            return 1;
        }
        if (fwrite(buf, 1, WIN, f) != WIN) {
            perror("cstrom: write");
            fclose(f);
            return 1;
        }
    }
    fclose(f);
    f1 = frames();
    printf("dump: 0x%04x-0x%04x (%u bytes) -> %s\n", start, end, end - start, out);
    printf("dump: frame counter %ld -> %ld %s\n", f0, f1,
           (f0 >= 0 && f1 > f0) ? "(advanced; no reset during dump)"
                                : "(DID NOT ADVANCE — possible reset during dump; treat dump as SUSPECT)");
    printf("dump: run again and `cmp` the two files; accept only a byte-identical pair.\n");
    return (f0 >= 0 && f1 > f0) ? 0 : 1;
}

static void
probe(uint32_t addr)
{
    uint8_t buf[WIN];
    int r = read_verified(addr, buf);

    if (r) {
        printf("probe @0x%06x %s\n", addr, r == 1 ? "UNSTABLE (window moved)" : "FAILED (out of band / unmapped / reset?)");
        return;
    }
    printf("probe @0x%06x:", addr);
    for (int k = 0; k < WIN; k++) {
        if (k % 16 == 0)
            printf("\n  %06x:", addr + k);
        printf(" %02x", buf[k]);
    }
    printf("\n");
}

int
main(int argc, char **argv)
{
    if (access(DRIVER_LINK, F_OK) == 0) {
        fprintf(stderr, "cstrom: driver still bound, unbind first: "
                        "echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/unbind\n");
        return 2;
    }
    i2c = open(I2C_DEV, O_RDWR);
    if (i2c < 0) {
        perror("cstrom: " I2C_DEV);
        return 2;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);

    if (argc == 3 && !strcmp(argv[1], "selftest"))
        return selftest(argv[2]);
    if (argc >= 3 && !strcmp(argv[1], "probe")) {
        for (int i = 2; i < argc; i++)
            probe((uint32_t)strtoul(argv[i], NULL, 0));
        return 0;
    }
    if (argc == 5 && !strcmp(argv[1], "dump"))
        return dump((uint32_t)strtoul(argv[2], NULL, 0), (uint32_t)strtoul(argv[3], NULL, 0), argv[4]);

    fprintf(stderr,
            "usage: cstrom selftest <flashed-image>   # must PASS before trusting any dump\n"
            "       cstrom probe <addr> [addr...]      # 64-byte hexdump (verified) at absolute addr\n"
            "       cstrom dump <start> <end> <out>    # e.g. dump 0x8000 0xe000 rom.bin; run twice + cmp\n"
            "driver must be unbound; chip runs the trampoline image; window = reg 0xC000+addr/64;\n"
            "addresses must be 64-aligned and < 0x10000; keep the panel untouched during reads.\n");
    return 2;
}
