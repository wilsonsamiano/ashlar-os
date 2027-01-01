/*
 * ashlar-touch-guard.cpp — Prevents touchscreen edge swipes (right Charms/Side Rail,
 * left Switcher, top Close/Snap, bottom Keyboard/Home) from triggering interactive
 * window resizes on Surface Go 2, while preserving mouse/touchpad resizing everywhere
 * and floating-window touch resizing away from screen edges.
 * A finger on the thin top border of a window means its title bar, so it moves the window instead.
 *
 * It also picks another keyboard when the one used last goes away, such as a Type Cover that is taken off.
 * Wayfire 0.11 leaves the seat without one then, and Chromium and Electron apps crash at their next focus,
 * as they hear about Shift and Ctrl before any keyboard layout.
 *
 * Fingers on the touchpad on the screen (ashlar-touchpad) go straight to it. Wayfire hides the pointer and lets go of its
 * buttons at every touch, so that a finger there could neither drag nor scroll, and nobody would see the pointer.
 *
 * Compiled strictly for baseline x86-64 (NO AVX/AVX2) for Surface Go 2 compatibility.
 */

#include <wayfire/plugin.hpp>
#include <wayfire/input-device.hpp>
#include <wayfire/core.hpp>
#include <wayfire/output.hpp>
#include <wayfire/output-layout.hpp>
#include <wayfire/scene.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/toplevel-view.hpp>
#include <wayfire/touch/touch.hpp>
#include <wayfire/util.hpp>
#include <wayfire/util/log.hpp>
#include <wayfire/view.hpp>
#include <wayfire/window-manager.hpp>

#include <linux/input-event-codes.h>

extern "C" {
#include <wlr/backend/libinput.h>
#include <wlr/types/wlr_cursor.h>
#include <wlr/types/wlr_keyboard.h>
#include <wlr/types/wlr_seat.h>
#include <wlr/types/wlr_virtual_keyboard_v1.h>
}

#include <algorithm>
#include <unordered_map>

namespace {

static constexpr double EDGE_FRAC = 0.055;
static constexpr double EDGE_MIN_PX = 48.0;
static constexpr int64_t RECENT_EDGE_MS = 220;
static constexpr int64_t KB_HIDE_COOLDOWN_MS = 350;

static bool is_ignored_kb_hide_key(uint32_t keycode) {
    switch (keycode) {
        /* Bare modifiers and locks */
        case KEY_LEFTSHIFT: case KEY_RIGHTSHIFT:
        case KEY_LEFTCTRL:  case KEY_RIGHTCTRL:
        case KEY_LEFTALT:   case KEY_RIGHTALT:
        case KEY_LEFTMETA:  case KEY_RIGHTMETA:
        case KEY_CAPSLOCK:  case KEY_NUMLOCK: case KEY_SCROLLLOCK:
        case KEY_FN:
        /* Media, volume, brightness, power, hardware buttons */
        case KEY_VOLUMEUP: case KEY_VOLUMEDOWN: case KEY_MUTE: case KEY_MICMUTE:
        case KEY_BRIGHTNESSUP: case KEY_BRIGHTNESSDOWN:
        case KEY_PLAYPAUSE: case KEY_NEXTSONG: case KEY_PREVIOUSSONG: case KEY_STOPCD:
        case KEY_POWER: case KEY_SLEEP: case KEY_WAKEUP:
        case KEY_SYSRQ: case KEY_SWITCHVIDEOMODE: case KEY_RFKILL:
            return true;
        default:
            return false;
    }
}

class ashlar_touch_guard_plugin_t : public wf::plugin_interface_t {
    std::unordered_map<int32_t, bool> edge_fingers;
    int64_t last_edge_touch_ms = 0;
    int64_t last_kb_hide_ms = 0;
    /** The fingers on the touchpad on the screen, and what leads from the screen to its own coordinates */
    std::unordered_map<int32_t, wf::pointf_t> pad_fingers;

    static wf::pointf_t on_screen(wlr_touch *touch, double x, double y) {
        wf::pointf_t at;
        wlr_cursor_absolute_to_layout_coords(wf::get_core().get_wlr_cursor(), &touch->base, x, y, &at.x, &at.y);
        return at;
    }

