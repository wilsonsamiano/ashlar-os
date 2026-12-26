/*
 * ashlar-gestures.c — Ultra-light (<2 MB RSS) Ashlar OS touchscreen gesture daemon
 * for Ashlar OS (Surface Go 2 + Wayfire + wlr-randr).
 *
 * Ashlar OS Touch Edge Choreography:
 *   - Right edge swipe in                 -> Ashlar Side Rail + Bottom-Left HUD
 *   - Left edge swipe in                  -> Ashlar Open-Window Switcher (Hold & Drag to Snap)
 *   - Top edge drag straight down (>38%)  -> Close active window
 *   - Top edge drag down & veer Left      -> Snap active window Left (Wayfire crossfade)
 *   - Top edge drag down & veer Right     -> Snap active window Right (Wayfire crossfade)
 *   - Bottom edge quick swipe up          -> Toggle KeyboardPOP
 *   - Bottom edge swipe up & hold (>280ms)-> Toggle Tile Home
 *   Side panels, and the window pulled down from the top edge, follow the finger: positions
 *   stream to ashlar-shell while the swipe is in progress.
 *   - 3+ fingers swipe left / right       -> Live 3D window switcher (Alt+Tab / Alt+Shift+Tab)
 *
 * Portrait Game Mode Guard ($XDG_RUNTIME_DIR/ashlar-gamemode exists):
 *   - Suppresses 1-finger edge swipes so telescoping controller thumbs never misfire.
 *   - 2-finger swipe in from right edge summons Side Rail.
 *
 * Build (baseline x86-64, safe for Pentium Gold 4425Y — NO AVX/AVX2):
 *   gcc -O2 -Wall -Wextra -march=x86-64 -mtune=generic \
 *       -mno-avx -mno-avx2 -mno-fma -mno-bmi -mno-bmi2 -mno-lzcnt \
 *       -o /usr/local/bin/ashlar-gestures /usr/src/ashlar/ashlar-gestures.c
 */

#define _GNU_SOURCE
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/input.h>
#include <math.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <sys/time.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MAX_DEVS 8
#define MAX_SLOTS 16

#define EDGE 0.055
#define EDGE_TRAVEL 0.12
#define TOP_CLOSE_TRAVEL 0.38
#define HOLD_MS 280.0
#define MULTI_TRAVEL 0.14
#define SIDEWAYS_RATIO 1.4
#define COOLDOWN_MS 420.0
#define DRAG_START 0.012
#define PULL_START 0.006 /* sooner than an app starts moving its own window by the title bar */

typedef struct {
    bool active;
    bool has_rx, has_ry, has_start;
    double rx, ry;
    double sx0, sy0;
    double sx, sy;
    double t0_ms;
} TouchSlot;

typedef struct {
    int fd;
    int min_x, max_x;
    int min_y, max_y;
    int cur_slot;
    int max_fingers;
    int transform_deg;
    const char *drag;      /* "rail", "switcher" or "window" while it follows the finger */
    double drag_x, drag_t; /* last sample, for the release velocity */
    double drag_v;
    TouchSlot slots[MAX_SLOTS];
} TouchDev;

static volatile sig_atomic_t g_running = 1;

static void on_sig(int sig) {
    (void)sig;
    g_running = 0;
}

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

static void get_runtime_dir(char *buf, size_t sz) {
    const char *env = getenv("XDG_RUNTIME_DIR");
    if (env && env[0]) {
        snprintf(buf, sz, "%s", env);
    } else {
        snprintf(buf, sz, "/run/user/%u", (unsigned)getuid());
    }
}

static bool gamemode_active(void) {
    char path[512];
    char rt[256];
    get_runtime_dir(rt, sizeof(rt));
    snprintf(path, sizeof(path), "%s/ashlar-gamemode", rt);
    return access(path, F_OK) == 0;
}

