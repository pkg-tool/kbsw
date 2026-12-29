/* Local-only device fixture. Bubblewrap supplies ordinary FIFOs in an isolated
   /dev. Only the two test FIFOs support requests, all other fds use the kernel. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <linux/input.h>
#include <linux/uinput.h>
#include <stdarg.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
static int pipe_matches(int fd, const char *path) {
    struct stat a, b;
    return fstat(fd, &a) == 0 && S_ISFIFO(a.st_mode) && stat(path, &b) == 0 &&
           a.st_dev == b.st_dev && a.st_ino == b.st_ino;
}
static void add(unsigned char *p, size_t n, unsigned code) {
    if (code / 8 < n)
        p[code / 8] |= 1U << (code % 8);
}
int ioctl(int fd, unsigned long req, ...) {
    va_list ap;
    va_start(ap, req);
    unsigned long arg =
        (req == UI_DEV_CREATE || req == UI_DEV_DESTROY) ? 0 : va_arg(ap, unsigned long);
    va_end(ap);
    if (_IOC_TYPE(req) == 'U' && pipe_matches(fd, "/dev/uinput")) {
        switch (req) {
        case UI_SET_EVBIT:
            return arg == EV_KEY ? 0 : -1;
        case UI_SET_KEYBIT:
            return arg > 0 && arg < 128 ? 0 : -1;
        case UI_DEV_SETUP:
            return strcmp(((struct uinput_setup *)arg)->name, "kbd53-virtual-keyboard") == 0 ? 0
                                                                                             : -1;
        case UI_DEV_CREATE:
        case UI_DEV_DESTROY:
            return 0;
        }
    }
    if (_IOC_TYPE(req) == 'E' && pipe_matches(fd, "/dev/input/event0")) {
        size_t n = _IOC_SIZE(req);
        unsigned char *p = (unsigned char *)arg;
        if (req == EVIOCGNAME(n)) {
            const char *name = "Isolated keyboard";
            size_t len = strlen(name) + 1;
            memcpy(p, name, n < len ? n : len);
            return n < len ? n : len;
        }
        if (req == EVIOCGBIT(0, n)) {
            memset(p, 0, n);
            add(p, n, EV_KEY);
            add(p, n, EV_REL);
            return n;
        }
        if (req == EVIOCGBIT(EV_REL, n)) {
            memset(p, 0, n);
            add(p, n, REL_X);
            add(p, n, REL_Y);
            return n;
        }
        if (req == EVIOCGBIT(EV_KEY, n)) {
            memset(p, 0, n);
            for (unsigned k = 1; k < 128; k++)
                add(p, n, k);
            add(p, n, BTN_LEFT);
            return n;
        }
        if (req == EVIOCGKEY(n)) {
            /* An evdev open starts a new event queue. A FIFO keeps unconsumed
               bytes even if the driver was the only endpoint while locked. */
            int flags = fcntl(fd, F_GETFL);
            if (flags != -1 && (flags & O_NONBLOCK)) {
                struct input_event events[64];
                while (read(fd, events, sizeof(events)) > 0) {}
            }
            memset(p, 0, n);
            return n;
        }
        if (req == EVIOCSMASK)
            return 0;
    }
    return syscall(SYS_ioctl, fd, req, arg);
}
