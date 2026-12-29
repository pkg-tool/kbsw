/* There is no systemd user unit in the test namespace. Mutter 46 can
 * start Xwayland without one, but treats a missing cgroup mount as a
 * fatal error. Report the actual unmanaged state to the test shell. */
#include <errno.h>
#include <sys/types.h>

int sd_pid_get_user_unit(pid_t pid, char **unit) {
    (void)pid;
    (void)unit;
    return -ENODATA;
}