/* True while the process named in $XDG_RUNTIME_DIR/<name> is alive. */
static bool pid_file_alive(const char *name) {
    char path[512];
    char rt[256];
    get_runtime_dir(rt, sizeof(rt));
    snprintf(path, sizeof(path), "%s/%s", rt, name);
    FILE *f = fopen(path, "r");
    if (!f) return false;
    int pid = 0;
    int n = fscanf(f, "%d", &pid);
    fclose(f);
    return n == 1 && pid > 0 && kill((pid_t)pid, 0) == 0;
}

/* Edge swipes must not reach the shell from the lock screen or while the screen is off. */
static bool gestures_blocked(void) {
    return pid_file_alive("ashlar-lock.pid") || pid_file_alive("ashlar-blackout.pid");
}

static int read_transform_deg(void) {
    const char *home = getenv("HOME");
    if (!home || !home[0]) home = "/home/ashlar";
    char path[512];
    snprintf(path, sizeof(path), "%s/.local/state/autorotate/transform", home);
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    char buf[32] = {0};
    if (fgets(buf, sizeof(buf), f)) {
        fclose(f);
        if (strncmp(buf, "90", 2) == 0) return 90;
        if (strncmp(buf, "180", 3) == 0) return 180;
        if (strncmp(buf, "270", 3) == 0) return 270;
        return 0;
    }
    fclose(f);
    return 0;
}

/* Raw panel axes to the upright picture, the same map Wayfire uses.
 * 90° is (1-y, x) and 270° is (y, 1-x). The other pair puts the finger
 * on the opposite corner. */
static void rotate_norm(double rx, double ry, int deg, double *sx, double *sy) {
    switch (deg) {
        case 90:
            *sx = 1.0 - ry;
            *sy = rx;
            break;
        case 180:
            *sx = 1.0 - rx;
            *sy = 1.0 - ry;
            break;
        case 270:
            *sx = ry;
            *sy = 1.0 - rx;
            break;
        default:
            *sx = rx;
            *sy = ry;
            break;
    }
}

static const char *classify_gesture(double sx0, double sy0, double sx, double sy,
                                    double dt_ms, int max_fingers, bool game_mode) {
    double dx = sx - sx0;
    double dy = sy - sy0;
    double adx = fabs(dx);
    double ady = fabs(dy);

    if (game_mode) {
        if (max_fingers == 2 && sx0 >= (1.0 - EDGE * 1.5) && (-dx) >= EDGE_TRAVEL) {
            return "rail";
        }
        return NULL;
    }

    if (max_fingers >= 3) {
        if (adx >= MULTI_TRAVEL && adx >= ady * SIDEWAYS_RATIO) {
            return (dx < 0.0) ? "next-window" : "prev-window";
        }
        return NULL;
    }

    if (max_fingers != 1) return NULL;

    /* Right edge swipe in -> Ashlar Side Rail */
    if (sx0 >= (1.0 - EDGE) && (-dx) >= EDGE_TRAVEL && adx > ady) {
        return "rail";
    }

    /* Left edge swipe in -> Ashlar Open-Window Switcher */
    if (sx0 <= EDGE && dx >= EDGE_TRAVEL && adx > ady) {
        return "switcher";
    }

    /* Top edge drag down -> Close (straight down) or Snap Left/Right (veer) */
    if (sy0 <= EDGE && dy >= 0.18) {
        if (dy >= TOP_CLOSE_TRAVEL && sx >= 0.25 && sx <= 0.75) {
            return "close-active";
        }
        if (sx < 0.30) {
            return "snap-left";
        }
        if (sx > 0.70) {
            return "snap-right";
        }
    }

    /* Bottom edge swipe up -> KeyboardPOP (quick) or Tile Home (hold) */
    if (sy0 >= (1.0 - EDGE) && (-dy) >= EDGE_TRAVEL && ady > adx) {
        return (dt_ms >= HOLD_MS) ? "home" : "keyboard";
    }

    return NULL;
}

