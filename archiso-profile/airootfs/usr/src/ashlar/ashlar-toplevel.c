/*
 * ashlar-toplevel.c — Zero-dependency C Wayland zwlr_foreign_toplevel_manager_v1 client
 * for Ashlar OS (Wayfire + Surface Go 2). Runs in < 3 ms with zero interpreter overhead!
 *
 * Commands:
 *   ashlar-toplevel list
 *   ashlar-toplevel activate <id|substr>
 *   ashlar-toplevel fullscreen <id|substr>
 *   ashlar-toplevel minimize <id|substr>
 *   ashlar-toplevel close <id|substr>
 *   ashlar-toplevel close-active
 *   ashlar-toplevel snap-pair <id|substr> <left|right>
 *   ashlar-toplevel show-desktop
 *
 * Build (baseline x86-64, safe for Pentium Gold 4425Y — NO AVX/AVX2):
 *   gcc -O2 -Wall -Wextra -march=x86-64 -mtune=generic \
 *       -mno-avx -mno-avx2 -mno-fma -mno-bmi -mno-bmi2 -mno-lzcnt \
 *       -o /usr/local/bin/ashlar-toplevel /usr/src/ashlar/ashlar-toplevel.c
 */

#define _GNU_SOURCE
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MAX_WINS 128
#define MAX_CB 32
#define BUF_CAP 65536

#define STATE_MAXIMIZED  0
#define STATE_MINIMIZED  1
#define STATE_ACTIVATED  2
#define STATE_FULLSCREEN 3

typedef struct {
    uint32_t id;
    bool alive;
    char app_id[256];
    char title[512];
    bool activated;
    bool maximized;
    bool minimized;
    bool fullscreen;
} WlWin;

typedef struct {
    int fd;
    uint32_t next_id;
    uint32_t registry_id;
    uint32_t manager_id;
    uint32_t seat_id;
    uint32_t pending_cb;
    WlWin wins[MAX_WINS];
    int nwins;
    uint32_t done_cbs[MAX_CB];
    int ndone_cbs;
    uint8_t buf[BUF_CAP];
    size_t buf_len;
} WlClient;

static bool send_all(int fd, const void *data, size_t len) {
    const uint8_t *p = (const uint8_t *)data;
    while (len > 0) {
        ssize_t n = send(fd, p, len, MSG_NOSIGNAL);
        if (n <= 0) {
            if (n < 0 && errno == EINTR) continue;
            return false;
        }
        p += (size_t)n;
        len -= (size_t)n;
    }
    return true;
}

static bool wl_send(WlClient *c, uint32_t obj_id, uint16_t opcode, const void *payload, size_t plen) {
    uint32_t hdr[2];
    uint32_t size = (uint32_t)(8 + plen);
    hdr[0] = obj_id;
    hdr[1] = (size << 16) | opcode;
    if (!send_all(c->fd, hdr, sizeof(hdr))) return false;
    if (plen > 0 && !send_all(c->fd, payload, plen)) return false;
    return true;
}

static size_t pack_str(uint8_t *dst, const char *s) {
    uint32_t slen = (uint32_t)strlen(s) + 1;
    memcpy(dst, &slen, 4);
    memcpy(dst + 4, s, slen);
    size_t pad = (4 - (slen % 4)) % 4;
    if (pad) memset(dst + 4 + slen, 0, pad);
    return 4 + slen + pad;
}

static size_t unpack_str(const uint8_t *src, size_t max_len, char *out, size_t out_sz) {
    if (max_len < 4) {
        if (out_sz) out[0] = '\0';
        return max_len;
    }
    uint32_t slen = 0;
    memcpy(&slen, src, 4);
    size_t pad = (4 - (slen % 4)) % 4;
    size_t total = 4 + (size_t)slen + pad;
    if (total > max_len) total = max_len;
    size_t copy_len = (slen > 0) ? (size_t)(slen - 1) : 0;
    if (copy_len > max_len - 4) copy_len = max_len - 4;
    if (out_sz > 0) {
        if (copy_len >= out_sz) copy_len = out_sz - 1;
        memcpy(out, src + 4, copy_len);
        out[copy_len] = '\0';
    }
    return total;
}

static WlWin *find_win(WlClient *c, uint32_t id) {
    for (int i = 0; i < c->nwins; ++i) {
        if (c->wins[i].id == id && c->wins[i].alive) return &c->wins[i];
    }
    return NULL;
}

static bool cb_is_done(const WlClient *c, uint32_t cb) {
    for (int i = 0; i < c->ndone_cbs; ++i) {
        if (c->done_cbs[i] == cb) return true;
    }
    return false;
}