    /** An open menu takes a touch elsewhere as a reason to close. One on the touchpad only moves the pointer to it. */
    template<class F>
    static void past_menus(F&& send) {
        auto *seat = wf::get_core().get_current_seat();
        auto *grab = seat->touch_state.grab;
        seat->touch_state.grab = seat->touch_state.default_grab;
        send(seat);
        seat->touch_state.grab = grab;
    }

    /** Whether the touchpad took it */
    bool touchpad_takes(wlr_touch_down_event *event) {
        auto at = on_screen(event->touch, event->x, event->y);
        auto hit = wf::get_core().scene()->find_node_at(at);
        auto view = hit ? wf::node_to_view(hit->node.get()) : nullptr;
        if (!view || view->get_app_id() != "ashlar-touchpad" || !view->get_wlr_surface()) return false;
        auto local = hit->local_coords;
        pad_fingers[event->touch_id] = {local.x - at.x, local.y - at.y};
        past_menus([&] (wlr_seat *seat) {
            wlr_seat_touch_notify_down(seat, view->get_wlr_surface(), event->time_msec, event->touch_id, local.x, local.y);
        });
        return true;
    }

    wf::signal::connection_t<wf::input_event_signal<wlr_touch_motion_event>> on_touch_motion =
        [this] (wf::input_event_signal<wlr_touch_motion_event> *ev) {
        if (!ev || !ev->event) return;
        auto finger = pad_fingers.find(ev->event->touch_id);
        if (finger == pad_fingers.end()) return;
        auto at = on_screen(ev->event->touch, ev->event->x, ev->event->y);
        past_menus([&] (wlr_seat *seat) {
            wlr_seat_touch_notify_motion(seat, ev->event->time_msec, ev->event->touch_id,
                at.x + finger->second.x, at.y + finger->second.y);
        });
        ev->mode = wf::input_event_processing_mode_t::IGNORE;
    };

    static bool is_edge_norm(double x, double y) {
        return x <= EDGE_FRAC || x >= (1.0 - EDGE_FRAC) ||
               y <= EDGE_FRAC || y >= (1.0 - EDGE_FRAC);
    }

    static bool is_edge_global(const wf::touch::point_t& p, wf::output_t *out) {
        if (!out) return false;
        auto og = out->get_layout_geometry();
        double mx = std::max(EDGE_MIN_PX, og.width * EDGE_FRAC);
        double my = std::max(EDGE_MIN_PX, og.height * EDGE_FRAC);
        return p.x <= og.x + mx || p.x >= og.x + og.width - mx ||
               p.y <= og.y + my || p.y >= og.y + og.height - my;
    }

    wf::signal::connection_t<wf::input_event_signal<wlr_touch_down_event>> on_touch_down =
        [this] (wf::input_event_signal<wlr_touch_down_event> *ev) {
        if (!ev || !ev->event) return;
        if (touchpad_takes(ev->event)) {
            ev->mode = wf::input_event_processing_mode_t::IGNORE;
            return;
        }
        bool edge = is_edge_norm(ev->event->x, ev->event->y);
        edge_fingers[ev->event->touch_id] = edge;
        if (edge) {
            last_edge_touch_ms = wf::get_current_time();
        }
    };

    wf::signal::connection_t<wf::input_event_signal<wlr_touch_up_event>> on_touch_up =
        [this] (wf::input_event_signal<wlr_touch_up_event> *ev) {
        if (!ev || !ev->event) return;
        if (pad_fingers.erase(ev->event->touch_id)) {
            past_menus([&] (wlr_seat *seat) {
                wlr_seat_touch_notify_up(seat, ev->event->time_msec, ev->event->touch_id);
            });
            ev->mode = wf::input_event_processing_mode_t::IGNORE;
            return;
        }
        auto it = edge_fingers.find(ev->event->touch_id);
        if (it != edge_fingers.end()) {
            if (it->second) {
                last_edge_touch_ms = wf::get_current_time();
            }
            edge_fingers.erase(it);
        }
    };

    wf::signal::connection_t<wf::input_event_signal<wlr_pointer_button_event>> on_pointer_btn =
        [this] (wf::input_event_signal<wlr_pointer_button_event> *ev) {
        if (ev && ev->event && ev->event->state == WL_POINTER_BUTTON_STATE_PRESSED) {
            last_edge_touch_ms = 0;
        }
    };

