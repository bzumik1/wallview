#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <linux/fs.h>
#include <linux/loop.h>
#include <linux/watchdog.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <time.h>
#include <unistd.h>

#define SECTOR_SIZE 512
#define ALIGNMENT 4096
#define CHUNK_SIZE (1024 * 1024)
#define TEXT_SIZE 4096

#define RECORD_SIZE 512
#define RECORD_COPIES 2
#define RECORD_READ_ATTEMPTS 3
#define RECORD_RETRY_LIMIT_MS 1000
#define RECORD_REREADS 4
#define RECORD_REREAD_PAUSE_MS 500
#define RECORD_REREAD_LIMIT_MS 2000
#define RECORD_COPY_DISTANCE 4096
#define RECORD_MAGIC "WVAB"
#define RECORD_FORMAT 1
#define METADATA_WRITABLE 8192

#define REC_MAGIC 0
#define REC_FORMAT 4
#define REC_MINOR 6
#define REC_SEQUENCE 8
#define REC_PRIMARY 12
#define REC_FLAGS 13
#define REC_REPAIR 14
#define REC_SLOT_A 16
#define REC_SLOT_B 120
#define REC_GOLDEN_LENGTH 224
#define REC_GOLDEN_SHA 228
#define REC_CRC 508

#define SLOT_STATUS 0
#define SLOT_REASON 1
#define SLOT_VERSION 4
#define SLOT_VERSION_SIZE 24
#define SLOT_BOOT_LENGTH 28
#define SLOT_BOOT_SHA 32
#define SLOT_EXPECTED_LENGTH 64
#define SLOT_EXPECTED_SHA 72

#define FLAG_MANUAL_GOOD 0x01
#define FLAG_RETRY 0x02
#define FLAG_COPY_PENDING 0x04
#define FLAG_SWITCHED_BY_GOLDEN 0x08

#define TRIES_OFFSET (2046 * SECTOR_SIZE)
#define TRIES_PREFIX "WALLVIEW-TRIES="
#define TRIES_LIMIT 9999

#define BOOT_AREA (64 * 1024 * 1024)
#define BOOT_MAGIC "ANDROID!"
#define BOOT_PAGE_SIZE 2048
#define BOOT_KERNEL_SIZE 8
#define BOOT_RAMDISK_SIZE 16
#define BOOT_SECOND_SIZE 24
#define BOOT_PAGE_SIZE_FIELD 36
#define BOOT_CMDLINE 64
#define BOOT_CMDLINE_SIZE 512
#define BOOT_ID 576
#define BOOT_ID_SIZE 32

#define SLOT_ARGUMENT "rauc.slot="
#define SLOT_PREFIX_SIZE 12
#define TEST_ARGUMENT "wallview.test=1"
#define GOLDEN_ARGUMENT "wallview.slot=golden"
#define RESCUE_TRIES 90
#define REPAIR_LIMIT 3
#define LOCK_TIMEOUT_SECONDS 120
#define LOCK_POLL_NANOSECONDS 100000000L
#define MINIMUM_UPTIME_SECONDS 60
#define MAX_LOGGED_WRITES 1024
#define LOOP_DEVICE_MAJOR 7

#define SHA1_SIZE 20
#define SHA256_SIZE 32

#define GUARD_NAME "wallview-guard"
#define DEADMAN_ARGUMENT "wallview.deadman=1"
#define WATCHDOG_DEVICE "/dev/watchdog"
#define KMSG_DEVICE "/dev/kmsg"
#define KMSG_PRIORITY "<14>"
#define MODE_FILE "/run/wallview-guard.mode"
#define MODE_TEMPORARY "/run/wallview-guard.mode.tmp"
#define NANOSECONDS 1000000000LL
#define WATCHDOG_TIMEOUT_SECONDS 20
#define PING_INTERVAL_SECONDS 5
#define WATCHDOG_OPEN_SECONDS 30
#define SEARCH_SECONDS 60
#define REREAD_INTERVAL_SECONDS 30
#define TRIAL_DEADLINE_SECONDS 600
#define TEST_DEADLINE_SECONDS 900
#define GUARD_TEST_REBOOT_STATUS 100

enum { EXIT_REFUSED = 1, EXIT_USAGE = 2, EXIT_IO = 3 };
enum { NO_SLOT = -1, SLOT_A, SLOT_B, SLOTS };
enum { STATUS_EMPTY, STATUS_INSTALLING, STATUS_TRIAL, STATUS_GOOD, STATUS_BAD, STATUSES };
enum { REASON_NONE, REASON_INSTALL_INTERRUPTED, REASON_COPY_INTERRUPTED, REASON_TRIAL_FAILED, REASONS };
enum target { MISC, BACKUP, CACHE, SYSTEM, METADATA, STBACK, TARGETS };

#define TARGET_BIT(target) (1u << (target))

struct partition {
	const char *name;
	uint64_t start;
	uint64_t sectors;
	char sysname[256];
	char device[300];
	dev_t device_number;
	dev_t disk_number;
	int read_fd;
	int write_fd;
};

struct digest {
	uint32_t state[8];
	uint64_t length;
	uint8_t block[64];
	size_t used;
	int words;
	void (*compress)(uint32_t *state, const uint8_t *block);
};

struct state {
	uint8_t copies[RECORD_COPIES][RECORD_SIZE];
	int valid[RECORD_COPIES];
	int unknown_format[RECORD_COPIES];
	int read_errors[RECORD_COPIES];
	int winner;
	uint8_t record[RECORD_SIZE];
};

struct boot_image {
	uint8_t *data;
	uint64_t length;
	uint32_t sizes[3];
};

struct options {
	int admin;
	int manual;
	int manual_good;
	int unreadable_copy;
	int count;
	char **arguments;
};

struct logged_write {
	enum target target;
	uint64_t offset;
	uint64_t length;
};

static struct partition partitions[TARGETS] = {
	[MISC] = { .name = "misc", .start = 32768, .sectors = 8192 },
	[BACKUP] = { .name = "backup", .start = 335872, .sectors = 229376 },
	[CACHE] = { .name = "cache", .start = 573440, .sectors = 786432 },
	[SYSTEM] = { .name = "system", .start = 1359872, .sectors = 3145728 },
	[METADATA] = { .name = "metadata", .start = 4505600, .sectors = 32768 },
	[STBACK] = { .name = "stback", .start = 5883904, .sectors = 2097152 },
};

static const enum target slot_targets[SLOTS] = { STBACK, SYSTEM };
static const char slot_letters[SLOTS] = { 'A', 'B' };
static const char *const status_names[STATUSES] = { "empty", "installing", "trial", "good", "bad" };
static const char *const reason_names[REASONS] = { "none", "install-interrupted", "copy-interrupted", "trial-failed" };

static int dry_run;
static int test_mode;
static int deadman;
static int writes_started;
static int mirroring;
static int golden_writable;
static int booted_slot = NO_SLOT;
static int slot_argument;
static int golden_argument;
static int lock_fd = -1;
static long write_count;
static long cut_after_write;
static long corrupt_readback_of_write;
static long drop_write;
static struct logged_write logged_writes[MAX_LOGGED_WRITES];
static uint8_t *bounce;
static sigset_t previous_signals;
static char problem_text[512];

__attribute__((noreturn, format(printf, 1, 2))) static void fail(const char *format, ...)
{
	va_list arguments;

	fputs(mirroring ? "wallview-state: the second record copy was not refreshed: " : "wallview-state: ", stderr);
	va_start(arguments, format);
	vfprintf(stderr, format, arguments);
	va_end(arguments);
	fputc('\n', stderr);
	if (mirroring)
		exit(EXIT_SUCCESS);
	exit(writes_started ? EXIT_IO : EXIT_REFUSED);
}

__attribute__((format(printf, 1, 2))) static int problem(const char *format, ...)
{
	va_list arguments;

	va_start(arguments, format);
	vsnprintf(problem_text, sizeof(problem_text), format, arguments);
	va_end(arguments);
	return -1;
}

__attribute__((noreturn)) static void usage(void)
{
	fputs("usage: wallview-state [--dry-run] <command> [arguments]\n"
	      "  status | get-primary | get-state <A|B> | is-trial | tries\n"
	      "  expect <A|B> <version> <image length> <image sha256>\n"
	      "  set-state <A|B> bad|good [--manual]\n"
	      "  set-primary <A|B> [--manual-good] [--admin]\n"
	      "  reconcile | mark-good [--manual] | userspace-up | repair-record [<version>]\n"
	      "  manual-good on|off\n"
	      "  golden-decide [--unreadable-copy] | golden-repair [--unreadable-copy]\n"
	      "  write-golden <image file> <image sha256>\n"
	      "admin commands, with --admin:\n"
	      "  init | expect --admin <A|B> <version> <image length> <image sha256> | tries <n>\n"
	      "  slot-set <A|B> [status=<status>] [reason=<reason>] [version=<version>] [primary]\n"
	      "  slot-adopt <A|B> | golden-adopt | clear | repair-copy <0|1>\n",
	      stderr);
	exit(EXIT_USAGE);
}

static uint16_t get_u16(const uint8_t *bytes)
{
	return (uint16_t)(bytes[0] | bytes[1] << 8);
}

static uint32_t get_u32(const uint8_t *bytes)
{
	return (uint32_t)bytes[0] | (uint32_t)bytes[1] << 8 | (uint32_t)bytes[2] << 16 | (uint32_t)bytes[3] << 24;
}

static uint64_t get_u64(const uint8_t *bytes)
{
	return (uint64_t)get_u32(bytes) | (uint64_t)get_u32(bytes + 4) << 32;
}

static void put_u16(uint8_t *bytes, uint16_t value)
{
	bytes[0] = (uint8_t)value;
	bytes[1] = (uint8_t)(value >> 8);
}

static void put_u32(uint8_t *bytes, uint32_t value)
{
	for (int i = 0; i < 4; i++)
		bytes[i] = (uint8_t)(value >> (8 * i));
}

static void put_u64(uint8_t *bytes, uint64_t value)
{
	put_u32(bytes, (uint32_t)value);
	put_u32(bytes + 4, (uint32_t)(value >> 32));
}

static uint32_t get_be32(const uint8_t *bytes)
{
	return (uint32_t)bytes[0] << 24 | (uint32_t)bytes[1] << 16 | (uint32_t)bytes[2] << 8 | (uint32_t)bytes[3];
}

static void put_be32(uint8_t *bytes, uint32_t value)
{
	for (int i = 0; i < 4; i++)
		bytes[i] = (uint8_t)(value >> (24 - 8 * i));
}

static uint32_t rotate_left(uint32_t value, int count)
{
	return value << count | value >> (32 - count);
}

static uint32_t rotate_right(uint32_t value, int count)
{
	return value >> count | value << (32 - count);
}

static void sha1_compress(uint32_t *state, const uint8_t *block)
{
	uint32_t words[80];
	uint32_t a = state[0], b = state[1], c = state[2], d = state[3], e = state[4];

	for (int i = 0; i < 16; i++)
		words[i] = get_be32(block + 4 * i);
	for (int i = 16; i < 80; i++)
		words[i] = rotate_left(words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16], 1);
	for (int i = 0; i < 80; i++) {
		uint32_t mix, constant;

		if (i < 20) {
			mix = (b & c) | (~b & d);
			constant = 0x5a827999;
		} else if (i < 40) {
			mix = b ^ c ^ d;
			constant = 0x6ed9eba1;
		} else if (i < 60) {
			mix = (b & c) | (b & d) | (c & d);
			constant = 0x8f1bbcdc;
		} else {
			mix = b ^ c ^ d;
			constant = 0xca62c1d6;
		}
		uint32_t next = rotate_left(a, 5) + mix + e + constant + words[i];
		e = d;
		d = c;
		c = rotate_left(b, 30);
		b = a;
		a = next;
	}
	state[0] += a;
	state[1] += b;
	state[2] += c;
	state[3] += d;
	state[4] += e;
}

static const uint32_t sha256_constants[64] = {
	0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
	0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
	0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
	0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
	0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
	0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
	0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
	0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
};

static void sha256_compress(uint32_t *state, const uint8_t *block)
{
	uint32_t words[64];
	uint32_t v[8];

	for (int i = 0; i < 16; i++)
		words[i] = get_be32(block + 4 * i);
	for (int i = 16; i < 64; i++) {
		uint32_t s0 = rotate_right(words[i - 15], 7) ^ rotate_right(words[i - 15], 18) ^ (words[i - 15] >> 3);
		uint32_t s1 = rotate_right(words[i - 2], 17) ^ rotate_right(words[i - 2], 19) ^ (words[i - 2] >> 10);
		words[i] = words[i - 16] + s0 + words[i - 7] + s1;
	}
	memcpy(v, state, sizeof(v));
	for (int i = 0; i < 64; i++) {
		uint32_t s1 = rotate_right(v[4], 6) ^ rotate_right(v[4], 11) ^ rotate_right(v[4], 25);
		uint32_t choice = (v[4] & v[5]) ^ (~v[4] & v[6]);
		uint32_t first = v[7] + s1 + choice + sha256_constants[i] + words[i];
		uint32_t s0 = rotate_right(v[0], 2) ^ rotate_right(v[0], 13) ^ rotate_right(v[0], 22);
		uint32_t majority = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
		uint32_t second = s0 + majority;
		v[7] = v[6];
		v[6] = v[5];
		v[5] = v[4];
		v[4] = v[3] + first;
		v[3] = v[2];
		v[2] = v[1];
		v[1] = v[0];
		v[0] = first + second;
	}
	for (int i = 0; i < 8; i++)
		state[i] += v[i];
}

static void sha1_init(struct digest *digest)
{
	static const uint32_t initial[5] = { 0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0 };

	memset(digest, 0, sizeof(*digest));
	memcpy(digest->state, initial, sizeof(initial));
	digest->words = 5;
	digest->compress = sha1_compress;
}

static void sha256_init(struct digest *digest)
{
	static const uint32_t initial[8] = {
		0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
	};

	memset(digest, 0, sizeof(*digest));
	memcpy(digest->state, initial, sizeof(initial));
	digest->words = 8;
	digest->compress = sha256_compress;
}

static void digest_update(struct digest *digest, const void *data, size_t size)
{
	const uint8_t *bytes = data;

	digest->length += size;
	while (size > 0) {
		if (digest->used == 0 && size >= sizeof(digest->block)) {
			digest->compress(digest->state, bytes);
			bytes += sizeof(digest->block);
			size -= sizeof(digest->block);
			continue;
		}
		size_t take = sizeof(digest->block) - digest->used;
		if (take > size)
			take = size;
		memcpy(digest->block + digest->used, bytes, take);
		digest->used += take;
		bytes += take;
		size -= take;
		if (digest->used == sizeof(digest->block)) {
			digest->compress(digest->state, digest->block);
			digest->used = 0;
		}
	}
}