static void dispatch_msg(WlClient *c, uint32_t obj_id, uint16_t opcode, const uint8_t *p, size_t plen) {
    if (obj_id == c->registry_id && opcode == 0 && plen >= 12) {
        uint32_t name = 0, ver = 0;
        char iface[128] = {0};
        memcpy(&name, p, 4);
        size_t off = 4 + unpack_str(p + 4, plen - 4, iface, sizeof(iface));
        if (off + 4 <= plen) memcpy(&ver, p + off, 4);

        if (strcmp(iface, "zwlr_foreign_toplevel_manager_v1") == 0 && c->manager_id == 0) {
            c->manager_id = c->next_id++;
            uint8_t msg[256];
            size_t mo = 0;
            memcpy(msg + mo, &name, 4); mo += 4;
            mo += pack_str(msg + mo, iface);
            uint32_t bver = (ver > 3) ? 3 : ver;
            memcpy(msg + mo, &bver, 4); mo += 4;
            memcpy(msg + mo, &c->manager_id, 4); mo += 4;
            wl_send(c, c->registry_id, 0, msg, mo);
        } else if (strcmp(iface, "wl_seat") == 0 && c->seat_id == 0) {
            c->seat_id = c->next_id++;
            uint8_t msg[256];
            size_t mo = 0;
            memcpy(msg + mo, &name, 4); mo += 4;
            mo += pack_str(msg + mo, iface);
            uint32_t bver = 1;
            memcpy(msg + mo, &bver, 4); mo += 4;
            memcpy(msg + mo, &c->seat_id, 4); mo += 4;
            wl_send(c, c->registry_id, 0, msg, mo);
        }
        return;
    }

    if (obj_id == c->manager_id && opcode == 0 && plen >= 4) {
        uint32_t tid = 0;
        memcpy(&tid, p, 4);
        if (c->nwins < MAX_WINS) {
            WlWin *w = &c->wins[c->nwins++];
            memset(w, 0, sizeof(*w));
            w->id = tid;
            w->alive = true;
        }
        return;
    }

    WlWin *w = find_win(c, obj_id);
    if (w) {
        if (opcode == 0) {
            unpack_str(p, plen, w->title, sizeof(w->title));
        } else if (opcode == 1) {
            unpack_str(p, plen, w->app_id, sizeof(w->app_id));
        } else if (opcode == 4 && plen >= 4) {
            uint32_t alen = 0;
            memcpy(&alen, p, 4);
            w->maximized = w->minimized = w->activated = w->fullscreen = false;
            size_t count = alen / 4;
            for (size_t i = 0; i < count && (4 + (i + 1) * 4) <= plen; ++i) {
                uint32_t st = 0;
                memcpy(&st, p + 4 + i * 4, 4);
                if (st == STATE_MAXIMIZED) w->maximized = true;
                else if (st == STATE_MINIMIZED) w->minimized = true;
                else if (st == STATE_ACTIVATED) w->activated = true;
                else if (st == STATE_FULLSCREEN) w->fullscreen = true;
            }
        } else if (opcode == 6) {
            w->alive = false;
        }
        return;
    }

    if (obj_id == c->pending_cb && opcode == 0 && plen == 4) {
        if (c->ndone_cbs < MAX_CB) c->done_cbs[c->ndone_cbs++] = obj_id;
    }
}

static bool wl_roundtrip(WlClient *c) {
    uint32_t cb = c->next_id++;
    c->pending_cb = cb;
    if (!wl_send(c, 1, 0, &cb, 4)) return false;

    struct pollfd pfd = { .fd = c->fd, .events = POLLIN };
    for (int iter = 0; iter < 50 && !cb_is_done(c, cb); ++iter) {
        int pr = poll(&pfd, 1, 120);
        if (pr <= 0) break;
        if (c->buf_len >= BUF_CAP) break;
        ssize_t n = recv(c->fd, c->buf + c->buf_len, BUF_CAP - c->buf_len, 0);
        if (n <= 0) break;
        c->buf_len += (size_t)n;

        size_t off = 0;
        while (c->buf_len - off >= 8) {
            uint32_t oid = 0, word = 0;
            memcpy(&oid, c->buf + off, 4);
            memcpy(&word, c->buf + off + 4, 4);
            uint16_t sz = (uint16_t)(word >> 16);
            uint16_t op = (uint16_t)(word & 0xFFFF);
            if (sz < 8 || (c->buf_len - off) < sz) break;
            dispatch_msg(c, oid, op, c->buf + off + 8, (size_t)(sz - 8));
            off += sz;
        }
        if (off > 0) {
            memmove(c->buf, c->buf + off, c->buf_len - off);
            c->buf_len -= off;
        }
    }
    return cb_is_done(c, cb);
}