static void spawn_cmd(const char *cmd) {
    pid_t pid = fork();
    if (pid == 0) {
        setsid();
        int devnull = open("/dev/null", O_RDWR);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            dup2(devnull, STDOUT_FILENO);
            dup2(devnull, STDERR_FILENO);
            if (devnull > 2) close(devnull);
        }
        execl("/bin/bash", "bash", "-lc", cmd, (char *)NULL);
        _exit(127);
    }
}

static bool try_shell_ipc(const char *surface, const char *action) {
    char rt[256];
    get_runtime_dir(rt, sizeof(rt));
    char full[512];
    snprintf(full, sizeof(full), "%s/ashlar-shell.sock", rt);
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    if (strlen(full) >= sizeof(addr.sun_path)) return false;

    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return false;
    addr.sun_family = AF_UNIX;
    memcpy(addr.sun_path, full, strlen(full) + 1);

    struct timeval tv = { .tv_sec = 0, .tv_usec = 250000 };
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return false;
    }
    char msg[160];
    int n = snprintf(msg, sizeof(msg), "{\"surface\":\"%s\",\"action\":\"%s\",\"args\":[]}\n", surface, action);
    bool ok = false;
    if (n > 0 && send(fd, msg, (size_t)n, MSG_NOSIGNAL) == n) {
        char resp[64] = {0};
        ssize_t r = recv(fd, resp, sizeof(resp) - 1, 0);
        if (r >= 2 && strncmp(resp, "ok", 2) == 0) ok = true;
        /* Timed out: the shell has the command and is only slow, so do not open a second copy. */
        else if (r < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) ok = true;
    }
    close(fd);
    return ok;
}

/* Tell ashlar-shell where the finger is. Never blocks; false when the shell is not listening. */
static bool send_drag(const char *surface, const char *phase, double dist, double vel) {
    static int fd = -1;
    if (fd < 0) fd = socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) return false;
    char rt[256];
    get_runtime_dir(rt, sizeof(rt));
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (snprintf(addr.sun_path, sizeof(addr.sun_path), "%.80s/ashlar-drag.sock", rt) <= 0) return false;
    char msg[96];
    int n = snprintf(msg, sizeof(msg), "%s %s %.5f %.3f", surface, phase, dist, vel);
    return sendto(fd, msg, (size_t)n, 0, (struct sockaddr *)&addr, sizeof(addr)) == n;
}

/* The active window hangs from a finger that came in from the top edge. Its messages carry y and x. */
static void track_window(TouchDev *d, const TouchSlot *s, int fingers) {
    if (!d->drag) {
        double in = s->sy - s->sy0;
        if (fingers != 1 || d->max_fingers != 1 || s->sy0 > EDGE) return;
        if (in < PULL_START || in < fabs(s->sx - s->sx0) || gamemode_active() || gestures_blocked()) return;
        if (!send_drag("window", "begin", s->sy0, s->sx0)) return;
        d->drag = "window";
    }
    send_drag("window", "move", s->sy, s->sx);
}

/* Called for every touch frame: starts, moves or ends whatever follows the finger. */
static void track_drag(TouchDev *d, const TouchSlot *s, int fingers) {
    double now = now_ms();
    if (d->drag ? strcmp(d->drag, "window") == 0 : (s->sy0 <= EDGE && s->sx0 > EDGE && s->sx0 < 1.0 - EDGE)) {
        track_window(d, s, fingers);
        return;
    }
    bool right = d->drag ? strcmp(d->drag, "rail") == 0 : s->sx0 >= 1.0 - EDGE;
    double dist = right ? 1.0 - s->sx : s->sx;
    if (!d->drag) {
        double in = right ? s->sx0 - s->sx : s->sx - s->sx0;
        if (fingers != 1 || d->max_fingers != 1 || (!right && s->sx0 > EDGE)) return;
        if (in < DRAG_START || in < fabs(s->sy - s->sy0) || gamemode_active() || gestures_blocked()) return;
        const char *surface = right ? "rail" : "switcher";
        if (!send_drag(surface, "begin", dist, 0.0)) return;
        d->drag = surface;
        d->drag_v = 0.0;
    } else {
        if (now > d->drag_t) {
            double v = (dist - d->drag_x) / (now - d->drag_t) * 1000.0;
            d->drag_v = 0.6 * d->drag_v + 0.4 * v;
        }
        send_drag(d->drag, "move", dist, d->drag_v);
    }
    d->drag_x = dist;
    d->drag_t = now;
}

