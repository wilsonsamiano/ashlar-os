/*
 * ashlar-autobrightness.c — Smooth auto-brightness for Surface Go 2
 *
 * The backlight follows the room's light in one continuous movement:
 *   - The light sensor is read 4 times a second. The middle value of the last
 *     2 seconds counts, so a hand or a shadow passing by changes nothing.
 *   - Nothing moves until the light has really changed: 4.5% away for 1.75 s.
 *     From then on the brightness follows the light until both are at rest,
 *     instead of fading, stopping and fading again.
 *   - It speeds up and slows down gently, at 60 Hz, in steps the eye sees as
 *     equal. The backlight has only 1500 levels, and the eye notices one level
 *     far more in the dark, so it moves through the dark levels more slowly.
 *   - Moving the slider teaches it an offset, once the slider has been let go.
 *   - Pauses while the screen is blacked out (brightness 0) or when turned off
 *     in settings.json.
 *   - No AVX/AVX2, about 1 MB of memory, asleep when nothing changes.
 *
 * CLI:
 *   ashlar-autobrightness              # run daemon (exits cleanly if no ALS or backlight)
 *   ashlar-autobrightness --self-test  # check the movement against made-up rooms
 */

#define _GNU_SOURCE
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t g_stop = 0;

static void on_sig(int s) {
    (void)s;
    g_stop = 1;
}

static void sleep_ms(long ms) {
    struct timespec ts;
    ts.tv_sec = ms / 1000;
    ts.tv_nsec = (ms % 1000) * 1000000L;
    nanosleep(&ts, NULL);
}

static bool read_double_file(const char *path, double *out) {
    FILE *f = fopen(path, "r");
    if (!f) return false;
    char buf[64];
    bool ok = fgets(buf, sizeof(buf), f) != NULL;
    fclose(f);
    if (!ok) return false;
    char *end = NULL;
    double v = strtod(buf, &end);
    if (end == buf) return false;
    *out = v;
    return true;
}

static bool write_level(int fd, long val) {
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%ld\n", val);
    return pwrite(fd, buf, (size_t)n, 0) == n;
}

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9;
}

static double clamp_d(double v, double lo, double hi) {
    if (v < lo) return lo;
    if (v > hi) return hi;
    return v;
}

/* Perceptual human-eye logarithmic lux -> backlight fraction [0.08 .. 1.00] */
static double lux_to_fraction(double lux) {
    if (lux < 0.0) lux = 0.0;
    /* 0 lux -> 0.10, 10 lux -> 0.35, 100 lux -> 0.58, 500 lux -> 0.75, 2500+ lux -> 0.92..1.00 */
    double f = 0.10 + 0.24 * log10(lux + 1.0);
    return clamp_d(f, 0.08, 1.00);
}

/* The backlight level (0..1 of the light it gives) and how bright the eye finds it */
static double to_eye(double level) { return pow(clamp_d(level, 0.0, 1.0), 1.0 / 2.2); }
static double from_eye(double eye) { return pow(clamp_d(eye, 0.0, 1.0), 2.2); }

#define MIN_LEVEL 0.06
#define SENSE_S 0.25        /* time between two light readings */
#define READINGS 9          /* readings the middle one is taken from */
#define DEADBAND 0.045      /* a smaller difference is left alone */
#define CONFIRM_S 1.75      /* how long a difference must last */
#define MAX_SPEED 0.15      /* fastest movement, in eye brightness per second */
#define APPROACH_S 1.0      /* these two make it glide in without overshooting */
#define SPEED_UP_S 0.25
#define SLIDER_REST_S 1.0   /* the slider has been let go after this long */

/* All of the decisions, without any files, so --self-test can try them */
typedef struct {
    double max_raw;
    double lux[READINGS];
    int lux_count, lux_next;
    double wanted;          /* level for this light, smoothed */
    double bias;            /* what the slider taught */
    double eye, speed;      /* where the movement is, and how fast */
    double away_s;          /* how long the light has asked for another level */
    double rest_s;
    bool following;
    long written;           /* the level this program last set */
    bool slider;            /* somebody else is changing the level */
    long slider_raw, before_blackout;
    double slider_s;
    bool blackout;
} Control;

static double middle_lux(const Control *c) {
    double v[READINGS];
    memcpy(v, c->lux, sizeof(double) * (size_t)c->lux_count);
    for (int i = 1; i < c->lux_count; i++)
        for (int k = i; k > 0 && v[k] < v[k - 1]; k--) {
            double swap = v[k];
            v[k] = v[k - 1];
            v[k - 1] = swap;
        }
    return v[c->lux_count / 2];
}

