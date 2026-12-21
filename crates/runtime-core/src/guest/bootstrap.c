#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

static void pair_readers(void) {
    const char *paths[] = {"/dev/input/wl_tablet_events", "/dev/input/wl_pointer_events",
                           "/dev/input/wl_keyboard_events"};
    // init opens these FIFOs synchronously before the first Wayland events.
    for (int i = 0; i < 600; ++i) {
        for (int j = 0; j < 3; ++j) {
            int fd = open(paths[j], O_WRONLY | O_NONBLOCK | O_NOFOLLOW);
            if (fd >= 0) close(fd);
        }
        usleep(50000);
    }
}

int main(void) {
    if (getpid() != 1 || syscall(SYS_pivot_root, ".", "mnt/old_root") ||
        chdir("/") || umount2("/mnt/old_root", MNT_DETACH) || rmdir("/mnt/old_root") ||
        prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) {
        perror("isolating Android");
        return 1;
    }
    clearenv();
    setenv("PATH", "/system/bin:/system/xbin:/product/bin:/vendor/bin", 1);
    setenv("XDG_RUNTIME_DIR", "/run/user/1000", 1);
    setenv("WAYLAND_DISPLAY", "wayland-0", 1);
    pid_t post = fork();
    if (post < 0) return 2;
    if (!post) {
        for (int i = 0; i < 120 && access("/apex/com.android.runtime/bin/linker64", X_OK); i++)
            sleep(1);
        if (!fork()) {
            pair_readers();
            _exit(0);
        }
        execl("/system/bin/sh", "sh", "-ec",
              "until [ \"$(getprop apexd.status)\" = ready ]; do sleep 1; done\n"
              "/apex/com.android.runtime/bin/linkerconfig --target /linkerconfig\n"
              "for svc in vendor.sensors-hal-1-0 vendor.hwcomposer-2-1 surfaceflinger zygote; "
              "do setprop ctl.restart \"$svc\"; done", (char *)NULL);
    } else {
        execl("/system/bin/init", "/system/bin/init", "second_stage", (char *)NULL);
    }
    perror("Android exec");
    return 3;
}
