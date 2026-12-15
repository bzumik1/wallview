#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>

#include "xdg-shell-client-protocol.h"

#define BUFFERS 3

struct shm_buffer {
	struct wl_buffer *buffer;
	void *data;
	size_t size;
	bool busy;
};

struct probe {
	const char *name;
	int width;
	int height;

	struct wl_display *display;
	struct wl_compositor *compositor;
	struct wl_shm *shm;
	struct xdg_wm_base *wm_base;
	struct wl_seat *seat;
	struct wl_keyboard *keyboard;
	struct wl_touch *touch;

	struct wl_surface *surface;
	struct xdg_surface *xdg_surface;
	struct xdg_toplevel *toplevel;
	int configured_width;
	int configured_height;

	bool animating;
	int animation_width;
	int animation_height;
	uint8_t shade;
	struct wl_callback *frame;
	struct shm_buffer buffers[BUFFERS];
};

static void
emit(const struct probe *probe, const char *format, ...)
{
	va_list arguments;
	printf("%s ", probe->name);
	va_start(arguments, format);
	vprintf(format, arguments);
	va_end(arguments);
	printf("\n");
	fflush(stdout);
}

static struct wl_buffer *
create_buffer(struct probe *probe, int width, int height)
{
	int stride = width * 4;
	size_t size = (size_t) stride * height;
	int fd = memfd_create("cage-probe", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, size) < 0) {
		perror("buffer");
		exit(1);
	}
	void *data = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (data == MAP_FAILED) {
		perror("mmap");
		exit(1);
	}
	memset(data, 0xff, size);
	munmap(data, size);
	struct wl_shm_pool *pool = wl_shm_create_pool(probe->shm, fd, size);
	struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, width, height, stride, WL_SHM_FORMAT_XRGB8888);
	wl_shm_pool_destroy(pool);
	close(fd);
	return buffer;
}

static void
handle_buffer_release(void *data, struct wl_buffer *buffer)
{
	((struct shm_buffer *) data)->busy = false;
}

static const struct wl_buffer_listener buffer_listener = {
	.release = handle_buffer_release,
};