static double level_for_light(const Control *c) {
    return clamp_d(lux_to_fraction(middle_lux(c)) + c->bias, MIN_LEVEL, 1.0);
}

static void control_stay(Control *c, long raw) {
    c->written = raw;
    c->eye = to_eye((double)raw / c->max_raw);
    c->speed = c->away_s = c->rest_s = 0.0;
    c->following = false;
}

static void control_start(Control *c, long max_raw, long raw, double lux) {
    memset(c, 0, sizeof(*c));
    c->max_raw = (double)max_raw;
    c->lux[0] = lux;
    c->lux_count = c->lux_next = 1;
    c->wanted = level_for_light(c);
    control_stay(c, raw);
}

/* A light reading, every SENSE_S */
static void control_light(Control *c, double lux) {
    c->lux[c->lux_next] = lux;
    c->lux_next = (c->lux_next + 1) % READINGS;
    if (c->lux_count < READINGS) c->lux_count++;
    double level = level_for_light(c);
    c->wanted += (level - c->wanted) * (1.0 - exp(-SENSE_S / 0.6));
    if (c->blackout || c->slider) return;
    if (c->following) return;
    double now = (double)c->written / c->max_raw;
    c->away_s = fabs(level - now) >= DEADBAND ? c->away_s + SENSE_S : 0.0;
    if (c->away_s >= CONFIRM_S) {
        c->following = true;
        c->rest_s = 0.0;
    }
}

/* One frame. `raw` is the level the backlight has now; returns the one to set. */
static long control_frame(Control *c, long raw, double dt) {
    if (raw <= 1) { /* ashlar-blackout has the screen off */
        if (!c->blackout) c->before_blackout = c->slider ? c->slider_raw : c->written;
        c->blackout = true;
        return raw;
    }
    if (c->blackout) {
        c->blackout = false;
        if (labs(raw - c->before_blackout) <= (long)(0.01 * c->max_raw) + 1) {
            /* Back as it was: nobody touched the slider. */
            c->slider = false;
            control_stay(c, raw);
            return raw;
        }
    }
    if (raw != (c->slider ? c->slider_raw : c->written)) {
        c->slider = true;
        c->slider_raw = raw;
        c->slider_s = 0.0;
        return raw;
    }
    if (c->slider) {
        c->slider_s += dt;
        if (c->slider_s >= SLIDER_REST_S) {
            c->slider = false;
            c->bias = clamp_d((double)raw / c->max_raw - lux_to_fraction(middle_lux(c)), -0.35, 0.35);
            c->wanted = level_for_light(c);
            control_stay(c, raw);
        }
        return raw;
    }
    if (!c->following) return raw;

    double away = to_eye(c->wanted) - c->eye;
    double speed = clamp_d(away / APPROACH_S, -MAX_SPEED, MAX_SPEED);
    c->speed += (speed - c->speed) * (1.0 - exp(-dt / SPEED_UP_S));
    c->eye = clamp_d(c->eye + c->speed * dt, 0.0, 1.0);
    c->rest_s = fabs(away) < 0.004 ? c->rest_s + dt : 0.0;
    if (c->rest_s >= 1.0) {
        c->following = false;
        c->away_s = c->speed = 0.0;
    }
    c->written = (long)llround(clamp_d(from_eye(c->eye), 0.0, 1.0) * c->max_raw);
    if (c->written < 2) c->written = 2;
    return c->written;
}

/* Check ~/.config/ashlar/settings.json for "auto_brightness": false (default true) */
static bool is_enabled_in_settings(void) {
    const char *home = getenv("HOME");
    if (!home) return true;
    char path[512];
    snprintf(path, sizeof(path), "%s/.config/ashlar/settings.json", home);
    FILE *f = fopen(path, "r");
    if (!f) return true;
    char buf[4096];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    buf[n] = '\0';
    const char *k = strstr(buf, "\"auto_brightness\"");
    if (!k) return true;
    const char *col = strchr(k, ':');
    if (!col) return true;
    col++;
    while (*col && isspace((unsigned char)*col)) col++;
    if (strncmp(col, "false", 5) == 0) return false;
    return true;
}

