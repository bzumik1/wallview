#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *redirected(const char *path, char *buffer, size_t size)
{
	static const char prefix[] = "/proc/asound/Pro/";
	const char *directory = getenv("FAKE_PCM");
	if (directory && !strcmp(path, "/proc/asound/PDM/pcm0c/sub0/status")) {
		snprintf(buffer, size, "%s/capture", directory);
		return buffer;
	}
	if (!directory || strncmp(path, prefix, sizeof(prefix) - 1))
		return path;
	snprintf(buffer, size, "%s/%s", directory, path + sizeof(prefix) - 1);
	return buffer;
}

#define REDIRECTED_OPEN(name) \
int name(const char *path, int flags, ...) \
{ \
	static int (*real)(const char *, int, ...); \
	char buffer[4096]; \
	va_list arguments; \
	va_start(arguments, flags); \
	mode_t mode = va_arg(arguments, mode_t); \
	va_end(arguments); \
	if (!real) \
		real = (int (*)(const char *, int, ...))dlsym(RTLD_NEXT, #name); \
	return real(redirected(path, buffer, sizeof(buffer)), flags, mode); \
}

REDIRECTED_OPEN(open)
REDIRECTED_OPEN(open64)

DIR *opendir(const char *path)
{
	static DIR *(*real)(const char *);
	char buffer[4096];
	if (!real)
		real = (DIR *(*)(const char *))dlsym(RTLD_NEXT, "opendir");
	return real(redirected(path, buffer, sizeof(buffer)));
}