    /* Auto-hide KeyboardPOP when the user starts typing on a real physical keyboard.
     * Strictly ignores virtual keyboards (KeyboardPOP itself) and non-typing keys. */
    wf::signal::connection_t<wf::input_event_signal<wlr_keyboard_key_event>> on_keyboard_key =
        [this] (wf::input_event_signal<wlr_keyboard_key_event> *ev) {
        if (!ev || !ev->event || !ev->device) return;
        if (ev->event->state != WL_KEYBOARD_KEY_STATE_PRESSED) return;
        if (is_ignored_kb_hide_key(ev->event->keycode)) return;

        auto *dev = ev->device;
        if (!wlr_input_device_is_libinput(dev) || wlr_input_device_get_virtual_keyboard(dev)) return;

        int64_t now = wf::get_current_time();
        if (last_kb_hide_ms > 0 && (now - last_kb_hide_ms) < KB_HIDE_COOLDOWN_MS) return;

        bool kb_visible = false;
        for (auto& view : wf::get_core().get_all_views()) {
            if (view && view->is_mapped() && view->get_app_id() == "keyboardpop") {
                kb_visible = true;
                break;
            }
        }
        if (!kb_visible) return;

        last_kb_hide_ms = now;
        wf::get_core().run("/usr/local/bin/keyboardpop hide");
    };

    wf::signal::connection_t<wf::view_resize_request_signal> on_resize_request =
        [this] (wf::view_resize_request_signal *ev) {
        if (!ev || !ev->view) return;

        if (ev->edges == WLR_EDGE_TOP && !wf::get_core().get_touch_state().fingers.empty()) {
            auto view = ev->view;
            ev->view = nullptr;
            wf::get_core().default_wm->move_request(view);
            return;
        }

        auto *out = ev->view->get_output();
        const auto& touch = wf::get_core().get_touch_state();
        bool block = false;

        for (const auto& [id, finger] : touch.fingers) {
            auto it = edge_fingers.find(id);
            if ((it != edge_fingers.end() && it->second) ||
                is_edge_global(finger.origin, out)) {
                block = true;
                break;
            }
        }

        if (!block && last_edge_touch_ms > 0 &&
            (wf::get_current_time() - last_edge_touch_ms) < RECENT_EDGE_MS) {
            block = true;
        }

        if (block) {
            ev->view = nullptr;
        }
    };

    wf::signal::connection_t<wf::output_added_signal> on_output_added =
        [this] (wf::output_added_signal *ev) {
        if (ev && ev->output) {
            ev->output->connect(&on_resize_request);
        }
    };

    wf::wl_idle_call after_removal;
    wf::signal::connection_t<wf::input_device_removed_signal> on_device_removed =
        [this] (wf::input_device_removed_signal*) {
        // Only once it is really gone
        after_removal.run_once([] () {
            auto *seat = wf::get_core().get_current_seat();
            if (wlr_seat_get_keyboard(seat)) return;
            for (auto& device : wf::get_core().get_input_devices()) {
                auto *handle = device->get_wlr_handle();
                if (handle->type != WLR_INPUT_DEVICE_KEYBOARD) continue;
                auto *keyboard = wlr_keyboard_from_input_device(handle);
                if (keyboard->keymap) {
                    wlr_seat_set_keyboard(seat, keyboard);
                    return;
                }
            }
        });
    };

  public:
    void init() override {
        auto& core = wf::get_core();
        core.connect(&on_touch_down);
        core.connect(&on_touch_up);
        core.connect(&on_touch_motion);
        core.connect(&on_pointer_btn);
        core.connect(&on_keyboard_key);
        core.connect(&on_device_removed);
        core.output_layout->connect(&on_output_added);
        for (auto *wo : core.output_layout->get_outputs()) {
            wo->connect(&on_resize_request);
        }
        LOGI("ashlar-touch-guard: blocking screen-edge touch window resize");
    }

    void fini() override {
        on_touch_down.disconnect();
        on_touch_up.disconnect();
        on_touch_motion.disconnect();
        on_pointer_btn.disconnect();
        on_keyboard_key.disconnect();
        on_device_removed.disconnect();
        after_removal.disconnect();
        on_output_added.disconnect();
        on_resize_request.disconnect();
        edge_fingers.clear();
        pad_fingers.clear();
    }

    int get_order_hint() const override {
        return -20;
    }
};

} // namespace

DECLARE_WAYFIRE_PLUGIN(ashlar_touch_guard_plugin_t);