static void digest_final(struct digest *digest, uint8_t *out)
{
	uint64_t bits = digest->length * 8;
	uint8_t padding = 0x80;
	uint8_t zero = 0;
	uint8_t length[8];

	digest_update(digest, &padding, 1);
	while (digest->used != 56)
		digest_update(digest, &zero, 1);
	put_be32(length, (uint32_t)(bits >> 32));
	put_be32(length + 4, (uint32_t)bits);
	digest_update(digest, length, sizeof(length));
	for (int i = 0; i < digest->words; i++)
		put_be32(out + 4 * i, digest->state[i]);
}

static void sha256(const uint8_t *data, size_t size, uint8_t out[SHA256_SIZE])
{
	struct digest digest;

	sha256_init(&digest);
	digest_update(&digest, data, size);
	digest_final(&digest, out);
}

static uint32_t crc32_ieee(const uint8_t *data, size_t size)
{
	uint32_t crc = 0xffffffff;

	for (size_t i = 0; i < size; i++) {
		crc ^= data[i];
		for (int bit = 0; bit < 8; bit++)
			crc = (crc >> 1) ^ (0xedb88320u & (0u - (crc & 1u)));
	}
	return ~crc;
}

static void *allocate(size_t size)
{
	void *memory;

	if (posix_memalign(&memory, ALIGNMENT, size ? size : ALIGNMENT))
		fail("out of memory");
	return memory;
}

static uint64_t round_up(uint64_t value, uint64_t unit)
{
	return (value + unit - 1) / unit * unit;
}

static int read_text(const char *path, char *buffer, size_t size)
{
	int fd = open(path, O_RDONLY | O_CLOEXEC);
	size_t used = 0;

	if (fd < 0)
		return -1;
	while (used + 1 < size) {
		ssize_t count = read(fd, buffer + used, size - 1 - used);
		if (count < 0 && errno == EINTR)
			continue;
		if (count < 0) {
			close(fd);
			return -1;
		}
		if (count == 0)
			break;
		used += (size_t)count;
	}
	close(fd);
	buffer[used] = '\0';
	return 0;
}

static int read_number(const char *path, uint64_t *value)
{
	char text[64];
	char *end;

	if (read_text(path, text, sizeof(text)))
		return -1;
	errno = 0;
	*value = strtoull(text, &end, 10);
	if (errno || end == text || (*end != '\n' && *end != '\0'))
		return -1;
	return 0;
}

static int read_device_number(const char *path, dev_t *value)
{
	char text[64];
	unsigned int major_number, minor_number;

	if (read_text(path, text, sizeof(text)))
		return -1;
	if (sscanf(text, "%u:%u", &major_number, &minor_number) != 2) {
		errno = EINVAL;
		return -1;
	}
	*value = makedev(major_number, minor_number);
	return 0;
}

static uint64_t partition_bytes(enum target target)
{
	return partitions[target].sectors * SECTOR_SIZE;
}

static const char *text_after(const char *text, const char *key)
{
	size_t length = strlen(key);

	for (const char *line = text; line && *line; line = strchr(line, '\n') ? strchr(line, '\n') + 1 : NULL)
		if (!strncmp(line, key, length))
			return line + length;
	return NULL;
}

static void copy_line(char *out, size_t size, const char *value)
{
	size_t length = strcspn(value, "\n");

	if (length >= size)
		length = size - 1;
	memcpy(out, value, length);
	out[length] = '\0';
}

static int try_discover_partitions(void)
{
	DIR *directory = opendir("/sys/class/block");
	int counts[TARGETS] = { 0 };
	unsigned int majors[TARGETS] = { 0 }, minors[TARGETS] = { 0 };
	struct dirent *entry;
	int result = 0;

	if (!directory)
		return problem("cannot list /sys/class/block: %s", strerror(errno));
	while (!result && (entry = readdir(directory))) {
		char path[512], uevent[TEXT_SIZE], name[256];
		const char *value;

		if (entry->d_name[0] == '.')
			continue;
		snprintf(path, sizeof(path), "/sys/class/block/%s/uevent", entry->d_name);
		if (read_text(path, uevent, sizeof(uevent))) {
			if (errno != ENOENT && errno != ENODEV)
				result = problem("cannot read %s: %s", path, strerror(errno));
			continue;
		}
		value = text_after(uevent, "PARTNAME=");
		if (!value)
			continue;
		copy_line(name, sizeof(name), value);
		for (int target = 0; target < TARGETS; target++) {
			struct partition *partition = &partitions[target];
			const char *major_text = text_after(uevent, "MAJOR=");
			const char *minor_text = text_after(uevent, "MINOR=");
			const char *devname = text_after(uevent, "DEVNAME=");

			if (strcmp(name, partition->name))
				continue;
			if (++counts[target] > 1)
				continue;
			if (!major_text || !minor_text || !devname) {
				result = problem("%s has no device name or number", path);
				break;
			}
			majors[target] = (unsigned int)strtoul(major_text, NULL, 10);
			minors[target] = (unsigned int)strtoul(minor_text, NULL, 10);
			snprintf(partition->sysname, sizeof(partition->sysname), "%s", entry->d_name);
			copy_line(name, sizeof(name), devname);
			snprintf(partition->device, sizeof(partition->device), "/dev/%s", name);
			break;
		}
	}
	closedir(directory);
	if (result)
		return result;

	for (int target = 0; target < TARGETS; target++) {
		struct partition *partition = &partitions[target];
		char path[512];
		uint64_t start, sectors;
		struct stat status;

		if (counts[target] != 1)
			return problem("partition %s found %d times, expected exactly once", partition->name, counts[target]);
		snprintf(path, sizeof(path), "/sys/class/block/%s/start", partition->sysname);
		if (read_number(path, &start))
			return problem("cannot read %s", path);
		snprintf(path, sizeof(path), "/sys/class/block/%s/size", partition->sysname);
		if (read_number(path, &sectors))
			return problem("cannot read %s", path);
		if (start != partition->start || sectors != partition->sectors)
			return problem("partition %s (%s) starts at sector %" PRIu64 " with %" PRIu64 " sectors, expected %" PRIu64 " with %" PRIu64,
				       partition->name, partition->sysname, start, sectors, partition->start, partition->sectors);
		snprintf(path, sizeof(path), "/sys/class/block/%s/../dev", partition->sysname);
		if (read_device_number(path, &partition->disk_number))
			return problem("cannot read the disk of partition %s from %s", partition->name, path);
		partition->device_number = makedev(majors[target], minors[target]);
		if (stat(partition->device, &status))
			return problem("cannot find %s for partition %s: %s", partition->device, partition->name, strerror(errno));
		if (!S_ISBLK(status.st_mode) || status.st_rdev != partition->device_number)
			return problem("%s is not the block device %u:%u of partition %s", partition->device, majors[target], minors[target],
				       partition->name);
	}
	for (int target = 0; target < TARGETS; target++)
		if (partitions[target].disk_number != partitions[MISC].disk_number)
			return problem("partition %s is not on the disk of partition %s", partitions[target].name, partitions[MISC].name);
	return 0;
}

static void discover_partitions(void)
{
	if (try_discover_partitions())
		fail("%s", problem_text);
}

static int write_allowed(enum target target, uint64_t offset, uint64_t length)
{
	switch (target) {
	case METADATA:
		return length <= METADATA_WRITABLE && offset <= METADATA_WRITABLE - length;
	case MISC:
		return offset == TRIES_OFFSET && length == SECTOR_SIZE;
	case CACHE:
		return length <= BOOT_AREA && offset <= BOOT_AREA - length;
	case BACKUP:
		return golden_writable && length <= BOOT_AREA && offset <= BOOT_AREA - length;
	default:
		return 0;
	}
}

static void writable_range(enum target target, uint64_t *offset, uint64_t *length)
{
	switch (target) {
	case METADATA:
		*offset = 0;
		*length = METADATA_WRITABLE;
		break;
	case MISC:
		*offset = TRIES_OFFSET;
		*length = SECTOR_SIZE;
		break;
	case CACHE:
	case BACKUP:
		*offset = 0;
		*length = BOOT_AREA;
		break;
	default:
		*offset = 0;
		*length = 0;
		break;
	}
}

static void check_mounts(unsigned int targets)
{
	FILE *mounts = fopen("/proc/self/mountinfo", "re");
	char *line = NULL;
	size_t capacity = 0;

	if (!mounts)
		fail("cannot read /proc/self/mountinfo: %s", strerror(errno));
	while (getline(&line, &capacity, mounts) > 0) {
		unsigned int major_number, minor_number;
		const char *separator = strstr(line, " - ");
		char *source = malloc(strlen(line) + 1);
		struct stat status;
		dev_t source_device = 0;

		if (!source)
			fail("out of memory");
		if (sscanf(line, "%*s %*s %u:%u", &major_number, &minor_number) != 2)
			fail("cannot parse /proc/self/mountinfo");
		if (separator && sscanf(separator + 3, "%*s %s", source) == 1 && source[0] == '/' &&
		    !stat(source, &status) && S_ISBLK(status.st_mode))
			source_device = status.st_rdev;
		for (int target = 0; target < TARGETS; target++) {
			dev_t device = partitions[target].device_number;

			if (!(targets & TARGET_BIT(target)))
				continue;
			if (makedev(major_number, minor_number) == device || source_device == device)
				fail("partition %s (%s) is mounted", partitions[target].name, partitions[target].device);
		}
		free(source);
	}
	free(line);
	fclose(mounts);
}

static void check_holders(unsigned int targets)
{
	for (int target = 0; target < TARGETS; target++) {
		char path[512];
		DIR *directory;
		struct dirent *entry;

		if (!(targets & TARGET_BIT(target)))
			continue;
		snprintf(path, sizeof(path), "/sys/class/block/%s/holders", partitions[target].sysname);
		directory = opendir(path);
		if (!directory)
			fail("cannot list %s: %s", path, strerror(errno));
		while ((entry = readdir(directory)))
			if (entry->d_name[0] != '.')
				fail("partition %s (%s) is held by %s", partitions[target].name, partitions[target].device, entry->d_name);
		closedir(directory);
	}
}