static void dispatch_action(const char *action) {
    if (!action) return;
    if (strcmp(action, "rail") == 0) {
        if (!try_shell_ipc("rail", "toggle")) spawn_cmd("/usr/local/bin/ashlar-rail toggle");
    } else if (strcmp(action, "switcher") == 0) {
        if (!try_shell_ipc("switcher", "toggle")) spawn_cmd("/usr/local/bin/ashlar-switcher toggle");
    } else if (strcmp(action, "home") == 0) {
        if (!try_shell_ipc("home", "toggle")) spawn_cmd("/usr/local/bin/ashlar-home toggle");
    } else if (strcmp(action, "keyboard") == 0) {
        if (!try_shell_ipc("home", "edge-up")) spawn_cmd("/usr/local/bin/keyboardpop toggle");
    } else if (strcmp(action, "close-active") == 0) {
        if (!try_shell_ipc("window", "close")) {
            spawn_cmd("/usr/local/bin/ashlar-toplevel close-active || /usr/local/bin/ashlar-ctl key alt+F4");
        }
    } else if (strcmp(action, "snap-left") == 0) {
        if (!try_shell_ipc("window", "left")) spawn_cmd("/usr/local/bin/ashlar-ctl snap left");
    } else if (strcmp(action, "snap-right") == 0) {
        if (!try_shell_ipc("window", "right")) spawn_cmd("/usr/local/bin/ashlar-ctl snap right");
    } else if (strcmp(action, "next-window") == 0) {
        spawn_cmd("/usr/local/bin/ashlar-ctl key alt+Tab");
    } else if (strcmp(action, "prev-window") == 0) {
        spawn_cmd("/usr/local/bin/ashlar-ctl key alt+shift+Tab");
    }
}

static bool is_touchscreen_dev(const char *ev_path, const char *ev_name) {
    struct stat st;
    if (stat(ev_path, &st) == 0) {
        char udev_path[128];
        snprintf(udev_path, sizeof(udev_path), "/run/udev/data/c%u:%u",
                 major(st.st_rdev), minor(st.st_rdev));
        FILE *f = fopen(udev_path, "r");
        if (f) {
            char line[256];
            while (fgets(line, sizeof(line), f)) {
                if (strstr(line, "E:ID_INPUT_TOUCHSCREEN=1")) {
                    fclose(f);
                    return true;
                }
            }
            fclose(f);
        }
    }
    char sys_path[512];
    snprintf(sys_path, sizeof(sys_path), "/sys/class/input/%s/device/name", ev_name);
    FILE *sf = fopen(sys_path, "r");
    if (!sf) return false;
    char name[256] = {0};
    if (fgets(name, sizeof(name), sf)) {
        fclose(sf);
        for (char *p = name; *p; ++p) *p = (char)tolower((unsigned char)*p);
        if (strstr(name, "ipts") || strstr(name, "touchscreen") ||
            strstr(name, "elan") || strstr(name, "goodix") || strstr(name, "surface")) {
            return true;
        }
        return false;
    }
    fclose(sf);
    return false;
}