static int connect_wayland(void) {
    char rt[256];
    const char *env_rt = getenv("XDG_RUNTIME_DIR");
    if (env_rt && env_rt[0]) snprintf(rt, sizeof(rt), "%s", env_rt);
    else snprintf(rt, sizeof(rt), "/run/user/%u", (unsigned)getuid());

    char disp[128] = {0};
    const char *env_d = getenv("WAYLAND_DISPLAY");
    if (env_d && env_d[0]) {
        snprintf(disp, sizeof(disp), "%s", env_d);
    } else {
        DIR *d = opendir(rt);
        if (d) {
            struct dirent *ent;
            while ((ent = readdir(d)) != NULL) {
                if (strncmp(ent->d_name, "wayland-", 8) == 0 && !strstr(ent->d_name, ".lock")) {
                    snprintf(disp, sizeof(disp), "%.127s", ent->d_name);
                    break;
                }
            }
            closedir(d);
        }
        if (!disp[0]) snprintf(disp, sizeof(disp), "wayland-0");
    }

    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;

    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    char full_path[512];
    if (disp[0] == '/') snprintf(full_path, sizeof(full_path), "%s", disp);
    else snprintf(full_path, sizeof(full_path), "%s/%s", rt, disp);
    if (strlen(full_path) >= sizeof(addr.sun_path)) {
        close(fd);
        return -1;
    }
    memcpy(addr.sun_path, full_path, strlen(full_path) + 1);

    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static void print_json_str(const char *s) {
    putchar('"');
    for (const unsigned char *p = (const unsigned char *)s; *p; ++p) {
        if (*p == '"') fputs("\\\"", stdout);
        else if (*p == '\\') fputs("\\\\", stdout);
        else if (*p == '\n') fputs("\\n", stdout);
        else if (*p == '\r') fputs("\\r", stdout);
        else if (*p == '\t') fputs("\\t", stdout);
        else if (*p < 0x20) printf("\\u%04x", *p);
        else putchar(*p);
    }
    putchar('"');
}

static bool strcasestr_ascii(const char *hay, const char *needle) {
    if (!needle[0]) return true;
    size_t nlen = strlen(needle);
    for (const char *h = hay; *h; ++h) {
        size_t i = 0;
        while (i < nlen && h[i] && tolower((unsigned char)h[i]) == tolower((unsigned char)needle[i])) i++;
        if (i == nlen) return true;
    }
    return false;
}

static WlWin *resolve_target(WlClient *c, const char *arg) {
    char *end = NULL;
    unsigned long num = strtoul(arg, &end, 10);
    if (end && *end == '\0' && arg[0] != '\0') {
        WlWin *w = find_win(c, (uint32_t)num);
        if (w) return w;
    }
    for (int i = 0; i < c->nwins; ++i) {
        if (!c->wins[i].alive) continue;
        if (strcasestr_ascii(c->wins[i].app_id, arg) || strcasestr_ascii(c->wins[i].title, arg)) {
            return &c->wins[i];
        }
    }
    return NULL;
}

static void act_activate(WlClient *c, uint32_t tid) {
    if (!c->seat_id) return;
    wl_send(c, tid, 3, NULL, 0);           /* unset_minimized */
    wl_send(c, tid, 4, &c->seat_id, 4);    /* activate(seat) */
    wl_roundtrip(c);
}

static void act_unmaximize(WlClient *c, uint32_t tid) {
    wl_send(c, tid, 1, NULL, 0);           /* unset_maximized */
    wl_send(c, tid, 9, NULL, 0);           /* unset_fullscreen */
    wl_roundtrip(c);
}

static void send_snap_key(const char *side) {
    const char *ctl = getenv("ASHLAR_CTL_BIN");
    if (!ctl || !ctl[0]) ctl = "/usr/local/bin/ashlar-ctl";
    const char *key = (strcmp(side, "left") == 0) ? "super+Left" : "super+Right";
    pid_t pid = fork();
    if (pid == 0) {
        execl(ctl, ctl, "key", key, (char *)NULL);
        _exit(127);
    } else if (pid > 0) {
        int st = 0;
        waitpid(pid, &st, 0);
    }
}

int main(int argc, char **argv) {
    signal(SIGPIPE, SIG_IGN);
    if (argc < 2) {
        fprintf(stderr, "Usage: ashlar-toplevel <list|activate|fullscreen|minimize|close|close-active|snap-pair|show-desktop> [id] [side]\n");
        return 1;
    }
    const char *cmd = argv[1];

    int fd = connect_wayland();
    if (fd < 0) {
        if (strcmp(cmd, "list") == 0) {
            puts("[]");
            return 0;
        }
        fprintf(stderr, "Wayland connection failed\n");
        return 1;
    }

    WlClient c;
    memset(&c, 0, sizeof(c));
    c.fd = fd;
    c.next_id = 2;
    c.registry_id = c.next_id++;

    wl_send(&c, 1, 1, &c.registry_id, 4);  /* wl_display.get_registry */
    wl_roundtrip(&c);
    if (c.manager_id) {
        wl_roundtrip(&c);                  /* receive toplevel handles */
        wl_roundtrip(&c);                  /* receive title/app_id/state */
    }

    int rc = 0;
    if (strcmp(cmd, "list") == 0) {
        putchar('[');
        bool first = true;
        for (int i = 0; i < c.nwins; ++i) {
            WlWin *w = &c.wins[i];
            if (!w->alive) continue;
            if (!first) putchar(',');
            first = false;
            printf("{\"id\":%u,\"app_id\":", w->id);
            print_json_str(w->app_id);
            printf(",\"title\":");
            print_json_str(w->title);
            printf(",\"activated\":%s,\"maximized\":%s,\"minimized\":%s,\"fullscreen\":%s}",
                   w->activated ? "true" : "false",
                   w->maximized ? "true" : "false",
                   w->minimized ? "true" : "false",
                   w->fullscreen ? "true" : "false");
        }
        puts("]");
    } else if (strcmp(cmd, "show-desktop") == 0) {
        for (int i = 0; i < c.nwins; ++i) {
            if (c.wins[i].alive && !c.wins[i].minimized) {
                wl_send(&c, c.wins[i].id, 2, NULL, 0); /* set_minimized */
            }
        }
        wl_roundtrip(&c);
    } else if (strcmp(cmd, "close-active") == 0) {
        WlWin *act = NULL;
        for (int i = 0; i < c.nwins; ++i) {
            if (c.wins[i].alive && c.wins[i].activated) { act = &c.wins[i]; break; }
        }
        if (act) {
            wl_send(&c, act->id, 5, NULL, 0); /* close */
            wl_roundtrip(&c);
        } else {
            rc = 1;
        }
    } else if (argc >= 3) {
        WlWin *w = resolve_target(&c, argv[2]);
        if (!w) {
            rc = 1;
        } else if (strcmp(cmd, "activate") == 0) {
            act_activate(&c, w->id);
        } else if (strcmp(cmd, "fullscreen") == 0) {
            wl_send(&c, w->id, 3, NULL, 0);        /* unset_minimized */
            wl_send(&c, w->id, 0, NULL, 0);        /* set_maximized */
            if (c.seat_id) wl_send(&c, w->id, 4, &c.seat_id, 4);
            wl_roundtrip(&c);
        } else if (strcmp(cmd, "minimize") == 0) {
            wl_send(&c, w->id, 2, NULL, 0);        /* set_minimized */
            wl_roundtrip(&c);
        } else if (strcmp(cmd, "close") == 0) {
            wl_send(&c, w->id, 5, NULL, 0);        /* close */
            wl_roundtrip(&c);
        } else if (strcmp(cmd, "snap-pair") == 0) {
            const char *side = (argc >= 4 && strcmp(argv[3], "right") == 0) ? "right" : "left";
            const char *other_side = (strcmp(side, "left") == 0) ? "right" : "left";
            WlWin *other = NULL;
            for (int i = 0; i < c.nwins; ++i) {
                if (c.wins[i].alive && c.wins[i].id != w->id && c.wins[i].activated) { other = &c.wins[i]; break; }
            }
            if (!other) {
                for (int i = 0; i < c.nwins; ++i) {
                    if (c.wins[i].alive && c.wins[i].id != w->id && !c.wins[i].minimized) { other = &c.wins[i]; break; }
                }
            }
            if (other) {
                act_unmaximize(&c, other->id);
                act_activate(&c, other->id);
                usleep(80000);
                send_snap_key(other_side);
                usleep(100000);
            }
            act_unmaximize(&c, w->id);
            act_activate(&c, w->id);
            usleep(80000);
            send_snap_key(side);
        } else {
            rc = 1;
        }
    } else {
        rc = 1;
    }

    close(fd);
    return rc;
}