static void check_loop(const char *name, dev_t device, unsigned int targets)
{
	struct loop_info64 info;
	struct stat status;
	char node[300], sys[128], file[192];
	unsigned int major_number, minor_number;
	uint64_t start = 0, sectors, begin, length, partition_flag;
	dev_t disk;
	int fd, result, error;

	snprintf(node, sizeof(node), "/dev/%s", name);
	fd = open(node, O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		fail("configured loop device %s has no usable node %s: %s", name, node, strerror(errno));
	if (fstat(fd, &status) || !S_ISBLK(status.st_mode) || status.st_rdev != device)
		fail("configured loop device %s has no usable node %s", name, node);
	memset(&info, 0, sizeof(info));
	result = ioctl(fd, LOOP_GET_STATUS64, &info);
	error = errno;
	close(fd);
	if (result) {
		if (error == ENXIO)
			return;
		fail("cannot query loop device %s: %s", node, strerror(error));
	}
	if (info.lo_rdevice == 0)
		return;
	major_number = major((dev_t)info.lo_rdevice);
	minor_number = minor((dev_t)info.lo_rdevice);
	snprintf(sys, sizeof(sys), "/sys/dev/block/%u:%u", major_number, minor_number);
	disk = makedev(major_number, minor_number);
	snprintf(file, sizeof(file), "%s/partition", sys);
	if (!read_number(file, &partition_flag)) {
		snprintf(file, sizeof(file), "%s/start", sys);
		if (read_number(file, &start))
			fail("cannot read %s for loop device %s", file, node);
		snprintf(file, sizeof(file), "%s/../dev", sys);
		if (read_device_number(file, &disk))
			fail("cannot read %s for loop device %s", file, node);
	}
	snprintf(file, sizeof(file), "%s/size", sys);
	if (read_number(file, &sectors))
		fail("cannot read %s for loop device %s", file, node);
	begin = start * SECTOR_SIZE + info.lo_offset;
	if (info.lo_sizelimit)
		length = info.lo_sizelimit;
	else
		length = sectors * SECTOR_SIZE > info.lo_offset ? sectors * SECTOR_SIZE - info.lo_offset : 0;
	for (int target = 0; target < TARGETS; target++) {
		uint64_t offset, size, target_begin;

		if (!(targets & TARGET_BIT(target)) || disk != partitions[target].disk_number)
			continue;
		writable_range(target, &offset, &size);
		target_begin = partitions[target].start * SECTOR_SIZE + offset;
		if (begin < target_begin + size && target_begin < begin + length)
			fail("loop device %s (on %u:%u, offset %" PRIu64 ", %" PRIu64 " bytes) overlaps the writable range of partition %s",
			     node, major_number, minor_number, (uint64_t)info.lo_offset, length, partitions[target].name);
	}
}

static void check_loops(unsigned int targets)
{
	DIR *directory = opendir("/sys/block");
	struct dirent *entry;

	if (!directory)
		fail("cannot list /sys/block: %s", strerror(errno));
	while ((entry = readdir(directory))) {
		char path[512];
		dev_t device;

		if (strncmp(entry->d_name, "loop", 4))
			continue;
		snprintf(path, sizeof(path), "/sys/block/%s/dev", entry->d_name);
		if (read_device_number(path, &device)) {
			if (errno == ENOENT || errno == ENODEV)
				continue;
			fail("cannot read %s: %s", path, strerror(errno));
		}
		snprintf(path, sizeof(path), "/sys/block/%s/loop/backing_file", entry->d_name);
		if (access(path, F_OK)) {
			if (errno == ENOENT || errno == ENODEV)
				continue;
			fail("cannot check %s: %s", path, strerror(errno));
		}
		check_loop(entry->d_name, device, targets);
	}
	closedir(directory);
}

static int try_check_opened(int fd, enum target target)
{
	struct partition *partition = &partitions[target];
	struct stat status;
	uint64_t size;

	if (fstat(fd, &status) || !S_ISBLK(status.st_mode) || status.st_rdev != partition->device_number)
		return problem("%s is not the block device of partition %s", partition->device, partition->name);
	if (ioctl(fd, BLKGETSIZE64, &size) || size != partition_bytes(target))
		return problem("%s does not have the size of partition %s", partition->device, partition->name);
	return 0;
}

static void check_opened(int fd, enum target target)
{
	if (try_check_opened(fd, target))
		fail("%s", problem_text);
}

static void lock_metadata(void)
{
	struct timespec start, now;

	lock_fd = open(partitions[METADATA].device, O_RDONLY | O_CLOEXEC);
	if (lock_fd < 0)
		fail("cannot open %s for the lock: %s", partitions[METADATA].device, strerror(errno));
	check_opened(lock_fd, METADATA);
	clock_gettime(CLOCK_MONOTONIC, &start);
	while (flock(lock_fd, LOCK_EX | LOCK_NB)) {
		struct timespec pause = { 0, LOCK_POLL_NANOSECONDS };

		if (errno == EINTR)
			continue;
		if (errno != EWOULDBLOCK)
			fail("cannot lock %s: %s", partitions[METADATA].device, strerror(errno));
		clock_gettime(CLOCK_MONOTONIC, &now);
		if ((now.tv_sec - start.tv_sec) * 1000000000LL + (now.tv_nsec - start.tv_nsec) >= LOCK_TIMEOUT_SECONDS * 1000000000LL)
			fail("another writer held the lock on %s for %d s", partitions[METADATA].device, LOCK_TIMEOUT_SECONDS);
		nanosleep(&pause, NULL);
	}
}

static void parse_cmdline(char *cmdline)
{
	char *save = NULL;
	int slot_seen = 0;

	for (char *token = strtok_r(cmdline, " \t\n", &save); token; token = strtok_r(NULL, " \t\n", &save)) {
		if (!strcmp(token, TEST_ARGUMENT))
			test_mode = 1;
		if (!strcmp(token, DEADMAN_ARGUMENT))
			deadman = 1;
		if (!strcmp(token, GOLDEN_ARGUMENT))
			golden_argument = 1;
		if (slot_seen || strncmp(token, SLOT_ARGUMENT, strlen(SLOT_ARGUMENT)))
			continue;
		slot_seen = 1;
		slot_argument = 1;
		if (!strcmp(token + strlen(SLOT_ARGUMENT), "A"))
			booted_slot = SLOT_A;
		else if (!strcmp(token + strlen(SLOT_ARGUMENT), "B"))
			booted_slot = SLOT_B;
	}
}

static void read_cmdline(void)
{
	char cmdline[TEXT_SIZE * 2];

	if (read_text("/proc/cmdline", cmdline, sizeof(cmdline)))
		fail("cannot read /proc/cmdline: %s", strerror(errno));
	parse_cmdline(cmdline);
}

static long environment_number(const char *name)
{
	const char *text = getenv(name);
	char *end;
	long value;

	if (!text)
		return 0;
	value = strtol(text, &end, 10);
	return end != text && *end == '\0' && value > 0 ? value : 0;
}

static void load_test_hooks(void)
{
	if (major(partitions[METADATA].disk_number) != LOOP_DEVICE_MAJOR)
		return;
	drop_write = environment_number("WALLVIEW_STATE_TEST_DROP_WRITE");
	cut_after_write = environment_number("WALLVIEW_STATE_TEST_CUT_AFTER_WRITE");
	corrupt_readback_of_write = environment_number("WALLVIEW_STATE_TEST_CORRUPT_READBACK");
}

static void prepare(int writes, unsigned int targets)
{
	read_cmdline();
	if (test_mode)
		dry_run = 1;
	discover_partitions();
	load_test_hooks();
	if (!writes)
		return;
	if (test_mode)
		printf("dry-run: %s is on the kernel command line, nothing is written\n", TEST_ARGUMENT);
	lock_metadata();
	check_mounts(targets);
	check_holders(targets);
	check_loops(targets);
}

static int open_partition(enum target target, int writable)
{
	struct partition *partition = &partitions[target];
	int *fd = writable ? &partition->write_fd : &partition->read_fd;

	if (*fd < 0) {
		int flags = O_CLOEXEC | O_DIRECT | (writable ? O_RDWR | O_DSYNC : O_RDONLY);

		*fd = open(partition->device, flags);
		if (*fd < 0)
			fail("cannot open %s (%s): %s", partition->device, partition->name, strerror(errno));
		check_opened(*fd, target);
	}
	return *fd;
}

static int read_at(int fd, enum target target, uint64_t offset, void *buffer, uint64_t length)
{
	uint64_t done = 0;

	if (offset % SECTOR_SIZE || length % SECTOR_SIZE || length > partition_bytes(target) ||
	    offset > partition_bytes(target) - length) {
		errno = EINVAL;
		return -1;
	}
	while (done < length) {
		ssize_t count = pread(fd, (uint8_t *)buffer + done, length - done, (off_t)(offset + done));
		if (count < 0 && errno == EINTR)
			continue;
		if (count <= 0) {
			if (count == 0)
				errno = EIO;
			return -1;
		}
		done += (uint64_t)count;
	}
	return 0;
}

static int try_read(enum target target, uint64_t offset, void *buffer, uint64_t length)
{
	return read_at(open_partition(target, 0), target, offset, buffer, length);
}

static uint8_t *read_region(enum target target, uint64_t offset, uint64_t length)
{
	uint8_t *buffer = allocate(length);

	if (try_read(target, offset, buffer, length))
		fail("cannot read %s at offset %" PRIu64 " length %" PRIu64 ": %s", partitions[target].name, offset, length, strerror(errno));
	return buffer;
}

static void log_write(enum target target, uint64_t offset, uint64_t length)
{
	if (write_count < MAX_LOGGED_WRITES)
		logged_writes[write_count] = (struct logged_write){ target, offset, length };
	write_count++;
	if (cut_after_write && write_count == cut_after_write)
		kill(getpid(), SIGKILL);
}

static void write_partition(enum target target, uint64_t offset, const uint8_t *data, uint64_t length)
{
	struct partition *partition = &partitions[target];
	uint64_t done = 0;
	int fd;

	if (offset % SECTOR_SIZE || length % SECTOR_SIZE || length == 0 || !write_allowed(target, offset, length))
		fail("a write of %s at offset %" PRIu64 " length %" PRIu64 " is outside the allowed range", partition->name, offset, length);
	if (dry_run) {
		printf("dry-run: write %s %s offset %" PRIu64 " length %" PRIu64 "\n", partition->name, partition->device, offset, length);
		return;
	}
	fd = open_partition(target, 1);
	if (!bounce)
		bounce = allocate(CHUNK_SIZE);
	writes_started = 1;
	while (done < length) {
		uint64_t size = length - done < CHUNK_SIZE ? length - done : CHUNK_SIZE;
		uint64_t written = write_count + 1 == drop_write ? size : 0;

		memcpy(bounce, data + done, size);
		while (written < size) {
			ssize_t count = pwrite(fd, bounce + written, size - written, (off_t)(offset + done + written));
			if (count < 0 && errno == EINTR)
				continue;
			if (count <= 0)
				fail("write of %s at offset %" PRIu64 " failed: %s", partition->name, offset + done + written,
				     count == 0 ? "no progress" : strerror(errno));
			written += (uint64_t)count;
		}
		log_write(target, offset + done, size);
		done += size;
	}
}

static void sync_partition(enum target target)
{
	if (dry_run)
		return;
	if (fsync(open_partition(target, 1)))
		fail("fsync of %s failed: %s", partitions[target].name, strerror(errno));
}

static uint8_t *read_back(enum target target, uint64_t offset, uint64_t length)
{
	uint8_t *buffer = read_region(target, offset, length);

	for (long number = 0; number < write_count && number < MAX_LOGGED_WRITES; number++) {
		struct logged_write *logged = &logged_writes[number];

		if (number + 1 == corrupt_readback_of_write && logged->target == target &&
		    logged->offset >= offset && logged->offset < offset + length)
			buffer[logged->offset - offset] ^= 0xff;
	}
	return buffer;
}

static void verify_partition(enum target target, uint64_t offset, const uint8_t *expected, uint64_t length)
{
	uint8_t *actual;

	if (dry_run)
		return;
	actual = read_back(target, offset, length);
	if (memcmp(actual, expected, length))
		fail("read back of %s at offset %" PRIu64 " length %" PRIu64 " differs from what was written",
		     partitions[target].name, offset, length);
	free(actual);
}

static int record_valid(const uint8_t *record)
{
	return !memcmp(record + REC_MAGIC, RECORD_MAGIC, 4) && crc32_ieee(record, REC_CRC) == get_u32(record + REC_CRC);
}

static int newer_sequence(uint32_t candidate, uint32_t current)
{
	return (int32_t)(candidate - current) > 0;
}

static int64_t monotonic_ms(void)
{
	struct timespec now;

	clock_gettime(CLOCK_MONOTONIC, &now);
	return (int64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static int read_state(int fd, struct state *state)
{
	static uint8_t buffer[RECORD_SIZE] __attribute__((aligned(ALIGNMENT)));
	int readable = 0;

	state->winner = -1;
	for (int copy = 0; copy < RECORD_COPIES; copy++) {
		int64_t started = monotonic_ms();

		for (int attempt = 0; attempt < RECORD_READ_ATTEMPTS; attempt++) {
			if (attempt && monotonic_ms() - started >= RECORD_RETRY_LIMIT_MS)
				break;
			if (!read_at(fd, METADATA, (uint64_t)copy * RECORD_COPY_DISTANCE, buffer, RECORD_SIZE)) {
				state->read_errors[copy] = 0;
				readable++;
				break;
			}
			state->read_errors[copy] = errno;
		}
		if (state->read_errors[copy])
			memset(buffer, 0, RECORD_SIZE);
		memcpy(state->copies[copy], buffer, RECORD_SIZE);
		state->valid[copy] = record_valid(state->copies[copy]) && get_u16(state->copies[copy] + REC_FORMAT) == RECORD_FORMAT;
		state->unknown_format[copy] = record_valid(state->copies[copy]) && !state->valid[copy];
		if (state->valid[copy] && (state->winner < 0 ||
		    newer_sequence(get_u32(state->copies[copy] + REC_SEQUENCE), get_u32(state->copies[state->winner] + REC_SEQUENCE))))
			state->winner = copy;
	}
	if (state->winner >= 0)
		memcpy(state->record, state->copies[state->winner], RECORD_SIZE);
	else
		memset(state->record, 0, RECORD_SIZE);
	return readable;
}

static void load_state(struct state *state)
{
	read_state(open_partition(METADATA, 0), state);
	for (int copy = 0; copy < RECORD_COPIES; copy++)
		if (state->read_errors[copy])
			fprintf(stderr, "wallview-state: record copy %d cannot be read: %s\n", copy, strerror(state->read_errors[copy]));
}

static void load_known_state(struct state *state)
{
	load_state(state);
	for (int copy = 0; copy < RECORD_COPIES; copy++)
		if (state->unknown_format[copy])
			fail("record copy %d has an unknown format, refusing to write", copy);
}

static void load_writable_state(struct state *state)
{
	load_known_state(state);
	for (int copy = 0; copy < RECORD_COPIES; copy++)
		if (state->read_errors[copy])
			fail("refusing to write without reading both record copies");
}

static int unreadable_copies(const struct state *state)
{
	int count = 0;

	for (int copy = 0; copy < RECORD_COPIES; copy++)
		count += state->read_errors[copy] != 0;
	return count;
}

static void load_state_with_rereads(struct state *state)
{
	const struct timespec pause = { .tv_nsec = RECORD_REREAD_PAUSE_MS * 1000000L };
	int64_t started = monotonic_ms();

	load_known_state(state);
	for (int reread = 0; reread < RECORD_REREADS && unreadable_copies(state) == 1; reread++) {
		if (monotonic_ms() - started >= RECORD_REREAD_LIMIT_MS)
			break;
		nanosleep(&pause, NULL);
		load_known_state(state);
	}
	if (unreadable_copies(state) == RECORD_COPIES)
		fail("refusing to write without reading a record copy");
}

static void require_valid(const struct state *state)
{
	if (state->winner < 0)
		fail("no valid state record in %s", partitions[METADATA].device);
}

static void fresh_record(struct state *state)
{
	memset(state->record, 0, RECORD_SIZE);
	memcpy(state->record + REC_MAGIC, RECORD_MAGIC, 4);
	put_u16(state->record + REC_FORMAT, RECORD_FORMAT);
}

static void store_record(struct state *state)
{
	int copy = state->winner < 0 ? 0 : 1 - state->winner;
	uint32_t sequence = state->winner < 0 ? 1 : get_u32(state->copies[state->winner] + REC_SEQUENCE) + 1;
	uint64_t offset = (uint64_t)copy * RECORD_COPY_DISTANCE;

	put_u32(state->record + REC_SEQUENCE, sequence);
	put_u32(state->record + REC_CRC, crc32_ieee(state->record, REC_CRC));
	write_partition(METADATA, offset, state->record, RECORD_SIZE);
	verify_partition(METADATA, offset, state->record, RECORD_SIZE);
	memcpy(state->copies[copy], state->record, RECORD_SIZE);
	state->valid[copy] = 1;
	state->unknown_format[copy] = 0;
	state->winner = copy;
}

static int same_content(const uint8_t *first, const uint8_t *second)
{
	return !memcmp(first, second, REC_SEQUENCE) &&
	       !memcmp(first + REC_PRIMARY, second + REC_PRIMARY, REC_CRC - REC_PRIMARY);
}

static void store_record_if_changed(struct state *state)
{
	if (!same_content(state->record, state->copies[state->winner]))
		store_record(state);
}

static void mirror_record(struct state *state)
{
	int other = 1 - state->winner;

	if (unreadable_copies(state) || state->unknown_format[0] || state->unknown_format[1])
		return;
	if (state->valid[other] && same_content(state->record, state->copies[other]))
		return;
	mirroring = 1;
	store_record(state);
	mirroring = 0;
}

static uint8_t *slot_field(struct state *state, int slot)
{
	return state->record + (slot == SLOT_A ? REC_SLOT_A : REC_SLOT_B);
}

static int record_primary(const struct state *state)
{
	switch (state->record[REC_PRIMARY]) {
	case 1:
		return SLOT_A;
	case 2:
		return SLOT_B;
	default:
		return NO_SLOT;
	}
}

static void set_primary_field(struct state *state, int slot)
{
	state->record[REC_PRIMARY] = slot == NO_SLOT ? 0 : (uint8_t)(slot + 1);
}

static int booted_status(struct state *state)
{
	if (state->winner < 0 || booted_slot == NO_SLOT)
		return -1;
	return slot_field(state, booted_slot)[SLOT_STATUS];
}

static int read_tries(void)
{
	uint8_t *sector = read_region(MISC, TRIES_OFFSET, SECTOR_SIZE);
	char text[SECTOR_SIZE + 1];
	size_t length = 0, prefix = strlen(TRIES_PREFIX), digits;
	int value = 0;

	for (int i = 0; i < SECTOR_SIZE; i++)
		if (sector[i])
			text[length++] = (char)sector[i];
	text[length] = '\0';
	free(sector);
	if (strncmp(text, TRIES_PREFIX, prefix))
		return 0;
	digits = length - prefix;
	if (digits < 1 || digits > 4 || (digits > 1 && text[prefix] == '0'))
		return 0;
	for (size_t i = prefix; i < length; i++) {
		if (text[i] < '0' || text[i] > '9')
			return 0;
		value = value * 10 + (text[i] - '0');
	}
	return value;
}

static void write_tries(int value)
{
	uint8_t *sector = allocate(SECTOR_SIZE);

	memset(sector, 0, SECTOR_SIZE);
	snprintf((char *)sector, SECTOR_SIZE, "%s%d", TRIES_PREFIX, value);
	write_partition(MISC, TRIES_OFFSET, sector, SECTOR_SIZE);
	verify_partition(MISC, TRIES_OFFSET, sector, SECTOR_SIZE);
	free(sector);
}

static uint64_t boot_pages(uint32_t size)
{
	return ((uint64_t)size + BOOT_PAGE_SIZE - 1) / BOOT_PAGE_SIZE;
}

static const char *parse_boot_header(const uint8_t *header, struct boot_image *image)
{
	if (memcmp(header, BOOT_MAGIC, strlen(BOOT_MAGIC)))
		return "no boot image magic";
	if (get_u32(header + BOOT_PAGE_SIZE_FIELD) != BOOT_PAGE_SIZE)
		return "the page size is not 2048";
	if (get_u32(header + BOOT_KERNEL_SIZE) == 0)
		return "the kernel size is 0";
	image->sizes[0] = get_u32(header + BOOT_KERNEL_SIZE);
	image->sizes[1] = get_u32(header + BOOT_RAMDISK_SIZE);
	image->sizes[2] = get_u32(header + BOOT_SECOND_SIZE);
	image->length = BOOT_PAGE_SIZE * (1 + boot_pages(image->sizes[0]) + boot_pages(image->sizes[1]) + boot_pages(image->sizes[2]));
	if (image->length > BOOT_AREA)
		return "the boot image is larger than 64 MiB";
	return NULL;
}

static void boot_id(const uint8_t *data, const struct boot_image *image, uint8_t id[BOOT_ID_SIZE])
{
	struct digest digest;
	uint64_t offset = BOOT_PAGE_SIZE;

	sha1_init(&digest);
	for (int part = 0; part < 3; part++) {
		uint8_t size[4];

		put_u32(size, image->sizes[part]);
		digest_update(&digest, data + offset, image->sizes[part]);
		digest_update(&digest, size, sizeof(size));
		offset += boot_pages(image->sizes[part]) * BOOT_PAGE_SIZE;
	}
	memset(id, 0, BOOT_ID_SIZE);
	digest_final(&digest, id);
}

static const char *check_boot_id(const struct boot_image *image)
{
	uint8_t id[BOOT_ID_SIZE];

	boot_id(image->data, image, id);
	return memcmp(id, image->data + BOOT_ID, BOOT_ID_SIZE) ? "the header id does not match the content" : NULL;
}

static const char *load_boot_image(enum target target, struct boot_image *image)
{
	uint8_t *header = allocate(BOOT_PAGE_SIZE);
	struct boot_image check;
	const char *problem;

	image->data = NULL;
	if (try_read(target, 0, header, BOOT_PAGE_SIZE)) {
		free(header);
		return "the boot image cannot be read";
	}
	problem = parse_boot_header(header, image);
	free(header);
	if (problem)
		return problem;
	image->data = allocate(image->length);
	if (try_read(target, 0, image->data, image->length))
		return "the boot image cannot be read";
	problem = parse_boot_header(image->data, &check);
	if (problem)
		return problem;
	if (check.length != image->length)
		return "the boot image header changed while it was read";
	return check_boot_id(image);
}

static const char *slot_cmdline_problem(const uint8_t *data, size_t *cmdline_length)
{
	const uint8_t *field = data + BOOT_CMDLINE;
	size_t length = strnlen((const char *)field, BOOT_CMDLINE_SIZE);

	if (length == BOOT_CMDLINE_SIZE)
		return "the command line is not NUL-terminated";
	for (size_t i = length; i < BOOT_CMDLINE_SIZE; i++)
		if (field[i])
			return "the command line field has bytes after its terminating NUL";
	if (memmem(field, length, SLOT_ARGUMENT, strlen(SLOT_ARGUMENT)))
		return "the command line already contains rauc.slot=";
	if (SLOT_PREFIX_SIZE + length > BOOT_CMDLINE_SIZE - 1)
		return "the command line with rauc.slot= does not fit 511 bytes";
	*cmdline_length = length;
	return NULL;
}

static void slot_prefix(char prefix[SLOT_PREFIX_SIZE + 1], int slot)
{
	snprintf(prefix, SLOT_PREFIX_SIZE + 1, "%s%c ", SLOT_ARGUMENT, slot_letters[slot]);
}

static void patch_cmdline(uint8_t *data, int slot, size_t length)
{
	uint8_t *field = data + BOOT_CMDLINE;
	char prefix[SLOT_PREFIX_SIZE + 1];

	slot_prefix(prefix, slot);
	memmove(field + SLOT_PREFIX_SIZE, field, length);
	memcpy(field, prefix, SLOT_PREFIX_SIZE);
	memset(field + SLOT_PREFIX_SIZE + length, 0, BOOT_CMDLINE_SIZE - SLOT_PREFIX_SIZE - length);
}

static const char *unpatch_cmdline(uint8_t *data, int slot)
{
	uint8_t *field = data + BOOT_CMDLINE;
	size_t length = strnlen((const char *)field, BOOT_CMDLINE_SIZE);
	char prefix[SLOT_PREFIX_SIZE + 1];

	slot_prefix(prefix, slot);
	if (length == BOOT_CMDLINE_SIZE)
		return "the boot copy's command line is not NUL-terminated";
	for (size_t i = length; i < BOOT_CMDLINE_SIZE; i++)
		if (field[i])
			return "the boot copy's command line field has bytes after its terminating NUL";
	if (length < SLOT_PREFIX_SIZE || memcmp(field, prefix, SLOT_PREFIX_SIZE))
		return "the boot copy does not start its command line with the booted slot's rauc.slot=";
	memmove(field, field + SLOT_PREFIX_SIZE, length - SLOT_PREFIX_SIZE);
	memset(field + length - SLOT_PREFIX_SIZE, 0, BOOT_CMDLINE_SIZE - (length - SLOT_PREFIX_SIZE));
	return NULL;
}

static int inspect_boot_copy(int *has_magic)
{
	uint8_t *header = read_region(CACHE, 0, 2 * SECTOR_SIZE);
	char cmdline[BOOT_CMDLINE_SIZE + 1];
	size_t length = 0;
	int slot = NO_SLOT;

	*has_magic = !memcmp(header, BOOT_MAGIC, strlen(BOOT_MAGIC)) && get_u32(header + BOOT_PAGE_SIZE_FIELD) == BOOT_PAGE_SIZE;
	if (*has_magic) {
		char *save = NULL;

		for (int i = 0; i < BOOT_CMDLINE_SIZE; i++)
			if (header[BOOT_CMDLINE + i])
				cmdline[length++] = (char)header[BOOT_CMDLINE + i];
		cmdline[length] = '\0';
		for (char *token = strtok_r(cmdline, " \t\n", &save); token; token = strtok_r(NULL, " \t\n", &save)) {
			if (strncmp(token, SLOT_ARGUMENT, strlen(SLOT_ARGUMENT)))
				continue;
			if (!strcmp(token + strlen(SLOT_ARGUMENT), "A"))
				slot = SLOT_A;
			else if (!strcmp(token + strlen(SLOT_ARGUMENT), "B"))
				slot = SLOT_B;
			break;
		}
	}
	free(header);
	return slot;
}

static int boot_copy_slot(void)
{
	int has_magic;

	return inspect_boot_copy(&has_magic);
}

static void require_uptime(const char *command)
{
	struct timespec now;

	clock_gettime(CLOCK_BOOTTIME, &now);
	if (now.tv_sec < MINIMUM_UPTIME_SECONDS)
		fail("%s is refused before %d s of uptime (now %lld s)", command, MINIMUM_UPTIME_SECONDS, (long long)now.tv_sec);
}

static void require_booted(const char *command)
{
	if (booted_slot == NO_SLOT)
		fail("%s needs a booted slot (rauc.slot= on the kernel command line)", command);
}

static int parse_slot(const char *text)
{
	if (!strcmp(text, "A"))
		return SLOT_A;
	if (!strcmp(text, "B"))
		return SLOT_B;
	usage();
}

static int parse_u64(const char *text, uint64_t *value)
{
	uint64_t result = 0;

	if (!*text)
		return -1;
	for (const char *c = text; *c; c++) {
		if (*c < '0' || *c > '9' || result > (UINT64_MAX - 9) / 10)
			return -1;
		result = result * 10 + (uint64_t)(*c - '0');
	}
	*value = result;
	return 0;
}

static int parse_sha256(const char *text, uint8_t out[SHA256_SIZE])
{
	if (strlen(text) != 2 * SHA256_SIZE)
		return -1;
	for (int i = 0; i < SHA256_SIZE; i++) {
		unsigned int byte;

		if (!strchr("0123456789abcdefABCDEF", text[2 * i]) || !strchr("0123456789abcdefABCDEF", text[2 * i + 1]) ||
		    sscanf(text + 2 * i, "%2x", &byte) != 1)
			return -1;
		out[i] = (uint8_t)byte;
	}
	return 0;
}

static int valid_version(const char *text)
{
	size_t length = strlen(text);

	if (length > SLOT_VERSION_SIZE)
		return 0;
	for (size_t i = 0; i < length; i++)
		if (text[i] <= ' ' || text[i] > '~' || text[i] == '=')
			return 0;
	return 1;
}

static int lookup(const char *const *names, int count, const char *text)
{
	for (int i = 0; i < count; i++)
		if (!strcmp(names[i], text))
			return i;
	return -1;
}

static const char *slot_text(int slot)
{
	return slot == SLOT_A ? "A" : slot == SLOT_B ? "B" : "none";
}

static void print_name(const char *key, const char *const *names, int count, uint8_t value)
{
	if (value < count)
		printf("%s=%s\n", key, names[value]);
	else
		printf("%s=unknown-%u\n", key, value);
}

static void print_hex(const char *key, const uint8_t *bytes, size_t size)
{
	printf("%s=", key);
	for (size_t i = 0; i < size; i++)
		printf("%02x", bytes[i]);
	putchar('\n');
}

static void print_slot(struct state *state, int slot)
{
	const uint8_t *field = slot_field(state, slot);
	char key[64], version[SLOT_VERSION_SIZE + 1];
	char letter = (char)(slot_letters[slot] - 'A' + 'a');

	for (int i = 0; i < SLOT_VERSION_SIZE; i++) {
		char c = (char)field[SLOT_VERSION + i];
		version[i] = c == '\0' ? '\0' : c > ' ' && c <= '~' ? c : '?';
	}
	version[SLOT_VERSION_SIZE] = '\0';
	snprintf(key, sizeof(key), "slot_%c_status", letter);
	print_name(key, status_names, STATUSES, field[SLOT_STATUS]);
	snprintf(key, sizeof(key), "slot_%c_reason", letter);
	print_name(key, reason_names, REASONS, field[SLOT_REASON]);
	printf("slot_%c_version=%s\n", letter, version);
	printf("slot_%c_boot_length=%" PRIu32 "\n", letter, get_u32(field + SLOT_BOOT_LENGTH));
	snprintf(key, sizeof(key), "slot_%c_boot_sha256", letter);
	print_hex(key, field + SLOT_BOOT_SHA, SHA256_SIZE);
	printf("slot_%c_expected_length=%" PRIu64 "\n", letter, get_u64(field + SLOT_EXPECTED_LENGTH));
	snprintf(key, sizeof(key), "slot_%c_expected_sha256", letter);
	print_hex(key, field + SLOT_EXPECTED_SHA, SHA256_SIZE);
}

static int command_status(void)
{
	struct state state;
	uint8_t flags;

	prepare(0, 0);
	load_state(&state);
	printf("booted=%s\n", slot_text(booted_slot));
	for (int copy = 0; copy < RECORD_COPIES; copy++) {
		const char *status = state.valid[copy] ? "valid" : "invalid";

		if (state.read_errors[copy])
			status = "read-error";
		else if (state.unknown_format[copy])
			status = "unknown-format";
		printf("record_copy_%d=%s\n", copy, status);
	}
	if (state.winner < 0) {
		printf("record=%s\n", state.unknown_format[0] || state.unknown_format[1] ? "unknown-format" : "invalid");
	} else {
		flags = state.record[REC_FLAGS];
		printf("record=valid\n");
		printf("record_minor=%u\n", get_u16(state.record + REC_MINOR));
		printf("record_sequence=%" PRIu32 "\n", get_u32(state.record + REC_SEQUENCE));
		printf("primary=%s\n", slot_text(record_primary(&state)));
		printf("manual_good=%d\n", !!(flags & FLAG_MANUAL_GOOD));
		printf("retry=%d\n", !!(flags & FLAG_RETRY));
		printf("copy_pending=%d\n", !!(flags & FLAG_COPY_PENDING));
		printf("switched_by_golden=%d\n", !!(flags & FLAG_SWITCHED_BY_GOLDEN));
		printf("repair_counter=%u\n", state.record[REC_REPAIR]);
		print_slot(&state, SLOT_A);
		print_slot(&state, SLOT_B);
		printf("golden_length=%" PRIu32 "\n", get_u32(state.record + REC_GOLDEN_LENGTH));
		print_hex("golden_sha256", state.record + REC_GOLDEN_SHA, SHA256_SIZE);
	}
	printf("tries=%d\n", read_tries());
	return 0;
}

static int command_get_primary(void)
{
	struct state state;
	int slot = NO_SLOT;

	prepare(0, 0);
	load_state(&state);
	if (state.winner >= 0)
		slot = record_primary(&state);
	if (slot == NO_SLOT)
		slot = booted_slot;
	if (slot == NO_SLOT)
		fail("no primary slot: the record names none and no slot is booted");
	printf("%c\n", slot_letters[slot]);
	return 0;
}

static int command_get_state(struct options *options)
{
	struct state state;
	int slot, good;

	if (options->count != 2)
		usage();
	slot = parse_slot(options->arguments[1]);
	prepare(0, 0);
	load_state(&state);
	if (state.winner >= 0) {
		uint8_t status = slot_field(&state, slot)[SLOT_STATUS];
		good = status == STATUS_TRIAL || status == STATUS_GOOD;
	} else {
		good = slot == booted_slot;
	}
	puts(good ? "good" : "bad");
	return 0;
}

static int command_is_trial(void)
{
	struct state state;

	prepare(0, 0);
	load_state(&state);
	return booted_status(&state) == STATUS_TRIAL ? 0 : 1;
}

static void verify_golden(struct state *state)
{
	struct boot_image golden;
	uint8_t digest[SHA256_SIZE];
	const char *problem;

	if (get_u32(state->record + REC_GOLDEN_LENGTH) == 0)
		fail("golden has no references in the record");
	problem = load_boot_image(BACKUP, &golden);
	if (problem)
		fail("golden: %s", problem);
	sha256(golden.data, golden.length, digest);
	if (golden.length != get_u32(state->record + REC_GOLDEN_LENGTH) || memcmp(digest, state->record + REC_GOLDEN_SHA, SHA256_SIZE))
		fail("golden does not match its references");
	free(golden.data);
}

static int command_expect(struct options *options)
{
	struct state state;
	uint64_t length;
	uint8_t digest[SHA256_SIZE];
	uint8_t *field;
	int slot;

	if (options->count != 5)
		usage();
	slot = parse_slot(options->arguments[1]);
	if (!valid_version(options->arguments[2]) || !options->arguments[2][0] ||
	    parse_u64(options->arguments[3], &length) || length == 0 || parse_sha256(options->arguments[4], digest))
		usage();
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	require_valid(&state);
	if (!options->admin) {
		require_booted("expect");
		if (slot_field(&state, booted_slot)[SLOT_STATUS] != STATUS_GOOD)
			fail("the booted slot %c is not good", slot_letters[booted_slot]);
		if (record_primary(&state) != booted_slot)
			fail("the primary slot is not the booted slot %c: a finished boot copy awaits its reboot", slot_letters[booted_slot]);
		if (slot == booted_slot)
			fail("slot %c is the booted slot", slot_letters[slot]);
		verify_golden(&state);
	}
	if (length > partition_bytes(slot_targets[slot]))
		fail("the image length %" PRIu64 " exceeds slot %c (%" PRIu64 " bytes)", length, slot_letters[slot], partition_bytes(slot_targets[slot]));
	field = slot_field(&state, slot);
	field[SLOT_STATUS] = STATUS_INSTALLING;
	field[SLOT_REASON] = REASON_NONE;
	memset(field + SLOT_VERSION, 0, SLOT_VERSION_SIZE);
	memcpy(field + SLOT_VERSION, options->arguments[2], strlen(options->arguments[2]));
	put_u32(field + SLOT_BOOT_LENGTH, 0);
	memset(field + SLOT_BOOT_SHA, 0, SHA256_SIZE);
	put_u64(field + SLOT_EXPECTED_LENGTH, length);
	memcpy(field + SLOT_EXPECTED_SHA, digest, SHA256_SIZE);
	store_record_if_changed(&state);
	return 0;
}

static void apply_reconcile(struct state *state)
{
	int primary = record_primary(state);

	if (state->record[REC_FLAGS] & FLAG_COPY_PENDING) {
		if (primary != booted_slot) {
			if (primary != NO_SLOT) {
				slot_field(state, primary)[SLOT_STATUS] = STATUS_BAD;
				slot_field(state, primary)[SLOT_REASON] = REASON_COPY_INTERRUPTED;
			}
			set_primary_field(state, booted_slot);
		}
		state->record[REC_FLAGS] &= (uint8_t)~FLAG_COPY_PENDING;
		return;
	}
	if (primary != booted_slot && boot_copy_slot() == booted_slot)
		set_primary_field(state, booted_slot);
}

static int mark_good(struct options *options, int requested_slot, const char *command)
{
	struct state state;
	uint8_t *field;
	uint8_t status;

	prepare(1, TARGET_BIT(METADATA) | TARGET_BIT(MISC));
	require_uptime(command);
	require_booted(command);
	if (requested_slot != NO_SLOT && requested_slot != booted_slot)
		fail("%s: only the booted slot %c can be marked good", command, slot_letters[booted_slot]);
	load_state_with_rereads(&state);
	require_valid(&state);
	if ((state.record[REC_FLAGS] & FLAG_MANUAL_GOOD) && !options->manual)
		fail("the manual mark-good flag is set: mark good with --manual");
	field = slot_field(&state, booted_slot);
	status = field[SLOT_STATUS];
	if (status != STATUS_TRIAL && status != STATUS_GOOD)
		fail("the booted slot %c is neither on trial nor good", slot_letters[booted_slot]);
	if (unreadable_copies(&state)) {
		if (status == STATUS_GOOD) {
			write_tries(0);
			return 0;
		}
		if (record_primary(&state) != booted_slot || boot_copy_slot() != booted_slot)
			fail("refusing to confirm slot %c with an unreadable record copy: it is not both the primary and the boot copy",
			     slot_letters[booted_slot]);
	}
	apply_reconcile(&state);
	field[SLOT_STATUS] = STATUS_GOOD;
	field[SLOT_REASON] = REASON_NONE;
	state.record[REC_FLAGS] &= (uint8_t)~FLAG_RETRY;
	state.record[REC_REPAIR] = 0;
	store_record_if_changed(&state);
	write_tries(0);
	mirror_record(&state);
	return 0;
}

static int command_mark_good(struct options *options)
{
	if (options->count != 1)
		usage();
	return mark_good(options, NO_SLOT, "mark-good");
}

static int command_set_state(struct options *options)
{
	struct state state;
	uint8_t *field;
	int slot;

	if (options->count != 3)
		usage();
	slot = parse_slot(options->arguments[1]);
	if (!strcmp(options->arguments[2], "good"))
		return mark_good(options, slot, "set-state good");
	if (strcmp(options->arguments[2], "bad") || options->manual)
		usage();
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	require_valid(&state);
	if (slot == booted_slot)
		fail("slot %c is the booted slot", slot_letters[slot]);
	if (slot == record_primary(&state))
		fail("slot %c is the primary slot", slot_letters[slot]);
	field = slot_field(&state, slot);
	if (field[SLOT_STATUS] == STATUS_INSTALLING || field[SLOT_STATUS] == STATUS_BAD)
		return 0;
	field[SLOT_STATUS] = STATUS_BAD;
	field[SLOT_REASON] = REASON_NONE;
	store_record_if_changed(&state);
	return 0;
}

static void verify_written_slot(int slot, const uint8_t *field, struct boot_image *image)
{
	enum target target = slot_targets[slot];
	uint64_t expected_length = get_u64(field + SLOT_EXPECTED_LENGTH);
	uint8_t *header, *chunk, digest[SHA256_SIZE];
	struct digest hash;
	struct boot_image check;
	const char *problem;

	if (expected_length > partition_bytes(target))
		fail("the expected image of slot %c is larger than its partition", slot_letters[slot]);
	header = read_region(target, 0, BOOT_PAGE_SIZE);
	problem = parse_boot_header(header, image);
	free(header);
	if (problem)
		fail("slot %c: %s", slot_letters[slot], problem);
	if (image->length > expected_length)
		fail("slot %c: the boot image is longer than the expected image", slot_letters[slot]);
	image->data = allocate(image->length);
	chunk = allocate(CHUNK_SIZE);
	sha256_init(&hash);
	for (uint64_t offset = 0; offset < expected_length; offset += CHUNK_SIZE) {
		uint64_t size = expected_length - offset < CHUNK_SIZE ? expected_length - offset : CHUNK_SIZE;

		if (try_read(target, offset, chunk, round_up(size, SECTOR_SIZE)))
			fail("cannot read slot %c at offset %" PRIu64 ": %s", slot_letters[slot], offset, strerror(errno));
		digest_update(&hash, chunk, size);
		if (offset < image->length)
			memcpy(image->data + offset, chunk, image->length - offset < size ? image->length - offset : size);
	}
	free(chunk);
	digest_final(&hash, digest);
	if (memcmp(digest, field + SLOT_EXPECTED_SHA, SHA256_SIZE))
		fail("slot %c does not match its expected image (length %" PRIu64 ")", slot_letters[slot], expected_length);
	problem = parse_boot_header(image->data, &check);
	if (!problem && check.length != image->length)
		problem = "the boot image header changed while it was read";
	if (!problem)
		problem = check_boot_id(image);
	if (problem)
		fail("slot %c: %s", slot_letters[slot], problem);
}

static void verify_slot_references(int slot, const uint8_t *field, struct boot_image *image)
{
	uint8_t digest[SHA256_SIZE];
	const char *problem;

	if (get_u32(field + SLOT_BOOT_LENGTH) == 0)
		fail("slot %c has no boot image references", slot_letters[slot]);
	problem = load_boot_image(slot_targets[slot], image);
	if (problem)
		fail("slot %c: %s", slot_letters[slot], problem);
	sha256(image->data, image->length, digest);
	if (image->length != get_u32(field + SLOT_BOOT_LENGTH) || memcmp(digest, field + SLOT_BOOT_SHA, SHA256_SIZE))
		fail("slot %c does not match its boot image references", slot_letters[slot]);
}

static void write_boot_image(enum target target, struct boot_image *copy, int sector_only)
{
	static const uint8_t zero[SECTOR_SIZE];
	uint8_t saved[SECTOR_SIZE], id[BOOT_ID_SIZE];
	uint8_t *actual;
	int same;

	if (sector_only) {
		write_partition(target, 0, copy->data, SECTOR_SIZE);
		verify_partition(target, 0, copy->data, SECTOR_SIZE);
		return;
	}
	write_partition(target, 0, zero, SECTOR_SIZE);
	verify_partition(target, 0, zero, SECTOR_SIZE);
	write_partition(target, SECTOR_SIZE, copy->data + SECTOR_SIZE, copy->length - SECTOR_SIZE);
	sync_partition(target);
	if (!dry_run) {
		actual = read_back(target, 0, copy->length);
		memcpy(saved, copy->data, SECTOR_SIZE);
		memset(copy->data, 0, SECTOR_SIZE);
		same = !memcmp(actual, copy->data, copy->length);
		memcpy(copy->data, saved, SECTOR_SIZE);
		boot_id(actual, copy, id);
		free(actual);
		if (!same)
			fail("read back of %s differs from the boot image written", partitions[target].name);
		if (memcmp(id, copy->data + BOOT_ID, BOOT_ID_SIZE))
			fail("the boot image read back from %s does not match its header id", partitions[target].name);
	}
	write_partition(target, 0, copy->data, SECTOR_SIZE);
	verify_partition(target, 0, copy->data, SECTOR_SIZE);
}

static void block_signals(void)
{
	sigset_t signals;

	sigemptyset(&signals);
	sigaddset(&signals, SIGTERM);
	sigaddset(&signals, SIGINT);
	sigaddset(&signals, SIGHUP);
	sigaddset(&signals, SIGQUIT);
	sigprocmask(SIG_BLOCK, &signals, &previous_signals);
}

static void unblock_signals(void)
{
	sigprocmask(SIG_SETMASK, &previous_signals, NULL);
}

static int command_set_primary(struct options *options)
{
	struct state state;
	struct boot_image image;
	uint8_t digest[SHA256_SIZE];
	uint8_t *field, *current, status;
	size_t cmdline_length;
	const char *problem;
	int slot, sector_only, restore, previous, pending;

	if (options->count != 2)
		usage();
	slot = parse_slot(options->arguments[1]);
	prepare(1, TARGET_BIT(METADATA) | TARGET_BIT(CACHE) | TARGET_BIT(MISC));
	load_writable_state(&state);
	require_valid(&state);
	if (record_primary(&state) == slot && !(state.record[REC_FLAGS] & FLAG_COPY_PENDING) && boot_copy_slot() == slot) {
		printf("slot %c is already the primary and the boot copy names it\n", slot_letters[slot]);
		return 0;
	}
	if (booted_slot != NO_SLOT && slot_field(&state, booted_slot)[SLOT_STATUS] != STATUS_GOOD && !options->admin)
		fail("the booted slot %c is not good: set-primary runs from a good slot (--admin overrides)", slot_letters[booted_slot]);
	field = slot_field(&state, slot);
	status = field[SLOT_STATUS];
	restore = slot == booted_slot && status == STATUS_GOOD;
	if (status == STATUS_BAD || status == STATUS_EMPTY || status >= STATUSES)
		fail("slot %c is %s", slot_letters[slot], status < STATUSES ? status_names[status] : "in an unknown state");
	if (get_u64(field + SLOT_EXPECTED_LENGTH))
		verify_written_slot(slot, field, &image);
	else if (status == STATUS_INSTALLING)
		fail("slot %c is installing without expected image values", slot_letters[slot]);
	else
		verify_slot_references(slot, field, &image);
	problem = slot_cmdline_problem(image.data, &cmdline_length);
	if (problem)
		fail("slot %c: %s", slot_letters[slot], problem);
	verify_golden(&state);
	sha256(image.data, image.length, digest);
	patch_cmdline(image.data, slot, cmdline_length);
	current = read_region(CACHE, 0, image.length);
	sector_only = !memcmp(current, image.data, BOOT_CMDLINE) &&
		      !memcmp(current + SECTOR_SIZE, image.data + SECTOR_SIZE, image.length - SECTOR_SIZE);
	free(current);

	previous = record_primary(&state);
	pending = state.record[REC_FLAGS] & FLAG_COPY_PENDING;
	field[SLOT_STATUS] = restore ? STATUS_GOOD : STATUS_TRIAL;
	field[SLOT_REASON] = REASON_NONE;
	put_u32(field + SLOT_BOOT_LENGTH, (uint32_t)image.length);
	memcpy(field + SLOT_BOOT_SHA, digest, SHA256_SIZE);
	set_primary_field(&state, slot);
	state.record[REC_FLAGS] &= (uint8_t)~(FLAG_RETRY | FLAG_SWITCHED_BY_GOLDEN);
	if (options->manual_good)
		state.record[REC_FLAGS] |= FLAG_MANUAL_GOOD;
	state.record[REC_REPAIR] = 0;
	block_signals();
	if (restore) {
		if (pending && previous != NO_SLOT && previous != slot) {
			slot_field(&state, previous)[SLOT_STATUS] = STATUS_BAD;
			slot_field(&state, previous)[SLOT_REASON] = REASON_COPY_INTERRUPTED;
		}
		state.record[REC_FLAGS] &= (uint8_t)~FLAG_COPY_PENDING;
		store_record_if_changed(&state);
		write_boot_image(CACHE, &image, sector_only);
	} else {
		state.record[REC_FLAGS] |= FLAG_COPY_PENDING;
		store_record(&state);
		write_boot_image(CACHE, &image, sector_only);
		state.record[REC_FLAGS] &= (uint8_t)~FLAG_COPY_PENDING;
		store_record(&state);
	}
	write_tries(0);
	unblock_signals();
	free(image.data);
	printf("slot %c is the primary %s, boot copy %s\n", slot_letters[slot], restore ? "and stays good" : "on trial",
	       sector_only ? "sector 0 rewritten" : "written");
	return 0;
}

static int command_reconcile(void)
{
	struct state state;

	prepare(1, TARGET_BIT(METADATA));
	require_booted("reconcile");
	load_writable_state(&state);
	require_valid(&state);
	apply_reconcile(&state);
	store_record_if_changed(&state);
	return 0;
}

static int survivor_confirms(struct state *state, int slot)
{
	int primary = record_primary(state);

	if (primary == slot)
		return !(state->record[REC_FLAGS] & FLAG_COPY_PENDING);
	if (primary == NO_SLOT)
		return 0;
	return slot_field(state, primary)[SLOT_STATUS] != STATUS_GOOD || (state->record[REC_FLAGS] & FLAG_RETRY);
}

static int survivor_confirms_booted(struct state *state)
{
	return survivor_confirms(state, booted_slot) &&
	       (record_primary(state) == booted_slot || boot_copy_slot() == booted_slot);
}

static int command_userspace_up(void)
{
	struct state state;

	prepare(1, TARGET_BIT(METADATA) | TARGET_BIT(MISC));
	require_uptime("userspace-up");
	require_booted("userspace-up");
	load_known_state(&state);
	require_valid(&state);
	if (slot_field(&state, booted_slot)[SLOT_STATUS] != STATUS_GOOD)
		fail("the booted slot %c is not good", slot_letters[booted_slot]);
	if (unreadable_copies(&state)) {
		if (!survivor_confirms_booted(&state))
			fail("cannot confirm the booted slot %c with an unreadable record copy", slot_letters[booted_slot]);
		write_tries(0);
		return 0;
	}
	apply_reconcile(&state);
	state.record[REC_FLAGS] &= (uint8_t)~FLAG_RETRY;
	state.record[REC_REPAIR] = 0;
	store_record_if_changed(&state);
	write_tries(0);
	mirror_record(&state);
	return 0;
}

static int command_repair_copy(struct options *options)
{
	struct state state;
	uint64_t offset;
	int copy;

	if (!options->admin || options->count != 2 ||
	    (strcmp(options->arguments[1], "0") && strcmp(options->arguments[1], "1")))
		usage();
	copy = options->arguments[1][0] - '0';
	prepare(1, TARGET_BIT(METADATA));
	load_known_state(&state);
	require_valid(&state);
	if (!state.read_errors[copy])
		fail("record copy %d is readable, refusing to replace it", copy);
	offset = (uint64_t)copy * RECORD_COPY_DISTANCE;
	write_partition(METADATA, offset, state.record, RECORD_SIZE);
	verify_partition(METADATA, offset, state.record, RECORD_SIZE);
	return 0;
}

static int command_repair_record(struct options *options)
{
	struct state state;
	struct boot_image copy, golden;
	uint8_t digest[SHA256_SIZE];
	uint8_t *field;
	const char *problem, *version = NULL;
	int other;

	if (options->count > 2)
		usage();
	if (options->count == 2) {
		version = options->arguments[1];
		if (!version[0] || !valid_version(version))
			usage();
	}
	prepare(1, TARGET_BIT(METADATA) | TARGET_BIT(MISC));
	require_uptime("repair-record");
	require_booted("repair-record");
	load_writable_state(&state);
	if (state.winner >= 0)
		fail("the state record is valid, nothing to repair");
	problem = load_boot_image(CACHE, &copy);
	if (!problem)
		problem = unpatch_cmdline(copy.data, booted_slot);
	if (problem)
		fail("boot copy: %s", problem);
	sha256(copy.data, copy.length, digest);
	fresh_record(&state);
	set_primary_field(&state, booted_slot);
	field = slot_field(&state, booted_slot);
	field[SLOT_STATUS] = STATUS_GOOD;
	if (version)
		memcpy(field + SLOT_VERSION, version, strlen(version));
	put_u32(field + SLOT_BOOT_LENGTH, (uint32_t)copy.length);
	memcpy(field + SLOT_BOOT_SHA, digest, SHA256_SIZE);
	other = booted_slot == SLOT_A ? SLOT_B : SLOT_A;
	slot_field(&state, other)[SLOT_STATUS] = STATUS_BAD;
	problem = load_boot_image(BACKUP, &golden);
	if (problem) {
		fprintf(stderr, "wallview-state: golden not adopted: %s\n", problem);
	} else {
		sha256(golden.data, golden.length, digest);
		put_u32(state.record + REC_GOLDEN_LENGTH, (uint32_t)golden.length);
		memcpy(state.record + REC_GOLDEN_SHA, digest, SHA256_SIZE);
	}
	free(golden.data);
	free(copy.data);
	store_record(&state);
	write_tries(0);
	return 0;
}

static int command_tries(struct options *options)
{
	struct state state;
	uint64_t value;

	if (options->count == 1) {
		prepare(0, 0);
		printf("%d\n", read_tries());
		return 0;
	}
	if (options->count != 2 || !options->admin)
		usage();
	if (parse_u64(options->arguments[1], &value) || value > TRIES_LIMIT ||
	    (options->arguments[1][0] == '0' && options->arguments[1][1]))
		usage();
	prepare(1, TARGET_BIT(MISC));
	load_known_state(&state);
	write_tries((int)value);
	return 0;
}

static int command_manual_good(struct options *options)
{
	struct state state;
	int on;

	if (options->count != 2)
		usage();
	if (!strcmp(options->arguments[1], "on"))
		on = 1;
	else if (!strcmp(options->arguments[1], "off"))
		on = 0;
	else
		usage();
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	require_valid(&state);
	if (on)
		state.record[REC_FLAGS] |= FLAG_MANUAL_GOOD;
	else
		state.record[REC_FLAGS] &= (uint8_t)~FLAG_MANUAL_GOOD;
	store_record_if_changed(&state);
	mirror_record(&state);
	return 0;
}

static int command_init(struct options *options)
{
	struct state state;

	if (options->count != 1)
		usage();
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	fresh_record(&state);
	store_record(&state);
	return 0;
}

static int command_slot_set(struct options *options)
{
	struct state state;
	uint8_t *field;
	int slot, status = -1, reason = -1, primary = 0;
	const char *version = NULL;

	if (options->count < 3)
		usage();
	slot = parse_slot(options->arguments[1]);
	for (int i = 2; i < options->count; i++) {
		const char *argument = options->arguments[i];

		if (!strncmp(argument, "status=", 7)) {
			if (status >= 0 || (status = lookup(status_names, STATUSES, argument + 7)) < 0)
				usage();
		} else if (!strncmp(argument, "reason=", 7)) {
			if (reason >= 0 || (reason = lookup(reason_names, REASONS, argument + 7)) < 0)
				usage();
		} else if (!strncmp(argument, "version=", 8)) {
			if (version || !valid_version(argument + 8))
				usage();
			version = argument + 8;
		} else if (!strcmp(argument, "primary")) {
			if (primary)
				usage();
			primary = 1;
		} else {
			usage();
		}
	}
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	require_valid(&state);
	field = slot_field(&state, slot);
	if (status >= 0)
		field[SLOT_STATUS] = (uint8_t)status;
	if (reason >= 0)
		field[SLOT_REASON] = (uint8_t)reason;
	if (version) {
		memset(field + SLOT_VERSION, 0, SLOT_VERSION_SIZE);
		memcpy(field + SLOT_VERSION, version, strlen(version));
	}
	if (primary)
		set_primary_field(&state, slot);
	store_record_if_changed(&state);
	return 0;
}

static int command_slot_adopt(struct options *options)
{
	struct state state;
	struct boot_image image;
	uint8_t digest[SHA256_SIZE];
	uint8_t *field;
	size_t cmdline_length;
	const char *problem;
	int slot;

	if (options->count != 2)
		usage();
	slot = parse_slot(options->arguments[1]);
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	require_valid(&state);
	problem = load_boot_image(slot_targets[slot], &image);
	if (!problem)
		problem = slot_cmdline_problem(image.data, &cmdline_length);
	if (problem)
		fail("slot %c: %s", slot_letters[slot], problem);
	sha256(image.data, image.length, digest);
	free(image.data);
	field = slot_field(&state, slot);
	put_u32(field + SLOT_BOOT_LENGTH, (uint32_t)image.length);
	memcpy(field + SLOT_BOOT_SHA, digest, SHA256_SIZE);
	store_record_if_changed(&state);
	return 0;
}

static int command_golden_adopt(struct options *options)
{
	struct state state;
	struct boot_image golden;
	uint8_t digest[SHA256_SIZE];
	const char *problem;

	if (options->count != 1)
		usage();
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	require_valid(&state);
	problem = load_boot_image(BACKUP, &golden);
	if (problem)
		fail("golden: %s", problem);
	sha256(golden.data, golden.length, digest);
	free(golden.data);
	put_u32(state.record + REC_GOLDEN_LENGTH, (uint32_t)golden.length);
	memcpy(state.record + REC_GOLDEN_SHA, digest, SHA256_SIZE);
	store_record_if_changed(&state);
	return 0;
}

static int command_clear(struct options *options)
{
	static const uint8_t zero[RECORD_SIZE];
	struct state state;
	int first;

	if (options->count != 1)
		usage();
	prepare(1, TARGET_BIT(METADATA));
	load_writable_state(&state);
	first = state.winner < 0 ? 0 : 1 - state.winner;
	for (int copy = first, step = 0; step < RECORD_COPIES; copy = 1 - copy, step++) {
		write_partition(METADATA, (uint64_t)copy * RECORD_COPY_DISTANCE, zero, RECORD_SIZE);
		verify_partition(METADATA, (uint64_t)copy * RECORD_COPY_DISTANCE, zero, RECORD_SIZE);
	}
	return 0;
}

static void load_candidate(const char *path, struct boot_image *image)
{
	struct stat status;
	const char *problem;
	size_t cmdline_length;
	uint64_t size, done = 0;
	int fd = open(path, O_RDONLY | O_CLOEXEC);

	if (fd < 0)
		fail("cannot open %s: %s", path, strerror(errno));
	if (fstat(fd, &status) || !S_ISREG(status.st_mode))
		fail("%s is not a regular file", path);
	size = (uint64_t)status.st_size;
	if (size < BOOT_PAGE_SIZE || size > BOOT_AREA)
		fail("%s has %" PRIu64 " bytes; a boot image has at least %d and at most %d", path, size, BOOT_PAGE_SIZE, BOOT_AREA);
	image->data = allocate(size);
	while (done < size) {
		ssize_t count = read(fd, image->data + done, size - done);
		if (count < 0 && errno == EINTR)
			continue;
		if (count <= 0)
			fail("cannot read %s: %s", path, count == 0 ? "the file is shorter than its size" : strerror(errno));
		done += (uint64_t)count;
	}
	close(fd);
	problem = parse_boot_header(image->data, image);
	if (!problem && image->length != size)
		fail("%s is not exactly one boot image: %" PRIu64 " bytes, its header gives %" PRIu64, path, size, image->length);
	if (!problem)
		problem = check_boot_id(image);
	if (!problem)
		problem = slot_cmdline_problem(image->data, &cmdline_length);
	if (problem)
		fail("%s: %s", path, problem);
}

static void require_golden_source(struct state *state, uint8_t *copy_id)
{
	struct boot_image copy;
	const char *problem;
	int tries;

	if (golden_argument)
		fail("write-golden does not run in golden (%s on the kernel command line)", GOLDEN_ARGUMENT);
	require_booted("write-golden");
	require_valid(state);
	if (slot_field(state, booted_slot)[SLOT_STATUS] != STATUS_GOOD)
		fail("the booted slot %c is not good: write-golden runs from a good slot", slot_letters[booted_slot]);
	if (record_primary(state) != booted_slot || (state->record[REC_FLAGS] & FLAG_COPY_PENDING))
		fail("the booted slot %c is not the primary with the copy done", slot_letters[booted_slot]);
	if (boot_copy_slot() != booted_slot)
		fail("the boot copy does not name the booted slot %c", slot_letters[booted_slot]);
	problem = load_boot_image(CACHE, &copy);
	if (!problem)
		memcpy(copy_id, copy.data + BOOT_ID, BOOT_ID_SIZE);
	free(copy.data);
	if (problem)
		fail("the boot copy: %s; golden is written only while the boot copy can start", problem);
	tries = read_tries();
	if (tries != 0)
		fail("tries is %d: write-golden runs at tries 0", tries);
}

static int command_write_golden(struct options *options)
{
	struct state state;
	struct boot_image image;
	uint8_t expected[SHA256_SIZE], digest[SHA256_SIZE], copy_id[BOOT_ID_SIZE];
	uint8_t *field, *current;
	int same;

	if (options->count != 3 || parse_sha256(options->arguments[2], expected))
		usage();
	golden_writable = 1;
	prepare(1, TARGET_BIT(METADATA) | TARGET_BIT(BACKUP));
	load_writable_state(&state);
	require_golden_source(&state, copy_id);
	load_candidate(options->arguments[1], &image);
	sha256(image.data, image.length, digest);
	if (memcmp(digest, expected, SHA256_SIZE))
		fail("%s does not match the given SHA-256", options->arguments[1]);
	field = slot_field(&state, booted_slot);
	if (get_u32(field + SLOT_BOOT_LENGTH) != image.length || memcmp(field + SLOT_BOOT_SHA, digest, SHA256_SIZE))
		fail("%s is not the boot image of the booted slot %c (its references in the record)", options->arguments[1],
		     slot_letters[booted_slot]);
	if (memcmp(image.data + BOOT_ID, copy_id, BOOT_ID_SIZE))
		fail("%s is not the boot image that runs as the boot copy (its header id differs)", options->arguments[1]);
	current = read_region(BACKUP, 0, image.length);
	same = !memcmp(current, image.data, image.length);
	free(current);

	block_signals();
	if (!same)
		write_boot_image(BACKUP, &image, 0);
	put_u32(state.record + REC_GOLDEN_LENGTH, (uint32_t)image.length);
	memcpy(state.record + REC_GOLDEN_SHA, expected, SHA256_SIZE);
	store_record_if_changed(&state);
	unblock_signals();
	free(image.data);
	if (dry_run)
		printf("dry-run: %s, golden references: length %" PRIu64 "\n",
		       same ? "backup already holds this image, nothing to write to it" : "would write golden into backup", image.length);
	else
		printf("%s, golden references: length %" PRIu64 "\n", same ? "backup already holds this image" : "golden written", image.length);
	return 0;
}

enum golden_action { GOLDEN_RESCUE_ONLY, GOLDEN_RESCUE, GOLDEN_COPY, GOLDEN_RETRY, GOLDEN_ACTIONS };

static const char *const golden_action_names[GOLDEN_ACTIONS] = { "rescue-only", "rescue", "copy", "retry" };

struct golden_plan {
	const char *decision;
	enum golden_action action;
	int boot_copy;
	int origin;
	int source;
	int switched;
	int keep_record;
	const char *boot_copy_problem;
	const char *rejected[SLOTS];
	char message[512];
	struct boot_image image;
	size_t cmdline_length;
};

static void mark_slot_bad(struct state *state, int slot, int reason)
{
	uint8_t *field;

	if (slot == NO_SLOT)
		return;
	field = slot_field(state, slot);
	if (field[SLOT_STATUS] == STATUS_BAD && field[SLOT_REASON] != REASON_NONE)
		return;
	field[SLOT_STATUS] = STATUS_BAD;
	field[SLOT_REASON] = (uint8_t)reason;
}

static int add_candidate(struct state *state, int *candidates, int count, int slot, int allow_trial)
{
	uint8_t status;

	if (slot == NO_SLOT)
		return count;
	for (int i = 0; i < count; i++)
		if (candidates[i] == slot)
			return count;
	status = slot_field(state, slot)[SLOT_STATUS];
	if (status == STATUS_GOOD || (allow_trial && status == STATUS_TRIAL))
		candidates[count++] = slot;
	return count;
}

static int add_other_candidates(struct state *state, int *candidates, int count, int slot)
{
	for (int other = 0; other < SLOTS; other++)
		if (other != slot)
			count = add_candidate(state, candidates, count, other, 0);
	return count;
}

static const char *check_source(struct state *state, int slot, struct boot_image *image, size_t *cmdline_length)
{
	const uint8_t *field = slot_field(state, slot);
	uint8_t digest[SHA256_SIZE];
	const char *problem;

	if (get_u32(field + SLOT_BOOT_LENGTH) == 0)
		return "no boot image references";
	problem = load_boot_image(slot_targets[slot], image);
	if (!problem) {
		sha256(image->data, image->length, digest);
		if (image->length != get_u32(field + SLOT_BOOT_LENGTH) || memcmp(digest, field + SLOT_BOOT_SHA, SHA256_SIZE))
			problem = "the boot image does not match its references";
	}
	if (!problem)
		problem = slot_cmdline_problem(image->data, cmdline_length);
	if (problem) {
		free(image->data);
		image->data = NULL;
	}
	return problem;
}

static void describe_slot(struct state *state, const struct golden_plan *plan, int slot, char *out, size_t size)
{
	const uint8_t *field = slot_field(state, slot);
	uint8_t status = field[SLOT_STATUS], reason = field[SLOT_REASON];

	if (plan->rejected[slot])
		snprintf(out, size, "slot %c: %s", slot_letters[slot], plan->rejected[slot]);
	else if (status == STATUS_BAD && reason != REASON_NONE && reason < REASONS)
		snprintf(out, size, "slot %c is bad (%s)", slot_letters[slot], reason_names[reason]);
	else
		snprintf(out, size, "slot %c is %s", slot_letters[slot], status < STATUSES ? status_names[status] : "in an unknown state");
}

static void choose_source(struct state *state, struct golden_plan *plan, const int *candidates, int count)
{
	char slots[SLOTS][160];

	for (int i = 0; i < count; i++) {
		const char *problem = check_source(state, candidates[i], &plan->image, &plan->cmdline_length);

		if (!problem) {
			plan->source = candidates[i];
			plan->action = GOLDEN_COPY;
			plan->switched = plan->origin != NO_SLOT && plan->source != plan->origin &&
					 slot_field(state, plan->origin)[SLOT_STATUS] != STATUS_BAD;
			return;
		}
		plan->rejected[candidates[i]] = problem;
	}
	for (int slot = 0; slot < SLOTS; slot++)
		describe_slot(state, plan, slot, slots[slot], sizeof(slots[slot]));
	plan->action = GOLDEN_RESCUE;
	snprintf(plan->message, sizeof(plan->message), "%s: %s, %s",
		 plan->keep_record ? "one record copy cannot be read and no slot is started" : "no slot can be started",
		 slots[SLOT_A], slots[SLOT_B]);
}

static int survivor_choice(struct state *state, int primary, int named)
{
	int other = primary == SLOT_A ? SLOT_B : SLOT_A;
	int primary_good, other_good;

	if (primary == NO_SLOT)
		return NO_SLOT;
	primary_good = slot_field(state, primary)[SLOT_STATUS] == STATUS_GOOD;
	other_good = slot_field(state, other)[SLOT_STATUS] == STATUS_GOOD;
	if (primary_good && other_good && (state->record[REC_FLAGS] & FLAG_RETRY) && named != primary)
		return other;
	if (primary_good)
		return primary;
	return other_good ? other : NO_SLOT;
}

static void decide_by_survivor(struct state *state, struct golden_plan *plan)
{
	int choice = survivor_choice(state, record_primary(state), plan->boot_copy);
	struct boot_image copy;

	plan->origin = record_primary(state);
	if (choice != NO_SLOT && !survivor_confirms(state, choice)) {
		plan->rejected[choice] = "a pending copy keeps it from confirming its start";
		choice = NO_SLOT;
	}
	choose_source(state, plan, &choice, choice != NO_SLOT);
	if (plan->action != GOLDEN_COPY || plan->boot_copy != plan->source)
		return;
	plan->boot_copy_problem = load_boot_image(CACHE, &copy);
	free(copy.data);
	if (!plan->boot_copy_problem)
		plan->action = GOLDEN_RETRY;
}

static void golden_decide(struct state *state, int tries, int unreadable_copy, struct golden_plan *plan)
{
	int candidates[SLOTS], count = 0, has_magic, primary, named;
	uint8_t *flags = &state->record[REC_FLAGS];
	struct boot_image copy;

	plan->action = GOLDEN_RESCUE_ONLY;
	if (tries >= RESCUE_TRIES) {
		plan->decision = "rescue-hold";
		return;
	}
	if (state->unknown_format[0] || state->unknown_format[1]) {
		plan->decision = "unknown-format";
		return;
	}
	if (unreadable_copies(state)) {
		plan->decision = "read-error";
		plan->keep_record = 1;
		if (!unreadable_copy)
			return;
		if (state->winner < 0) {
			snprintf(plan->message, sizeof(plan->message), "no valid state record can be read");
			return;
		}
	}
	if (state->winner < 0) {
		plan->decision = "no-record";
		return;
	}
	named = inspect_boot_copy(&has_magic);
	plan->boot_copy = named;
	if (has_magic && named == NO_SLOT) {
		plan->decision = "legacy";
		return;
	}
	if (state->record[REC_REPAIR] >= REPAIR_LIMIT) {
		plan->decision = "repair-limit";
		plan->action = GOLDEN_RESCUE;
		snprintf(plan->message, sizeof(plan->message), "%u repairs of the boot copy did not get a slot started",
			 state->record[REC_REPAIR]);
		return;
	}
	if (plan->keep_record) {
		decide_by_survivor(state, plan);
		return;
	}
	primary = record_primary(state);
	if (!has_magic) {
		plan->origin = primary;
		if (*flags & FLAG_COPY_PENDING) {
			plan->decision = "copy-interrupted";
			mark_slot_bad(state, primary, REASON_COPY_INTERRUPTED);
		} else {
			plan->decision = "no-boot-copy";
			count = add_candidate(state, candidates, count, primary, 1);
		}
		count = add_other_candidates(state, candidates, count, primary);
		choose_source(state, plan, candidates, count);
		return;
	}
	if (*flags & FLAG_COPY_PENDING) {
		if (primary != named)
			mark_slot_bad(state, primary, REASON_COPY_INTERRUPTED);
		*flags &= (uint8_t)~FLAG_COPY_PENDING;
	} else if (primary != NO_SLOT && primary != named) {
		plan->decision = "copy-unfinished";
		plan->origin = primary;
		count = add_candidate(state, candidates, count, primary, 1);
		count = add_other_candidates(state, candidates, count, primary);
		choose_source(state, plan, candidates, count);
		return;
	}
	set_primary_field(state, named);
	plan->origin = named;
	switch (slot_field(state, named)[SLOT_STATUS]) {
	case STATUS_TRIAL:
		plan->decision = "trial-failed";
		mark_slot_bad(state, named, REASON_TRIAL_FAILED);
		break;
	case STATUS_GOOD:
		plan->boot_copy_problem = load_boot_image(CACHE, &copy);
		free(copy.data);
		if (plan->boot_copy_problem) {
			plan->decision = "copy-again";
			count = add_candidate(state, candidates, count, named, 0);
		} else if (!(*flags & FLAG_RETRY)) {
			plan->decision = "retry";
			plan->action = GOLDEN_RETRY;
			return;
		} else {
			plan->decision = "switch";
			plan->rejected[named] = "did not start after a retry";
		}
		break;
	default:
		plan->decision = "bad-slot";
		mark_slot_bad(state, named, REASON_TRIAL_FAILED);
	}
	count = add_other_candidates(state, candidates, count, named);
	choose_source(state, plan, candidates, count);
}

static void print_plan(const struct golden_plan *plan)
{
	printf("decision=%s\naction=%s\nboot_copy=%s\nsource=%s\nswitched=%d\n", plan->decision, golden_action_names[plan->action],
	       slot_text(plan->boot_copy), slot_text(plan->source), plan->switched);
	if (plan->boot_copy_problem)
		printf("boot_copy_problem=%s\n", plan->boot_copy_problem);
	for (int slot = 0; slot < SLOTS; slot++)
		if (plan->rejected[slot])
			printf("slot_%c_rejected=%s\n", slot_letters[slot] + 'a' - 'A', plan->rejected[slot]);
	if (plan->message[0])
		printf("message=%s\n", plan->message);
	fflush(stdout);
}

static void write_plan_image(struct golden_plan *plan)
{
	patch_cmdline(plan->image.data, plan->source, plan->cmdline_length);
	write_boot_image(CACHE, &plan->image, 0);
}

static void return_by_survivor(struct golden_plan *plan)
{
	if (plan->action != GOLDEN_COPY && plan->action != GOLDEN_RETRY)
		return;
	block_signals();
	if (plan->action == GOLDEN_COPY)
		write_plan_image(plan);
	write_tries(0);
	unblock_signals();
}

static void golden_execute(struct state *state, struct golden_plan *plan)
{
	uint8_t *flags = &state->record[REC_FLAGS];

	if (plan->keep_record) {
		return_by_survivor(plan);
		return;
	}
	if (plan->action == GOLDEN_RESCUE_ONLY)
		return;
	if (plan->action == GOLDEN_RESCUE) {
		store_record_if_changed(state);
		return;
	}
	block_signals();
	state->record[REC_REPAIR]++;
	if (plan->action == GOLDEN_RETRY) {
		*flags |= FLAG_RETRY;
		write_tries(0);
		store_record(state);
	} else {
		*flags &= (uint8_t)~(FLAG_RETRY | FLAG_COPY_PENDING);
		if (plan->switched)
			*flags |= FLAG_SWITCHED_BY_GOLDEN;
		set_primary_field(state, plan->source);
		store_record(state);
		write_plan_image(plan);
		write_tries(0);
	}
	unblock_signals();
}

static int command_golden(struct options *options, int repair)
{
	struct state state;
	struct golden_plan plan = { .boot_copy = NO_SLOT, .origin = NO_SLOT, .source = NO_SLOT };

	if (options->count != 1)
		usage();
	prepare(repair, TARGET_BIT(METADATA) | TARGET_BIT(CACHE) | TARGET_BIT(MISC));
	if (repair && (!golden_argument || slot_argument))
		fail("golden-repair runs only in golden: %s and no %s on the kernel command line", GOLDEN_ARGUMENT, SLOT_ARGUMENT);
	load_state(&state);
	golden_decide(&state, read_tries(), options->unreadable_copy, &plan);
	print_plan(&plan);
	if (repair)
		golden_execute(&state, &plan);
	free(plan.image.data);
	return plan.action == GOLDEN_COPY || plan.action == GOLDEN_RETRY ? 0 : EXIT_REFUSED;
}

enum guard_mode { GUARD_SEARCHING, GUARD_FEEDER, GUARD_TRIAL, GUARD_TEST };

struct guard {
	enum guard_mode mode;
	int watchdog_fd;
	int keepalive_failing;
	int64_t next_ping;
	int64_t next_search;
	int64_t search_end;
	int64_t next_reread;
	int64_t deadline;
};

static int kmsg_fd = -1;
static volatile sig_atomic_t usr1_received;
static volatile sig_atomic_t usr2_received;
static sigset_t guard_wait_signals;

static int64_t boottime(void)
{
	struct timespec now;

	clock_gettime(CLOCK_BOOTTIME, &now);
	return (int64_t)now.tv_sec * NANOSECONDS + now.tv_nsec;
}

__attribute__((format(printf, 1, 2))) static void guard_log(const char *format, ...)
{
	char message[200], line[256];
	va_list arguments;
	int length;

	va_start(arguments, format);
	vsnprintf(message, sizeof(message), format, arguments);
	va_end(arguments);
	length = snprintf(line, sizeof(line), KMSG_PRIORITY GUARD_NAME ": %s\n", message);
	if (kmsg_fd >= 0 && length > 0 && write(kmsg_fd, line, (size_t)length) < 0)
		return;
}

#ifdef WALLVIEW_GUARD_TEST
static int test_pings_fd = -1;

static void test_record(const char *event)
{
	char line[96];
	int64_t now = boottime();
	int length = snprintf(line, sizeof(line), "%s %lld.%03lld\n", event, (long long)(now / NANOSECONDS),
			      (long long)(now % NANOSECONDS / 1000000));

	if (write(test_pings_fd, line, (size_t)length) < 0)
		return;
}

static int guard_test_setup(void)
{
	const char *pings = getenv("WALLVIEW_GUARD_TEST_PINGS");

	if (!getenv("WALLVIEW_GUARD_TEST_WATCHDOG") || !pings)
		return -1;
	test_pings_fd = open(pings, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
	return test_pings_fd < 0 ? -1 : 0;
}

static int watchdog_open(void)
{
	int fd = open(getenv("WALLVIEW_GUARD_TEST_WATCHDOG"), O_WRONLY | O_CLOEXEC);

	if (fd < 0)
		return -1;
	if (flock(fd, LOCK_EX | LOCK_NB)) {
		close(fd);
		errno = EBUSY;
		return -1;
	}
	test_record("open");
	return fd;
}

static int watchdog_set_timeout(int fd, int *seconds)
{
	char event[32];

	(void)fd;
	snprintf(event, sizeof(event), "settimeout %d", *seconds);
	test_record(event);
	return 0;
}

static int watchdog_keepalive(int fd)
{
	(void)fd;
	test_record("keepalive");
	return 0;
}

static void system_reboot(void)
{
	test_record("reboot");
	exit(GUARD_TEST_REBOOT_STATUS);
}
#else
static int guard_test_setup(void)
{
	return 0;
}

static int watchdog_open(void)
{
	return open(WATCHDOG_DEVICE, O_WRONLY | O_CLOEXEC);
}

static int watchdog_set_timeout(int fd, int *seconds)
{
	return ioctl(fd, WDIOC_SETTIMEOUT, seconds);
}

static int watchdog_keepalive(int fd)
{
	return ioctl(fd, WDIOC_KEEPALIVE, 0);
}

static void system_reboot(void)
{
	reboot(RB_AUTOBOOT);
}
#endif

static void on_usr1(int number)
{
	(void)number;
	usr1_received = 1;
}

static void on_usr2(int number)
{
	(void)number;
	usr2_received = 1;
}

static int keeps_signal(int number)
{
	switch (number) {
	case SIGKILL:
	case SIGSTOP:
	case SIGUSR1:
	case SIGUSR2:
	case SIGSEGV:
	case SIGBUS:
	case SIGILL:
	case SIGFPE:
	case SIGABRT:
	case SIGTRAP:
	case SIGSYS:
	case SIGCONT:
	case SIGCHLD:
		return 1;
	default:
		return 0;
	}
}

static int above_standard(int fd)
{
	int moved;

	if (fd < 0 || fd > 2)
		return fd;
	moved = fcntl(fd, F_DUPFD_CLOEXEC, 3);
	if (moved < 0)
		return fd;
	close(fd);
	return moved;
}

static void guard_start(void)
{
	struct sigaction action;
	sigset_t blocked;
	ssize_t written = -1;
	int fd;

	sigemptyset(&blocked);
	sigaddset(&blocked, SIGUSR1);
	sigaddset(&blocked, SIGUSR2);
	sigprocmask(SIG_BLOCK, &blocked, &guard_wait_signals);
	sigdelset(&guard_wait_signals, SIGUSR1);
	sigdelset(&guard_wait_signals, SIGUSR2);
	memset(&action, 0, sizeof(action));
	sigemptyset(&action.sa_mask);
	action.sa_handler = on_usr1;
	sigaction(SIGUSR1, &action, NULL);
	action.sa_handler = on_usr2;
	sigaction(SIGUSR2, &action, NULL);
	for (int number = 1; number < NSIG; number++)
		if (!keeps_signal(number))
			signal(number, SIG_IGN);
	setsid();
	fd = open("/dev/null", O_RDWR);
	if (fd >= 0) {
		for (int standard = 0; standard <= 2; standard++)
			if (fd != standard)
				dup2(fd, standard);
		if (fd > 2)
			close(fd);
	}
	kmsg_fd = above_standard(open(KMSG_DEVICE, O_WRONLY | O_CLOEXEC));
	if (mlockall(MCL_CURRENT | MCL_FUTURE))
		guard_log("cannot lock the memory: %s", strerror(errno));
	fd = open("/proc/self/oom_score_adj", O_WRONLY | O_CLOEXEC);
	if (fd >= 0)
		written = write(fd, "-1000", 5);
	if (written != 5)
		guard_log("cannot set oom_score_adj to -1000: %s", written < 0 ? strerror(errno) : "short write");
	if (fd >= 0)
		close(fd);
}

static void guard_wait(int64_t until)
{
	int64_t remaining = until - boottime();
	struct timespec timeout;

	if (remaining <= 0)
		return;
	timeout.tv_sec = remaining / NANOSECONDS;
	timeout.tv_nsec = remaining % NANOSECONDS;
	ppoll(NULL, 0, &timeout, &guard_wait_signals);
}

static int open_watchdog(void)
{
	int64_t start = boottime();
	int waiting = 0;

	for (;;) {
		int fd = watchdog_open();
		int error = errno;

		if (fd >= 0) {
			if (waiting)
				guard_log("%s opened after %lld s", WATCHDOG_DEVICE, (long long)((boottime() - start) / NANOSECONDS));
			return above_standard(fd);
		}
		if (error != ENOENT && error != ENODEV && error != ENXIO && error != EBUSY) {
			guard_log("cannot open %s: %s, exiting", WATCHDOG_DEVICE, strerror(error));
			return -1;
		}
		if (boottime() - start >= WATCHDOG_OPEN_SECONDS * NANOSECONDS) {
			guard_log("cannot open %s for %d s: %s, exiting", WATCHDOG_DEVICE, WATCHDOG_OPEN_SECONDS, strerror(error));
			return -1;
		}
		if (!waiting)
			guard_log("waiting for %s: %s", WATCHDOG_DEVICE, strerror(error));
		waiting = 1;
		guard_wait(boottime() + NANOSECONDS);
	}
}

static void ping(struct guard *guard, int64_t now)
{
	if (watchdog_keepalive(guard->watchdog_fd)) {
		if (!guard->keepalive_failing)
			guard_log("keepalive failed: %s", strerror(errno));
		guard->keepalive_failing = 1;
	} else if (guard->keepalive_failing) {
		guard_log("keepalive works again");
		guard->keepalive_failing = 0;
	}
	guard->next_ping = now + PING_INTERVAL_SECONDS * NANOSECONDS;
}

static void start_feeding(struct guard *guard)
{
	int timeout = WATCHDOG_TIMEOUT_SECONDS;

	if (watchdog_set_timeout(guard->watchdog_fd, &timeout))
		guard_log("cannot set the watchdog timeout to %d s: %s", WATCHDOG_TIMEOUT_SECONDS, strerror(errno));
	else
		guard_log("feeding %s, timeout %d s, a ping every %d s", WATCHDOG_DEVICE, timeout, PING_INTERVAL_SECONDS);
	ping(guard, boottime());
}

static const char *status_text(int status)
{
	if (status == STATUS_TRIAL)
		return "on trial";
	return status >= 0 && status < STATUSES ? status_names[status] : "in an unknown state";
}

static void become_feeder(struct guard *guard)
{
	guard->mode = GUARD_FEEDER;
	if (partitions[METADATA].read_fd >= 0)
		close(partitions[METADATA].read_fd);
	partitions[METADATA].read_fd = -1;
}

static void report_mode(const char *mode)
{
	char line[16];
	int length = snprintf(line, sizeof(line), "%s\n", mode);
	int fd = open(MODE_TEMPORARY, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
	ssize_t written;

	if (fd < 0) {
		guard_log("cannot write %s: %s", MODE_TEMPORARY, strerror(errno));
		return;
	}
	written = write(fd, line, (size_t)length);
	if (written != length) {
		guard_log("cannot write %s: %s", MODE_TEMPORARY, written < 0 ? strerror(errno) : "short write");
		close(fd);
		unlink(MODE_TEMPORARY);
		return;
	}
	if (close(fd) || rename(MODE_TEMPORARY, MODE_FILE)) {
		guard_log("cannot write %s: %s", MODE_FILE, strerror(errno));
		unlink(MODE_TEMPORARY);
	}
}

static int try_open_metadata(struct state *state)
{
	int fd;

	if (try_discover_partitions())
		return -1;
	fd = open(partitions[METADATA].device, O_RDONLY | O_DIRECT | O_CLOEXEC);
	if (fd < 0)
		return problem("cannot open %s: %s", partitions[METADATA].device, strerror(errno));
	if (try_check_opened(fd, METADATA)) {
		close(fd);
		return -1;
	}
	if (read_state(fd, state) == 0) {
		close(fd);
		return problem("cannot read the state record in %s: %s", partitions[METADATA].device, strerror(state->read_errors[0]));
	}
	partitions[METADATA].read_fd = fd;
	return 0;
}

static void choose_mode(struct guard *guard, struct state *state, int64_t now)
{
	int status = booted_status(state);

	if (status == STATUS_TRIAL) {
		guard->mode = GUARD_TRIAL;
		guard->deadline = TRIAL_DEADLINE_SECONDS * NANOSECONDS;
		guard->next_reread = now + REREAD_INTERVAL_SECONDS * NANOSECONDS;
		report_mode("trial");
		guard_log("slot %c is %s: reboot at %d s of uptime unless it is marked good", slot_letters[booted_slot],
			  status_text(status), TRIAL_DEADLINE_SECONDS);
		return;
	}
	report_mode("feeder");
	if (status < 0)
		guard_log("no valid state record in %s: plain feeder", partitions[METADATA].device);
	else
		guard_log("slot %c is %s: plain feeder", slot_letters[booted_slot], status_text(status));
	become_feeder(guard);
}

static void search_metadata(struct guard *guard, int64_t now)
{
	struct state state;

	if (!try_open_metadata(&state)) {
		choose_mode(guard, &state, now);
		return;
	}
	if (now >= guard->search_end) {
		report_mode("feeder");
		guard_log("metadata not usable for %d s (%s): plain feeder", SEARCH_SECONDS, problem_text);
		guard->mode = GUARD_FEEDER;
		return;
	}
	guard->next_search = now + NANOSECONDS;
}

static void reread(struct guard *guard, const char *reason, int periodic)
{
	struct state state;
	int status;

	if (read_state(partitions[METADATA].read_fd, &state) == 0) {
		guard_log("%s: cannot read the state record: %s, the trial continues", reason, strerror(state.read_errors[0]));
		return;
	}
	status = booted_status(&state);
	if (status == STATUS_GOOD) {
		guard_log("%s: slot %c is marked good: plain feeder", reason, slot_letters[booted_slot]);
		become_feeder(guard);
	} else if (status < 0) {
		guard_log("%s: no valid state record, the trial continues", reason);
	} else if (!periodic || status != STATUS_TRIAL) {
		guard_log("%s: slot %c is %s, the trial continues", reason, slot_letters[booted_slot], status_text(status));
	}
}

static void choose_start_mode(struct guard *guard, int64_t now)
{
	if (test_mode) {
		guard->mode = GUARD_TEST;
		guard->deadline = TEST_DEADLINE_SECONDS * NANOSECONDS;
		report_mode("test");
		guard_log("%s: reboot at %d s of uptime unless SIGUSR2 arrives", TEST_ARGUMENT, TEST_DEADLINE_SECONDS);
	} else if (booted_slot == NO_SLOT) {
		guard->mode = GUARD_FEEDER;
		report_mode("feeder");
		guard_log("no rauc.slot= on the kernel command line: plain feeder");
	} else {
		guard->mode = GUARD_SEARCHING;
		guard->next_search = now;
		guard->search_end = now + SEARCH_SECONDS * NANOSECONDS;
	}
}

static int64_t next_wakeup(const struct guard *guard)
{
	int64_t next = guard->next_ping;

	if (guard->mode == GUARD_SEARCHING && guard->next_search < next)
		next = guard->next_search;
	if (guard->mode == GUARD_TRIAL && guard->next_reread < next)
		next = guard->next_reread;
	if ((guard->mode == GUARD_TRIAL || guard->mode == GUARD_TEST) && guard->deadline < next)
		next = guard->deadline;
	return next;
}

__attribute__((noreturn)) static void stop_and_reboot(void)
{
	sync();
	system_reboot();
	guard_log("reboot failed: %s, no more pings", strerror(errno));
	for (;;)
		pause();
}

static int guard_main(void)
{
	struct guard guard = { .mode = GUARD_FEEDER, .watchdog_fd = -1 };
	char cmdline[TEXT_SIZE * 2];

	if (guard_test_setup())
		return EXIT_USAGE;
	guard_start();
	if (read_text("/proc/cmdline", cmdline, sizeof(cmdline))) {
		guard_log("cannot read /proc/cmdline: %s", strerror(errno));
		cmdline[0] = '\0';
	}
	parse_cmdline(cmdline);
	if (deadman) {
		report_mode("deadman");
		guard_log("%s is on the kernel command line: the watchdog is not opened", DEADMAN_ARGUMENT);
		return 0;
	}
	guard.watchdog_fd = open_watchdog();
	if (guard.watchdog_fd < 0) {
		report_mode("no-watchdog");
		return EXIT_REFUSED;
	}
	start_feeding(&guard);
	choose_start_mode(&guard, boottime());
	for (;;) {
		int64_t now = boottime();

		if (now >= guard.next_ping)
			ping(&guard, now);
		if (guard.mode == GUARD_SEARCHING && now >= guard.next_search)
			search_metadata(&guard, now);
		if (usr1_received) {
			usr1_received = 0;
			if (guard.mode == GUARD_TRIAL)
				reread(&guard, "SIGUSR1", 0);
		}
		if (usr2_received) {
			usr2_received = 0;
			if (guard.mode == GUARD_TEST) {
				guard_log("SIGUSR2: the test deadline is cancelled, plain feeder");
				guard.mode = GUARD_FEEDER;
			}
		}
		if (guard.mode == GUARD_TRIAL && now >= guard.next_reread) {
			reread(&guard, "re-read", 1);
			guard.next_reread = now + REREAD_INTERVAL_SECONDS * NANOSECONDS;
		}
		if (guard.mode == GUARD_TRIAL && now >= guard.deadline)
			reread(&guard, "deadline", 0);
		if (guard.mode == GUARD_TRIAL && now >= guard.deadline) {
			guard_log("trial deadline: slot %c was not marked good, rebooting", slot_letters[booted_slot]);
			stop_and_reboot();
		}
		if (guard.mode == GUARD_TEST && now >= guard.deadline) {
			guard_log("test deadline without SIGUSR2, rebooting");
			stop_and_reboot();
		}
		guard_wait(next_wakeup(&guard));
	}
}

static int finish(int code, int query)
{
	if (fflush(stdout) || ferror(stdout)) {
		fprintf(stderr, "wallview-state: cannot write the output: %s\n", strerror(errno));
		if ((query || dry_run) && code == 0)
			return EXIT_REFUSED;
	}
	return code;
}

int main(int argc, char **argv)
{
	struct options options = { 0 };
	const char *command, *name;
	char **positional;
	int fd;

	for (int i = 0; i < TARGETS; i++) {
		partitions[i].read_fd = -1;
		partitions[i].write_fd = -1;
	}
	name = argc > 0 ? strrchr(argv[0], '/') : NULL;
	if (argc > 0 && !strcmp(name ? name + 1 : argv[0], GUARD_NAME))
		return guard_main();
	while ((fd = open("/dev/null", O_RDWR)) >= 0 && fd <= 2)
		;
	if (fd > 2)
		close(fd);
	if (fd < 0)
		for (int standard = 0; standard <= 2; standard++)
			if (fcntl(standard, F_GETFD) < 0)
				exit(EXIT_REFUSED);
	signal(SIGPIPE, SIG_IGN);
	positional = calloc((size_t)argc + 1, sizeof(char *));
	if (!positional)
		fail("out of memory");
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--dry-run"))
			dry_run = 1;
		else if (!strcmp(argv[i], "--admin"))
			options.admin = 1;
		else if (!strcmp(argv[i], "--manual"))
			options.manual = 1;
		else if (!strcmp(argv[i], "--manual-good"))
			options.manual_good = 1;
		else if (!strcmp(argv[i], "--unreadable-copy"))
			options.unreadable_copy = 1;
		else if (!strncmp(argv[i], "--", 2))
			usage();
		else
			positional[options.count++] = argv[i];
	}
	options.arguments = positional;
	if (options.count == 0)
		usage();
	command = positional[0];

	if (options.manual_good && strcmp(command, "set-primary"))
		usage();
	if (options.unreadable_copy && strcmp(command, "golden-decide") && strcmp(command, "golden-repair"))
		usage();
	if (options.manual && strcmp(command, "mark-good") && strcmp(command, "set-state"))
		usage();
	if (!strcmp(command, "init") || !strcmp(command, "slot-set") || !strcmp(command, "slot-adopt") ||
	    !strcmp(command, "golden-adopt") || !strcmp(command, "clear")) {
		if (!options.admin)
			usage();
	}

	if (!strcmp(command, "status") && options.count == 1)
		return finish(command_status(), 1);
	if (!strcmp(command, "get-primary") && options.count == 1)
		return finish(command_get_primary(), 1);
	if (!strcmp(command, "get-state"))
		return finish(command_get_state(&options), 1);
	if (!strcmp(command, "is-trial") && options.count == 1)
		return finish(command_is_trial(), 1);
	if (!strcmp(command, "expect"))
		return finish(command_expect(&options), 0);
	if (!strcmp(command, "set-state"))
		return finish(command_set_state(&options), 0);
	if (!strcmp(command, "set-primary"))
		return finish(command_set_primary(&options), 0);
	if (!strcmp(command, "reconcile") && options.count == 1)
		return finish(command_reconcile(), 0);
	if (!strcmp(command, "mark-good"))
		return finish(command_mark_good(&options), 0);
	if (!strcmp(command, "userspace-up") && options.count == 1)
		return finish(command_userspace_up(), 0);
	if (!strcmp(command, "repair-copy"))
		return finish(command_repair_copy(&options), 0);
	if (!strcmp(command, "repair-record"))
		return finish(command_repair_record(&options), 0);
	if (!strcmp(command, "tries"))
		return finish(command_tries(&options), options.count == 1);
	if (!strcmp(command, "manual-good"))
		return finish(command_manual_good(&options), 0);
	if (!strcmp(command, "init"))
		return finish(command_init(&options), 0);
	if (!strcmp(command, "slot-set"))
		return finish(command_slot_set(&options), 0);
	if (!strcmp(command, "slot-adopt"))
		return finish(command_slot_adopt(&options), 0);
	if (!strcmp(command, "golden-adopt"))
		return finish(command_golden_adopt(&options), 0);
	if (!strcmp(command, "clear"))
		return finish(command_clear(&options), 0);
	if (!strcmp(command, "golden-decide"))
		return finish(command_golden(&options, 0), 1);
	if (!strcmp(command, "golden-repair"))
		return finish(command_golden(&options, 1), 0);
	if (!strcmp(command, "write-golden"))
		return finish(command_write_golden(&options), 0);
	usage();
}