static bool find_als_device(char *lux_path, size_t sz, double *scale_out) {
    DIR *d = opendir("/sys/bus/iio/devices");
    if (!d) return false;
    struct dirent *de;
    bool found = false;
    while ((de = readdir(d)) != NULL) {
        if (strncmp(de->d_name, "iio:device", 10) != 0) continue;
        char cand[512];
        snprintf(cand, sizeof(cand), "/sys/bus/iio/devices/%s/in_illuminance_input", de->d_name);
        if (access(cand, R_OK) == 0) {
            snprintf(lux_path, sz, "%s", cand);
            *scale_out = 1.0;
            found = true;
            break;
        }
        snprintf(cand, sizeof(cand), "/sys/bus/iio/devices/%s/in_illuminance_raw", de->d_name);
        if (access(cand, R_OK) == 0) {
            snprintf(lux_path, sz, "%s", cand);
            double sc = 1.0;
            char sc_path[512];
            snprintf(sc_path, sizeof(sc_path), "/sys/bus/iio/devices/%s/in_illuminance_scale", de->d_name);
            read_double_file(sc_path, &sc);
            if (sc <= 0.0) sc = 1.0;
            *scale_out = sc;
            found = true;
            break;
        }
    }
    closedir(d);
    return found;
}

static bool find_backlight(char *bri_path, size_t sz, long *max_out) {
    const char *preferred = "/sys/class/backlight/intel_backlight";
    char cand[512];
    double mx = 0.0;
    snprintf(cand, sizeof(cand), "%s/max_brightness", preferred);
    if (read_double_file(cand, &mx) && mx >= 10.0) {
        snprintf(bri_path, sz, "%s/brightness", preferred);
        *max_out = (long)llround(mx);
        return true;
    }
    DIR *d = opendir("/sys/class/backlight");
    if (!d) return false;
    struct dirent *de;
    bool found = false;
    while ((de = readdir(d)) != NULL) {
        if (de->d_name[0] == '.') continue;
        snprintf(cand, sizeof(cand), "/sys/class/backlight/%s/max_brightness", de->d_name);
        if (read_double_file(cand, &mx) && mx >= 10.0) {
            snprintf(bri_path, sz, "/sys/class/backlight/%s/brightness", de->d_name);
            *max_out = (long)llround(mx);
            found = true;
            break;
        }
    }
    closedir(d);
    return found;
}

/* ---- Self-test: rooms played through the same code the daemon uses ---- */

typedef struct {
    int starts, turns;
    double biggest;         /* largest step of one frame, as the eye sees it */
    long first, last;
} Seen;

static double test_noise(unsigned *seed) {
    *seed = *seed * 1103515245u + 12345u;
    return (double)((*seed >> 16) & 0x7fff) / 16383.5 - 1.0;
}

typedef double (*Room)(double t);
static double room_steady(double t) { (void)t; return 366.0; }
static double room_lamp_on(double t) { return t < 5 ? 3.0 : 400.0; }
static double room_lamp_off(double t) { return t < 5 ? 400.0 : 0.0; }
static double room_shadow(double t) { return t > 5 && t < 6.5 ? 8.0 : 400.0; }
static double room_sunset(double t) { return 1500.0 * pow(10.0, -t / 20.0); }

static Seen play(Control *c, long *raw, Room room, double seconds) {
    Seen s = {0};
    unsigned seed = 7;
    int direction = 0;
    bool moving = false;
    s.first = *raw;
    for (int f = 0; f < (int)(seconds * 60.0); f++) {
        double t = f / 60.0;
        if (f % 15 == 0) control_light(c, room(t) * (1.0 + 0.03 * test_noise(&seed)));
        long next = control_frame(c, *raw, 1.0 / 60.0);
        double step = fabs(to_eye(next / c->max_raw) - to_eye(*raw / c->max_raw));
        if (step > s.biggest) s.biggest = step;
        if (next != *raw) {
            int d = next > *raw ? 1 : -1;
            if (direction && d != direction) s.turns++;
            direction = d;
        }
        if (c->following && !moving) s.starts++;
        moving = c->following;
        *raw = next;
    }
    s.last = *raw;
    return s;
}

static int check(bool ok, const char *what, Seen s) {
    if (ok) return 0;
    fprintf(stderr, "FAIL: %s (%ld -> %ld, starts %d, turns %d, biggest step %.2f%%)\n",
            what, s.first, s.last, s.starts, s.turns, s.biggest * 100.0);
    return 1;
}

static long level_raw(double lux, double bias) {
    return (long)llround(clamp_d(lux_to_fraction(lux) + bias, MIN_LEVEL, 1.0) * 1500.0);
}