static int open_touchscreens(TouchDev *devs, int max_devs) {
    DIR *d = opendir("/dev/input");
    if (!d) return 0;
    int count = 0;
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL && count < max_devs) {
        if (strncmp(ent->d_name, "event", 5) != 0) continue;
        char path[512];
        snprintf(path, sizeof(path), "/dev/input/%s", ent->d_name);
        if (!is_touchscreen_dev(path, ent->d_name)) continue;

        int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        if (fd < 0) continue;

        struct input_absinfo ax, ay;
        if (ioctl(fd, EVIOCGABS(ABS_MT_POSITION_X), &ax) == 0 &&
            ioctl(fd, EVIOCGABS(ABS_MT_POSITION_Y), &ay) == 0 &&
            ax.maximum > ax.minimum && ay.maximum > ay.minimum) {
            memset(&devs[count], 0, sizeof(TouchDev));
            devs[count].fd = fd;
            devs[count].min_x = ax.minimum;
            devs[count].max_x = ax.maximum;
            devs[count].min_y = ay.minimum;
            devs[count].max_y = ay.maximum;
            count++;
        } else {
            close(fd);
        }
    }
    closedir(d);
    return count;
}

static int open_replay(TouchDev *devs) {
    memset(&devs[0], 0, sizeof(TouchDev));
    devs[0].fd = STDIN_FILENO;
    devs[0].max_x = devs[0].max_y = 10000;
    return 1;
}

static int count_active_slots(const TouchDev *dev) {
    int n = 0;
    for (int i = 0; i < MAX_SLOTS; ++i) {
        if (dev->slots[i].active) n++;
    }
    return n;
}

static double clamp01(double v) {
    if (v < 0.0) return 0.0;
    if (v > 1.0) return 1.0;
    return v;
}