static void
create_animation_buffers(struct probe *probe, int width, int height)
{
	probe->animation_width = width;
	probe->animation_height = height;
	for (int index = 0; index < BUFFERS; index++) {
		struct shm_buffer *buffer = &probe->buffers[index];
		buffer->size = (size_t) width * 4 * height;
		int fd = memfd_create("cage-probe-animation", MFD_CLOEXEC);
		if (fd < 0 || ftruncate(fd, buffer->size) < 0) {
			perror("animation buffer");
			exit(1);
		}
		buffer->data = mmap(NULL, buffer->size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
		if (buffer->data == MAP_FAILED) {
			perror("mmap");
			exit(1);
		}
		struct wl_shm_pool *pool = wl_shm_create_pool(probe->shm, fd, buffer->size);
		buffer->buffer = wl_shm_pool_create_buffer(pool, 0, width, height, width * 4, WL_SHM_FORMAT_XRGB8888);
		wl_shm_pool_destroy(pool);
		close(fd);
		wl_buffer_add_listener(buffer->buffer, &buffer_listener, buffer);
		buffer->busy = false;
	}
}

static void
destroy_animation_buffers(struct probe *probe)
{
	for (int index = 0; index < BUFFERS; index++) {
		struct shm_buffer *buffer = &probe->buffers[index];
		if (buffer->buffer) {
			wl_buffer_destroy(buffer->buffer);
			munmap(buffer->data, buffer->size);
			buffer->buffer = NULL;
		}
	}
}

static const struct wl_callback_listener frame_listener;

static void
paint(struct probe *probe)
{
	for (int index = 0; index < BUFFERS; index++) {
		struct shm_buffer *buffer = &probe->buffers[index];
		if (buffer->busy) {
			continue;
		}
		memset(buffer->data, probe->shade, buffer->size);
		buffer->busy = true;
		wl_surface_attach(probe->surface, buffer->buffer, 0, 0);
		wl_surface_damage_buffer(probe->surface, 0, 0, probe->animation_width, probe->animation_height);
		break;
	}
	probe->frame = wl_surface_frame(probe->surface);
	wl_callback_add_listener(probe->frame, &frame_listener, probe);
	wl_surface_commit(probe->surface);
}

static void
handle_frame(void *data, struct wl_callback *callback, uint32_t time)
{
	struct probe *probe = data;
	wl_callback_destroy(callback);
	probe->frame = NULL;
	if (!probe->animating) {
		return;
	}
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	emit(probe, "frame %lld", (long long) now.tv_sec * 1000000000LL + now.tv_nsec);
	probe->shade += 4;
	paint(probe);
}

static const struct wl_callback_listener frame_listener = {
	.done = handle_frame,
};

static void
stop_animation(struct probe *probe)
{
	probe->animating = false;
	if (probe->frame) {
		wl_callback_destroy(probe->frame);
		probe->frame = NULL;
	}
	destroy_animation_buffers(probe);
}

static void
handle_xdg_surface_configure(void *data, struct xdg_surface *xdg_surface, uint32_t serial)
{
	struct probe *probe = data;
	xdg_surface_ack_configure(xdg_surface, serial);
	int width = probe->configured_width > 0 ? probe->configured_width : probe->width;
	int height = probe->configured_height > 0 ? probe->configured_height : probe->height;
	struct wl_buffer *buffer = create_buffer(probe, width, height);
	wl_surface_attach(probe->surface, buffer, 0, 0);
	wl_surface_damage_buffer(probe->surface, 0, 0, width, height);
	wl_surface_commit(probe->surface);
	emit(probe, "mapped %d %d", width, height);
}

static const struct xdg_surface_listener xdg_surface_listener = {
	.configure = handle_xdg_surface_configure,
};

static void
handle_toplevel_configure(void *data, struct xdg_toplevel *toplevel, int32_t width, int32_t height,
			  struct wl_array *states)
{
	struct probe *probe = data;
	probe->configured_width = width;
	probe->configured_height = height;
	char text[128] = "";
	uint32_t *state;
	wl_array_for_each (state, states) {
		if (*state == XDG_TOPLEVEL_STATE_MAXIMIZED) {
			strcat(text, " maximized");
		} else if (*state == XDG_TOPLEVEL_STATE_ACTIVATED) {
			strcat(text, " activated");
		} else if (*state == XDG_TOPLEVEL_STATE_FULLSCREEN) {
			strcat(text, " fullscreen");
		}
	}
	emit(probe, "configure %d %d%s", width, height, text);
}

static void
handle_toplevel_close(void *data, struct xdg_toplevel *toplevel)
{
	emit(data, "close");
}

static const struct xdg_toplevel_listener toplevel_listener = {
	.configure = handle_toplevel_configure,
	.close = handle_toplevel_close,
};

static void
handle_ping(void *data, struct xdg_wm_base *wm_base, uint32_t serial)
{
	xdg_wm_base_pong(wm_base, serial);
}

static const struct xdg_wm_base_listener wm_base_listener = {
	.ping = handle_ping,
};

static void
handle_keymap(void *data, struct wl_keyboard *keyboard, uint32_t format, int32_t fd, uint32_t size)
{
	close(fd);
}

static void
handle_keyboard_enter(void *data, struct wl_keyboard *keyboard, uint32_t serial, struct wl_surface *surface,
		      struct wl_array *keys)
{
	emit(data, "keyboard-enter");
}

static void
handle_keyboard_leave(void *data, struct wl_keyboard *keyboard, uint32_t serial, struct wl_surface *surface)
{
	emit(data, "keyboard-leave");
}

static void
handle_key(void *data, struct wl_keyboard *keyboard, uint32_t serial, uint32_t time, uint32_t key, uint32_t state)
{
}

static void
handle_modifiers(void *data, struct wl_keyboard *keyboard, uint32_t serial, uint32_t depressed, uint32_t latched,
		 uint32_t locked, uint32_t group)
{
}

static void
handle_repeat_info(void *data, struct wl_keyboard *keyboard, int32_t rate, int32_t delay)
{
}

static const struct wl_keyboard_listener keyboard_listener = {
	.keymap = handle_keymap,
	.enter = handle_keyboard_enter,
	.leave = handle_keyboard_leave,
	.key = handle_key,
	.modifiers = handle_modifiers,
	.repeat_info = handle_repeat_info,
};

static void
handle_touch_down(void *data, struct wl_touch *touch, uint32_t serial, uint32_t time, struct wl_surface *surface,
		  int32_t id, wl_fixed_t x, wl_fixed_t y)
{
	emit(data, "touch-down %d %d %d", id, wl_fixed_to_int(x), wl_fixed_to_int(y));
}

static void
handle_touch_up(void *data, struct wl_touch *touch, uint32_t serial, uint32_t time, int32_t id)
{
	emit(data, "touch-up %d", id);
}

static void
handle_touch_motion(void *data, struct wl_touch *touch, uint32_t time, int32_t id, wl_fixed_t x, wl_fixed_t y)
{
	emit(data, "touch-motion %d %d %d", id, wl_fixed_to_int(x), wl_fixed_to_int(y));
}

static void
handle_touch_frame(void *data, struct wl_touch *touch)
{
}

static void
handle_touch_cancel(void *data, struct wl_touch *touch)
{
	emit(data, "touch-cancel");
}

static void
handle_touch_shape(void *data, struct wl_touch *touch, int32_t id, wl_fixed_t major, wl_fixed_t minor)
{
}

static void
handle_touch_orientation(void *data, struct wl_touch *touch, int32_t id, wl_fixed_t orientation)
{
}

static const struct wl_touch_listener touch_listener = {
	.down = handle_touch_down,
	.up = handle_touch_up,
	.motion = handle_touch_motion,
	.frame = handle_touch_frame,
	.cancel = handle_touch_cancel,
	.shape = handle_touch_shape,
	.orientation = handle_touch_orientation,
};

static void
handle_capabilities(void *data, struct wl_seat *seat, uint32_t capabilities)
{
	struct probe *probe = data;
	if ((capabilities & WL_SEAT_CAPABILITY_KEYBOARD) && !probe->keyboard) {
		probe->keyboard = wl_seat_get_keyboard(seat);
		wl_keyboard_add_listener(probe->keyboard, &keyboard_listener, probe);
	}
	if ((capabilities & WL_SEAT_CAPABILITY_TOUCH) && !probe->touch) {
		probe->touch = wl_seat_get_touch(seat);
		wl_touch_add_listener(probe->touch, &touch_listener, probe);
	}
}

static void
handle_seat_name(void *data, struct wl_seat *seat, const char *name)
{
}

static const struct wl_seat_listener seat_listener = {
	.capabilities = handle_capabilities,
	.name = handle_seat_name,
};

static void
handle_global(void *data, struct wl_registry *registry, uint32_t name, const char *interface, uint32_t version)
{
	struct probe *probe = data;
	if (strcmp(interface, wl_compositor_interface.name) == 0) {
		probe->compositor = wl_registry_bind(registry, name, &wl_compositor_interface, 4);
	} else if (strcmp(interface, wl_shm_interface.name) == 0) {
		probe->shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
	} else if (strcmp(interface, xdg_wm_base_interface.name) == 0) {
		probe->wm_base = wl_registry_bind(registry, name, &xdg_wm_base_interface, 1);
		xdg_wm_base_add_listener(probe->wm_base, &wm_base_listener, probe);
	} else if (strcmp(interface, wl_seat_interface.name) == 0) {
		probe->seat = wl_registry_bind(registry, name, &wl_seat_interface, 5);
		wl_seat_add_listener(probe->seat, &seat_listener, probe);
	}
}

static void
handle_global_remove(void *data, struct wl_registry *registry, uint32_t name)
{
}

static const struct wl_registry_listener registry_listener = {
	.global = handle_global,
	.global_remove = handle_global_remove,
};

static void
map(struct probe *probe)
{
	probe->configured_width = 0;
	probe->configured_height = 0;
	probe->surface = wl_compositor_create_surface(probe->compositor);
	probe->xdg_surface = xdg_wm_base_get_xdg_surface(probe->wm_base, probe->surface);
	xdg_surface_add_listener(probe->xdg_surface, &xdg_surface_listener, probe);
	probe->toplevel = xdg_surface_get_toplevel(probe->xdg_surface);
	xdg_toplevel_add_listener(probe->toplevel, &toplevel_listener, probe);
	xdg_toplevel_set_app_id(probe->toplevel, probe->name);
	wl_surface_commit(probe->surface);
}

static void
destroy(struct probe *probe)
{
	stop_animation(probe);
	xdg_toplevel_destroy(probe->toplevel);
	xdg_surface_destroy(probe->xdg_surface);
	wl_surface_destroy(probe->surface);
	probe->toplevel = NULL;
	probe->xdg_surface = NULL;
	probe->surface = NULL;
	wl_display_roundtrip(probe->display);
	emit(probe, "destroyed");
}

static bool
run_command(struct probe *probe, const char *command)
{
	if (strcmp(command, "sync") == 0) {
		wl_display_roundtrip(probe->display);
		emit(probe, "synced");
	} else if (strcmp(command, "destroy") == 0 && probe->surface) {
		destroy(probe);
	} else if (strcmp(command, "map") == 0 && !probe->surface) {
		map(probe);
	} else if (strcmp(command, "animate") == 0 && probe->surface && !probe->animating) {
		create_animation_buffers(probe, probe->configured_width > 0 ? probe->configured_width : probe->width,
					 probe->configured_height > 0 ? probe->configured_height : probe->height);
		probe->animating = true;
		paint(probe);
	} else if (strcmp(command, "stop") == 0 && probe->animating) {
		stop_animation(probe);
	} else if (strcmp(command, "quit") == 0) {
		return false;
	}
	return true;
}

int
main(int argc, char *argv[])
{
	if (argc != 4) {
		fprintf(stderr, "usage: %s NAME WIDTH HEIGHT\n", argv[0]);
		return 2;
	}
	struct probe probe = {.name = argv[1], .width = atoi(argv[2]), .height = atoi(argv[3])};
	probe.display = wl_display_connect(NULL);
	if (!probe.display) {
		fprintf(stderr, "no Wayland display\n");
		return 1;
	}
	struct wl_registry *registry = wl_display_get_registry(probe.display);
	wl_registry_add_listener(registry, &registry_listener, &probe);
	wl_display_roundtrip(probe.display);
	if (!probe.compositor || !probe.shm || !probe.wm_base) {
		fprintf(stderr, "missing globals\n");
		return 1;
	}
	wl_display_roundtrip(probe.display);
	map(&probe);

	char line[64];
	size_t length = 0;
	bool running = true;
	while (running) {
		wl_display_flush(probe.display);
		struct pollfd fds[2] = {
			{.fd = wl_display_get_fd(probe.display), .events = POLLIN},
			{.fd = STDIN_FILENO, .events = POLLIN},
		};
		while (wl_display_prepare_read(probe.display) != 0) {
			wl_display_dispatch_pending(probe.display);
		}
		wl_display_flush(probe.display);
		if (poll(fds, 2, -1) < 0 && errno != EINTR) {
			wl_display_cancel_read(probe.display);
			break;
		}
		if (fds[0].revents & POLLIN) {
			wl_display_read_events(probe.display);
		} else {
			wl_display_cancel_read(probe.display);
		}
		if (wl_display_dispatch_pending(probe.display) < 0) {
			break;
		}
		if (fds[1].revents & (POLLIN | POLLHUP)) {
			char character;
			ssize_t count = read(STDIN_FILENO, &character, 1);
			if (count <= 0) {
				break;
			}
			if (character != '\n') {
				if (length < sizeof(line) - 1) {
					line[length++] = character;
				}
				continue;
			}
			line[length] = '\0';
			length = 0;
			running = run_command(&probe, line);
		}
	}
	return 0;
}