static int run_self_test(void) {
    int bad = 0;
    double f_dark = lux_to_fraction(0.0), f_dim = lux_to_fraction(15.0);
    double f_room = lux_to_fraction(150.0), f_bright = lux_to_fraction(1200.0);
    if (!(f_dark >= 0.08 && f_dark < f_dim && f_dim < f_room && f_room < f_bright && f_bright <= 1.0)) {
        fprintf(stderr, "FAIL: light curve %.3f %.3f %.3f %.3f\n", f_dark, f_dim, f_room, f_bright);
        bad++;
    }
    Control c;
    Seen s;
    long raw;
    const long near = 15; /* 1% */

    raw = level_raw(366.0, 0);
    control_start(&c, 1500, raw, 366.0);
    s = play(&c, &raw, room_steady, 60);
    bad += check(s.last == s.first && s.starts == 0, "steady light must not move anything", s);
    s = play(&c, &raw, room_shadow, 20);
    bad += check(s.last == s.first && s.starts == 0, "a passing shadow must be ignored", s);

    /* One movement, one direction, no visible step, and it gets there. */
    raw = level_raw(3.0, 0);
    control_start(&c, 1500, raw, 3.0);
    s = play(&c, &raw, room_lamp_on, 25);
    bad += check(s.starts == 1 && s.biggest < 0.006 && labs(s.last - level_raw(400.0, 0)) <= near, "lamp on", s);
    double biggest = s.biggest;
    s = play(&c, &raw, room_lamp_off, 30);
    bad += check(s.starts == 1 && s.biggest < 0.006 && labs(s.last - level_raw(0.0, 0)) <= near, "lamp off", s);
    if (s.biggest > biggest) biggest = s.biggest;

    raw = level_raw(1500.0, 0);
    control_start(&c, 1500, raw, 1500.0);
    s = play(&c, &raw, room_sunset, 60);
    bad += check(s.starts <= 2 && s.biggest < 0.006 && s.last < s.first / 3, "slow sunset", s);

    /* The slider wins at once, also in the middle of a movement, and is remembered. */
    raw = level_raw(3.0, 0);
    control_start(&c, 1500, raw, 3.0);
    play(&c, &raw, room_lamp_on, 9);
    raw = 1300;
    s = play(&c, &raw, room_steady, 30);
    bad += check(s.last == 1300 && c.bias > 0.1, "slider must be kept", s);

    /* Screen off and on again: no level set while off, nothing learned. */
    double bias = c.bias;
    long kept = raw;
    raw = 0;
    s = play(&c, &raw, room_steady, 10);
    bad += check(s.last == 0 && s.first == 0, "blackout must stay dark", s);
    raw = kept;
    s = play(&c, &raw, room_steady, 10);
    bad += check(s.last == kept && c.bias == bias, "blackout must not count as the slider", s);

    if (bad) return 1;
    printf("[PASS] ashlar-autobrightness: steady light still, shadows ignored, lamp and sunset in one movement, "
           "biggest step %.2f%%/frame, slider and blackout kept\n", biggest * 100.0);
    return 0;
}

int main(int argc, char **argv) {
    if (argc >= 2 && strcmp(argv[1], "--self-test") == 0) {
        return run_self_test();
    }

    signal(SIGINT, on_sig);
    signal(SIGTERM, on_sig);

    char als_path[512] = {0};
    char bri_path[512] = {0};
    double als_scale = 1.0;
    long max_raw = 0;

    if (!find_als_device(als_path, sizeof(als_path), &als_scale)) {
        /* No Ambient Light Sensor present on this machine — exit cleanly (0 RAM used) */
        return 0;
    }
    if (!find_backlight(bri_path, sizeof(bri_path), &max_raw)) {
        return 0;
    }

    double level = 0.0, lux = 50.0;
    if (!read_double_file(bri_path, &level)) return 0;
    if (read_double_file(als_path, &lux)) lux *= als_scale;
    int fd = open(bri_path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) return 0;

    Control c;
    control_start(&c, max_raw, lround(level), lux);
    double last = now_s(), sensed = last;
    bool enabled = true;

    while (!g_stop) {
        sleep_ms(c.following && enabled ? 16 : 250);
        double now = now_s();
        double dt = now - last;
        last = now;
        if (now - sensed >= SENSE_S * 0.95) {
            sensed = now;
            enabled = is_enabled_in_settings();
            if (enabled && read_double_file(als_path, &lux)) control_light(&c, lux * als_scale);
        }
        if (!read_double_file(bri_path, &level)) continue;
        if (!enabled) {
            /* Follow along, so turning it on again starts from here. */
            c.slider = c.blackout = false;
            control_stay(&c, lround(level));
            continue;
        }
        /* A late frame (busy tablet, wake from sleep) must not become a jump. */
        if (c.following && dt > 0.05) dt = 0.05;
        long raw = lround(level);
        long next = control_frame(&c, raw, dt);
        if (next != raw && !write_level(fd, next)) {
            control_stay(&c, raw);
        }
    }
    close(fd);
    return 0;
}