int main(int argc, char **argv) {
    /* Unit-test hook: --test-eval sx0 sy0 sx sy dt_ms max_fingers gamemode [transform_deg] */
    if (argc >= 9 && strcmp(argv[1], "--test-eval") == 0) {
        double rx0 = atof(argv[2]), ry0 = atof(argv[3]);
        double rx1 = atof(argv[4]), ry1 = atof(argv[5]);
        double dt = atof(argv[6]);
        int fingers = atoi(argv[7]);
        bool gm = atoi(argv[8]) != 0;
        int deg = (argc >= 10) ? atoi(argv[9]) : 0;
        double sx0, sy0, sx1, sy1;
        rotate_norm(rx0, ry0, deg, &sx0, &sy0);
        rotate_norm(rx1, ry1, deg, &sx1, &sy1);
        const char *act = classify_gesture(sx0, sy0, sx1, sy1, dt, fingers, gm);
        printf("%s\n", act ? act : "none");
        return 0;
    }

    signal(SIGTERM, on_sig);
    signal(SIGINT, on_sig);
    signal(SIGCHLD, SIG_IGN);

    /* Test hook: --replay reads raw input_event records (axes 0..10000) from stdin */
    bool replay = argc >= 2 && strcmp(argv[1], "--replay") == 0;
    double last_fire = 0.0;

    while (g_running) {
        TouchDev devs[MAX_DEVS];
        int ndevs = replay ? open_replay(devs) : open_touchscreens(devs, MAX_DEVS);
        if (ndevs == 0) {
            sleep(3);
            continue;
        }

        struct pollfd pfds[MAX_DEVS];
        for (int i = 0; i < ndevs; ++i) {
            pfds[i].fd = devs[i].fd;
            pfds[i].events = POLLIN;
        }

        bool dev_error = false;
        while (g_running && !dev_error) {
            int pr = poll(pfds, (nfds_t)ndevs, 2000);
            if (pr <= 0) continue;

            for (int i = 0; i < ndevs; ++i) {
                if (pfds[i].revents & (POLLERR | POLLHUP | POLLNVAL)) {
                    dev_error = true;
                    break;
                }
                if (!(pfds[i].revents & POLLIN)) continue;

                struct input_event evs[64];
                ssize_t nbytes = read(devs[i].fd, evs, sizeof(evs));
                if (nbytes <= 0) {
                    if (errno != EAGAIN && errno != EINTR) dev_error = true;
                    continue;
                }
                int nev = (int)(nbytes / (ssize_t)sizeof(struct input_event));
                TouchDev *d = &devs[i];

                for (int k = 0; k < nev; ++k) {
                    struct input_event *e = &evs[k];
                    if (e->type == EV_ABS) {
                        if (e->code == ABS_MT_SLOT) {
                            if (e->value >= 0 && e->value < MAX_SLOTS) d->cur_slot = e->value;
                        } else if (e->code == ABS_MT_TRACKING_ID) {
                            TouchSlot *s = &d->slots[d->cur_slot];
                            if (e->value == -1) {
                                TouchSlot finished = *s;
                                memset(s, 0, sizeof(*s));
                                if (d->drag && strcmp(d->drag, "window") == 0) {
                                    const char *act = classify_gesture(
                                        finished.sx0, finished.sy0, finished.sx, finished.sy,
                                        now_ms() - finished.t0_ms, d->max_fingers, gamemode_active());
                                    d->drag = NULL;
                                    last_fire = now_ms();
                                    if (act && !gestures_blocked()) dispatch_action(act);
                                    else send_drag("window", "cancel", finished.sy, finished.sx);
                                    if (count_active_slots(d) == 0) d->max_fingers = 0;
                                } else if (d->drag) {
                                    /* A finger that rested before lifting has no fling left in it */
                                    double v = (now_ms() - d->drag_t > 80.0) ? 0.0 : d->drag_v;
                                    send_drag(d->drag, "end", d->drag_x, v);
                                    d->drag = NULL;
                                    last_fire = now_ms();
                                    if (count_active_slots(d) == 0) d->max_fingers = 0;
                                } else if (finished.active && count_active_slots(d) == 0) {
                                    double now = now_ms();
                                    if (finished.has_start && (now - last_fire) >= COOLDOWN_MS) {
                                        const char *act = classify_gesture(
                                            finished.sx0, finished.sy0,
                                            finished.sx, finished.sy,
                                            now - finished.t0_ms,
                                            d->max_fingers,
                                            gamemode_active()
                                        );
                                        if (act && !gestures_blocked()) {
                                            last_fire = now;
                                            dispatch_action(act);
                                        }
                                    }
                                    d->max_fingers = 0;
                                }
                            } else {
                                if (count_active_slots(d) == 0) {
                                    d->transform_deg = read_transform_deg();
                                }
                                memset(s, 0, sizeof(*s));
                                s->active = true;
                                s->t0_ms = now_ms();
                                int cur_n = count_active_slots(d);
                                if (cur_n > d->max_fingers) d->max_fingers = cur_n;
                            }
                        } else if (e->code == ABS_MT_POSITION_X) {
                            TouchSlot *s = &d->slots[d->cur_slot];
                            if (s->active) {
                                s->rx = clamp01((double)(e->value - d->min_x) / (double)(d->max_x - d->min_x));
                                s->has_rx = true;
                            }
                        } else if (e->code == ABS_MT_POSITION_Y) {
                            TouchSlot *s = &d->slots[d->cur_slot];
                            if (s->active) {
                                s->ry = clamp01((double)(e->value - d->min_y) / (double)(d->max_y - d->min_y));
                                s->has_ry = true;
                            }
                        }
                    } else if (e->type == EV_SYN && e->code == SYN_REPORT) {
                        int deg = d->transform_deg;
                        for (int j = 0; j < MAX_SLOTS; ++j) {
                            TouchSlot *s = &d->slots[j];
                            if (s->active && s->has_rx && s->has_ry) {
                                double sx, sy;
                                rotate_norm(s->rx, s->ry, deg, &sx, &sy);
                                if (!s->has_start) {
                                    s->sx0 = sx;
                                    s->sy0 = sy;
                                    s->has_start = true;
                                }
                                s->sx = sx;
                                s->sy = sy;
                                track_drag(d, s, count_active_slots(d));
                            }
                        }
                    }
                }
            }
        }

        for (int i = 0; i < ndevs; ++i) close(devs[i].fd);
        if (replay) break;
        if (g_running) sleep(1);
    }
    return 0;
}
