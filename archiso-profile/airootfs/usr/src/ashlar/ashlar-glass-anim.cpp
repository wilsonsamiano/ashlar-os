/*
 * ashlar-glass-anim.cpp — Authentic Glass Desktop DWM animations for Wayfire 0.11+
 *
 * Registers two bespoke effects into Wayfire's [animate] effects registry:
 *   - glass-pop  (open_animation / close_animation):
 *       Open:  gentle scale 0.90 -> 1.00, subtle lift +14px -> 0, alpha 0 -> 1 (240ms)
 *       Close: gentle scale 1.00 -> 0.91, subtle recede 0 -> +10px, alpha 1 -> 0 (210ms)
 *       The shell's menus (Start, search, taskbar menus) cover the whole screen, so they only rise and fade.
 *   - glass-dock (minimize_animation):
 *       Minimize: glides & shrinks smoothly down into the bottom Prism Bar (scale 1.0 -> 0.28,
 *                 y -> bottom of output, alpha 1 -> 0, 260ms)
 *       Restore:  rises & expands smoothly back up from the bottom Prism Bar (260ms)
 *
 * Also gives ashlar-shell two things only the compositor can do, over Wayfire's IPC socket:
 *   - ashlar/window-picture: a small picture of a window, for Cascade 3D and the left-edge switcher
 *   - ashlar/pull-window:    moves the active window under the finger during a swipe from the top edge
 *
 * And it keeps windows on the screen when the tablet is turned: a window too big for the new shape is made to
 * fit, and gets its own size and place back when the tablet is turned back.
 *
 * And it tells apps when their window can take text, so that KeyboardPOP opens by itself on text fields.
 *
 * Compiled strictly for baseline x86-64 (NO AVX/AVX2) for Surface Go 2 compatibility.
 */

#include <wayfire/plugin.hpp>
#include <wayfire/core.hpp>
#include <wayfire/output.hpp>
#include <wayfire/output-layout.hpp>
#include <wayfire/view.hpp>
#include <wayfire/toplevel-view.hpp>
#include <wayfire/view-transform.hpp>
#include <wayfire/plugins/animate/animate.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/plugins/common/shared-core-data.hpp>
#include <wayfire/plugins/ipc/ipc-helpers.hpp>
#include <wayfire/plugins/ipc/ipc-method-repository.hpp>
#include <wayfire/render-manager.hpp>
#include <wayfire/seat.hpp>
#include <wayfire/util.hpp>
#include <wayfire/util/log.hpp>
#include <wayfire/touch/touch.hpp>
#include <wayfire/toplevel.hpp>
#include <wayfire/txn/transaction-manager.hpp>
#include <wayfire/workarea.hpp>
#include <wayfire/workspace-set.hpp>

#include <drm_fourcc.h>
extern "C" {
#include <wlr/types/wlr_compositor.h>
#include <wlr/types/wlr_text_input_v3.h>
#include <wlr/types/wlr_xdg_shell.h>
}

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <unordered_map>
#include <vector>

namespace {

static constexpr const char *GLASS_TR_NAME = "ashlar-glass-anim-2d";

/* Taskbar button positions reported by ashlar-shell-host (ashlar/taskbar-targets).
 * Coordinates are output-local logical pixels: center x and width of each window pill. */
struct taskbar_target_t {
    double x = 0.0;
    double w = 0.0;
};

struct taskbar_targets_t {
    double bar_height = 38.0;
    std::unordered_map<uint32_t, taskbar_target_t> entries;

    void replace(const wf::json_t& data) {
        if (auto bh = wf::ipc::json_get_optional_double(data, "bar_height"); bh && *bh >= 16.0 && *bh <= 128.0) {
            bar_height = *bh;
        }
        std::unordered_map<uint32_t, taskbar_target_t> next;
        if (data.has_member("targets") && data["targets"].is_array()) {
            const auto& arr = data["targets"];
            for (size_t i = 0; i < arr.size(); i++) {
                const auto& item = arr[i];
                if (!item.is_object()) continue;
                auto id = wf::ipc::json_get_optional_uint64(item, "id");
                auto x = wf::ipc::json_get_optional_double(item, "x");
                auto w = wf::ipc::json_get_optional_double(item, "w");
                if (id && x && w && *x > 0.0 && *w > 0.0) {
                    next[static_cast<uint32_t>(*id)] = taskbar_target_t{*x, *w};
                }
            }
        }
        entries = std::move(next);
    }

    std::optional<taskbar_target_t> find(uint32_t view_id) const {
        auto it = entries.find(view_id);
        if (it == entries.end()) return std::nullopt;
        return it->second;
    }

    void remove(uint32_t view_id) {
        entries.erase(view_id);
    }

    void clear() {
        entries.clear();
    }
};

static taskbar_targets_t g_taskbar_targets;

double ease_out_cubic(double t) {
    double u = 1.0 - std::clamp(t, 0.0, 1.0);
    return 1.0 - u * u * u;
}

double ease_in_cubic(double t) {
    double u = std::clamp(t, 0.0, 1.0);
    return u * u * u;
}

double ease_in_out_cubic(double t) {
    double u = std::clamp(t, 0.0, 1.0);
    return u < 0.5 ? 4.0 * u * u * u : 1.0 - std::pow(-2.0 * u + 2.0, 3.0) / 2.0;
}

/* Closed-form slightly underdamped spring curve normalized so f(0)=0 and f(1)=1. */
double spring_ease(double t, double omega = 6.2, double zeta = 0.86) {
    double u = std::clamp(t, 0.0, 1.0);
    if (u <= 0.0) return 0.0;
    if (u >= 1.0) return 1.0;
    double wd = omega * std::sqrt(std::max(0.01, 1.0 - zeta * zeta));
    auto raw_val = [&] (double x) {
        double decay = std::exp(-zeta * omega * x);
        return 1.0 - decay * (std::cos(wd * x) + (zeta / std::sqrt(1.0 - zeta * zeta)) * std::sin(wd * x));
    };
    return raw_val(u) / raw_val(1.0);
}

class glass_pop_animation_t : public wf::animate::animation_base_t {
    wayfire_view view;
    wf::animation::duration_t prog;
    bool hiding = false;
    bool initialized = false;
    bool is_menu = false;

  public:
    void init(wayfire_view v, wf::animation_description_t dur, wf::animate::animation_type type) override {
        view = v;
        is_menu = !wf::toplevel_cast(view);
        hiding = (type & WF_ANIMATE_HIDING_ANIMATION) != 0;
        if (dur.length_ms <= 0) dur.length_ms = hiding ? 175 : 220;
        if (is_menu) dur.length_ms = hiding ? 130 : 185;
        prog = wf::animation::duration_t(
            std::make_shared<wf::config::option_t<wf::animation_description_t>>("glass_pop_dur", dur)
        );
        prog.start();

        auto tr = std::make_shared<wf::scene::view_2d_transformer_t>(view);
        view->get_transformed_node()->add_transformer(tr, wf::TRANSFORMER_2D, GLASS_TR_NAME);
        initialized = true;
        step();
    }

    bool step() override {
        if (!initialized || !view) return false;
        auto tr = view->get_transformed_node()->get_transformer<wf::scene::view_2d_transformer_t>(GLASS_TR_NAME);
        if (!tr) return false;

        double raw = std::clamp(prog.progress(), 0.0, 1.0);
        double e = hiding ? ease_in_cubic(raw) : spring_ease(raw, 6.8, 0.86);

        double s, ty, a;
        if (!hiding) {
            /* Open: crisp physical spring 0.93 -> 1.00 (uniform scale, zero stretch), soft lift +12px -> 0 */
            s  = 0.93 + 0.07 * e;
            ty = 12.0 * (1.0 - e);
            a  = ease_out_cubic(std::clamp(raw * 1.65, 0.0, 1.0));
        } else {
            /* Close: clean physical recede 1.00 -> 0.94, gentle drop 0 -> +8px, smooth fade-out */
            s  = 1.00 - 0.06 * e;
            ty = 8.0 * e;
            a  = std::clamp(1.0 - e, 0.0, 1.0);
        }
        if (is_menu) s = 1.0;

        view->get_transformed_node()->begin_transform_update();
        tr->scale_x = static_cast<float>(s);
        tr->scale_y = static_cast<float>(s);
        tr->translation_x = 0.0f;
        tr->translation_y = static_cast<float>(ty);
        tr->alpha = static_cast<float>(a);
        view->get_transformed_node()->end_transform_update();

        return prog.running();
    }

    void reverse() override {
        hiding = !hiding;
        prog.reverse();
    }

    ~glass_pop_animation_t() override {
        if (initialized && view) {
            view->get_transformed_node()->rem_transformer(GLASS_TR_NAME);
        }
    }
};

class glass_dock_animation_t : public wf::animate::animation_base_t {
    wayfire_view view;
    wf::animation::duration_t prog;
    bool hiding = false;
    bool initialized = false;
    double target_dx = 0.0;
    double target_dy = 320.0;
    double min_scale = 0.18;

  public:
    void init(wayfire_view v, wf::animation_description_t dur, wf::animate::animation_type type) override {
        view = v;
        hiding = (type & WF_ANIMATE_HIDING_ANIMATION) != 0;
        if (dur.length_ms <= 0) dur.length_ms = hiding ? 270 : 300;

        /* Glide strictly to/from this window's actual button on the taskbar (fallback: bottom center). */
        if (auto out = view->get_output()) {
            auto og = out->get_layout_geometry();
            auto vg = view->get_bounding_box();
            double view_cx = vg.x + vg.width * 0.5;
            double view_cy = vg.y + vg.height * 0.5;
            double dst_x = og.width * 0.5;
            double dst_y = og.height - g_taskbar_targets.bar_height * 0.5;
            double pill_w = 140.0;

            if (auto target = g_taskbar_targets.find(view->get_id())) {
                dst_x = std::clamp(target->x, 24.0, std::max(24.0, static_cast<double>(og.width) - 24.0));
                pill_w = target->w;
            }
            target_dx = dst_x - view_cx;
            target_dy = dst_y - view_cy;
            double w_ratio = pill_w / std::max(1.0, static_cast<double>(vg.width));
            min_scale = std::clamp(std::min(w_ratio, 0.24), 0.12, 0.26);
        }

        prog = wf::animation::duration_t(
            std::make_shared<wf::config::option_t<wf::animation_description_t>>("glass_dock_dur", dur)
        );
        prog.start();

        auto tr = std::make_shared<wf::scene::view_2d_transformer_t>(view);
        view->get_transformed_node()->add_transformer(tr, wf::TRANSFORMER_2D, GLASS_TR_NAME);
        initialized = true;
        step();
    }

    bool step() override {
        if (!initialized || !view) return false;
        auto tr = view->get_transformed_node()->get_transformer<wf::scene::view_2d_transformer_t>(GLASS_TR_NAME);
        if (!tr) return false;

        double raw = std::clamp(prog.progress(), 0.0, 1.0);
        double s, tx, ty, a;
        if (hiding) {
            /* Minimize: natural physical glide down into its taskbar button.
             * Horizontal motion leads slightly before vertical settle so the path arcs cleanly.
             * Strict uniform scaling (scale_x == scale_y) keeps the window free of stretching. */
            double e = ease_in_out_cubic(raw);
            double ex = ease_out_cubic(std::clamp(raw * 1.15, 0.0, 1.0));
            double ey = ease_in_cubic(raw);
            s  = 1.0 - (1.0 - min_scale) * e;
            tx = target_dx * (0.45 * ex + 0.55 * e);
            ty = target_dy * (0.35 * e + 0.65 * ey);
            /* Stay legible through the first half so the eye tracks where the window goes. */
            a  = raw < 0.55 ? 1.0 : std::clamp(1.0 - (raw - 0.55) / 0.45, 0.0, 1.0);
        } else {
            /* Restore: spring up straight out of its taskbar button to its real place and size. */
            double e = spring_ease(raw, 6.2, 0.86);
            double inv = 1.0 - e;
            s  = min_scale + (1.0 - min_scale) * e;
            tx = target_dx * inv;
            ty = target_dy * inv;
            a  = ease_out_cubic(std::clamp(raw * 2.6, 0.0, 1.0));
        }

        view->get_transformed_node()->begin_transform_update();
        tr->scale_x = static_cast<float>(s);
        tr->scale_y = static_cast<float>(s);
        tr->translation_x = static_cast<float>(tx);
        tr->translation_y = static_cast<float>(ty);
        tr->alpha = static_cast<float>(a);
        view->get_transformed_node()->end_transform_update();

        return prog.running();
    }

    void reverse() override {
        hiding = !hiding;
        prog.reverse();
    }

    ~glass_dock_animation_t() override {
        if (initialized && view) {
            view->get_transformed_node()->rem_transformer(GLASS_TR_NAME);
        }
    }
};

/* A window that hangs from the finger while it is pulled down from the top edge. It shrinks a little
 * as it comes down. Letting go early springs it back; the shell closes or snaps it otherwise. */
class pulled_window_t {
    static constexpr const char *TR_NAME = "ashlar-pull-2d";
    static constexpr double SPRING_MS = 220.0;

    wf::output_t *output = nullptr;
    std::weak_ptr<wf::view_interface_t> held;
    std::shared_ptr<wf::scene::view_2d_transformer_t> tr;
    double start_x = 0, start_y = 0;
    int64_t spring_t0 = 0;
    double spring_scale = 1, spring_x = 0, spring_y = 0;
    bool springing = false;

    /* While this is active, the same finger on a title bar cannot also start a window move. */
    wf::plugin_activation_data_t grab = {
        .name = "ashlar-pull",
        .capabilities = wf::CAPABILITY_MANAGE_DESKTOP,
        .cancel = [this] () { drop(); },
    };

    wf::effect_hook_t on_frame = [this] () {
        if (held.expired()) {
            drop();
            return;
        }
        double t = (wf::get_current_time() - spring_t0) / SPRING_MS;
        double left = 1.0 - ease_out_cubic(t);
        place(1.0 + (spring_scale - 1.0) * left, spring_x * left, spring_y * left);
        if (t >= 1.0) drop();
    };

    wf::signal::connection_t<wf::view_unmapped_signal> on_unmap = [this] (wf::view_unmapped_signal*) {
        /* Closed: let the closing animation play from where the window was let go */
        stop();
        settle.set_timeout(600, [this] () { drop(); });
    };

    void place(double scale, double x, double y) {
        auto view = held.lock();
        if (!view || !tr) return;
        view->get_transformed_node()->begin_transform_update();
        tr->scale_x = tr->scale_y = static_cast<float>(scale);
        tr->translation_x = static_cast<float>(x);
        tr->translation_y = static_cast<float>(y);
        view->get_transformed_node()->end_transform_update();
        output->render->schedule_redraw();
    }

  public:
    /* x and y are the finger, as fractions of the screen. */
    bool begin(double x, double y) {
        drop();
        auto view = wf::toplevel_cast(wf::get_core().seat->get_active_view());
        if (!view || !view->is_mapped() || view->minimized || !view->get_output()) return false;
        if (!view->get_output()->activate_plugin(&grab)) return false;
        output = view->get_output();
        held = view->weak_from_this();
        tr = std::make_shared<wf::scene::view_2d_transformer_t>(view);
        view->get_transformed_node()->add_transformer(tr, wf::TRANSFORMER_2D, TR_NAME);
        view->connect(&on_unmap);
        start_x = x;
        start_y = y;
        return true;
    }

    void move(double x, double y) {
        auto view = held.lock();
        if (!view || !output || springing) return;
        auto og = output->get_layout_geometry();
        auto vg = wf::toplevel_cast(wayfire_view{view.get()})->get_geometry();
        double down = std::clamp(y - start_y, 0.0, 1.0);
        double scale = 1.0 - 0.45 * std::min(1.0, down / 0.5);
        /* Keep the spot under the finger under the finger, although the window shrinks around its centre */
        double fx = start_x * og.width - (vg.x + vg.width / 2.0);
        double fy = start_y * og.height - (vg.y + vg.height / 2.0);
        place(scale, (x - start_x) * og.width + fx * (1.0 - scale), down * og.height + fy * (1.0 - scale));
    }

    /* The finger lifted. keep: stay put, because the window is about to close. */
    void end(bool keep) {
        if (held.expired() || !output || springing) return;
        if (keep) {
            /* An app that asks "Save changes?" stays open, so bring it back if it is still there */
            settle.set_timeout(700, [this] () { spring_back(); });
            return;
        }
        spring_back();
    }

    void spring_back() {
        if (held.expired() || !output || springing) return;
        springing = true;
        spring_t0 = wf::get_current_time();
        spring_scale = tr->scale_x;
        spring_x = tr->translation_x;
        spring_y = tr->translation_y;
        output->render->add_effect(&on_frame, wf::OUTPUT_EFFECT_PRE);
        output->render->schedule_redraw();
    }

    void drop() {
        stop();
        if (auto view = held.lock()) {
            if (tr) view->get_transformed_node()->rem_transformer(TR_NAME);
        }
        tr.reset();
        held.reset();
    }

    void stop() {
        settle.disconnect();
        on_unmap.disconnect();
        if (springing) output->render->rem_effect(&on_frame);
        springing = false;
        if (output) output->deactivate_plugin(&grab);
        output = nullptr;
    }

  private:
    wf::wl_timer<false> settle;
};

/* Writes a picture of the view, at most max_w x max_h pixels, as raw premultiplied RGBA. */
wf::json_t save_window_picture(const wf::json_t& data) {
    auto view = wf::ipc::json_find_view_or_throw(data);
    auto path = wf::ipc::json_get_string(data, "path");
    int max_w = std::clamp((int)wf::ipc::json_get_uint64(data, "width"), 16, 2048);
    int max_h = std::clamp((int)wf::ipc::json_get_uint64(data, "height"), 16, 2048);

    wf::auxilliary_buffer_t full, small;
    view->take_snapshot(full);
    auto size = full.get_size();
    if (!full.get_buffer() || size.width <= 0 || size.height <= 0) {
        return wf::ipc::json_error("the window has no contents");
    }

    /* Leave out the shadow that apps draw around themselves: keep only the window proper */
    wf::geometry_t from{}, to{};
    from.width = size.width;
    from.height = size.height;
    if (auto toplevel = wf::toplevel_cast(view)) {
        auto box = view->get_surface_root_node()->get_bounding_box();
        auto win = toplevel->get_geometry();
        double sx = size.width / std::max(1.0, (double)box.width);
        double sy = size.height / std::max(1.0, (double)box.height);
        double x1 = std::clamp((win.x - box.x) * sx, 0.0, size.width - 1.0);
        double y1 = std::clamp((win.y - box.y) * sy, 0.0, size.height - 1.0);
        double x2 = std::clamp((win.x + win.width - box.x) * sx, x1 + 1.0, (double)size.width);
        double y2 = std::clamp((win.y + win.height - box.y) * sy, y1 + 1.0, (double)size.height);
        from.x = std::round(x1);
        from.y = std::round(y1);
        from.width = std::max(1.0, std::floor(x2 - from.x));
        from.height = std::max(1.0, std::floor(y2 - from.y));
    }

    double fit = std::min({1.0, max_w / (double)from.width, max_h / (double)from.height});
    wf::dimensions_t out = {std::max(1, (int)(from.width * fit)), std::max(1, (int)(from.height * fit))};
    if (small.allocate(out) == wf::buffer_reallocation_result_t::FAILED) {
        return wf::ipc::json_error("out of memory");
    }
    to.width = out.width;
    to.height = out.height;
    small.get_renderbuffer().blit(full, from, to);

    std::vector<uint8_t> pixels((size_t)out.width * out.height * 4);
    wlr_texture_read_pixels_options opts = {
        .data = pixels.data(),
        .format = DRM_FORMAT_ABGR8888,
        .stride = (uint32_t)out.width * 4,
        .dst_x = 0,
        .dst_y = 0,
        .src_box = {0, 0, 0, 0},
    };
    if (!small.get_texture() || !wlr_texture_read_pixels(small.get_texture(), &opts)) {
        return wf::ipc::json_error("could not read the picture");
    }

    FILE *f = fopen(path.c_str(), "wb");
    if (!f) return wf::ipc::json_error("could not write the picture");
    bool ok = fwrite(pixels.data(), 1, pixels.size(), f) == pixels.size();
    ok = (fclose(f) == 0) && ok;
    if (!ok) return wf::ipc::json_error("could not write the picture");

    auto reply = wf::ipc::json_ok();
    reply["width"] = out.width;
    reply["height"] = out.height;
    return reply;
}

/* Noted on a screen while its on-screen keyboard is open: the free area without the keyboard */
struct area_without_keyboard_t : public wf::custom_data_t {
    wf::geometry_t area{};
    wf::dimensionsf_t screen{};
};

wf::geometry_t area_without_keyboard(wf::output_t *output) {
    auto noted = output->get_data<area_without_keyboard_t>();
    return noted ? noted->area : output->workarea->get_workarea();
}

/* The size and place a window had before turning the tablet made it too big for the screen. */
struct size_before_turn_t : public wf::custom_data_t {
    wf::geometry_t original{};
    wf::geometry_t fitted{};
    wf::geometry_t area{};
    bool portrait = false;
};

/* Noted on windows that filled the screen when it was turned */
struct full_at_turn_t : public wf::custom_data_t {};

/* Wayfire moves windows when the screen changes shape, but does not resize them, so a wide window hung off
 * the side of a portrait screen with its close button out of reach. */
class fit_after_turn_t {
    std::map<wf::output_t*, wf::dimensionsf_t> last_size;

    static bool same_size(const wf::geometry_t& a, const wf::geometry_t& b) {
        return std::abs(a.width - b.width) < 2 && std::abs(a.height - b.height) < 2;
    }

    void fit(wayfire_toplevel_view view, const wf::geometry_t& area, bool portrait) {
        auto now = view->get_geometry();
        auto want = now;
        auto saved = view->get_data<size_before_turn_t>();
        bool resized_since = saved && !same_size(now, saved->fitted);
        if (saved && (resized_since || saved->portrait == portrait)) {
            if (!resized_since) {
                want = saved->original;
                want.x *= area.width / saved->area.width;
                want.y *= area.height / saved->area.height;
            }
            view->erase_data<size_before_turn_t>();
            saved = nullptr;
        }

        auto fitted = want;
        fitted.width = std::min(want.width, area.width);
        fitted.height = std::min(want.height, area.height);
        fitted.x = std::clamp(want.x, area.x, area.x + area.width - fitted.width);
        fitted.y = std::clamp(want.y, area.y, area.y + area.height - fitted.height);
        if (!same_size(fitted, want) && !saved) {
            auto before = std::make_unique<size_before_turn_t>();
            before->original = want;
            before->fitted = fitted;
            before->area = area;
            before->portrait = !portrait;
            view->store_data(std::move(before));
        }
        if (fitted != now) view->set_geometry(fitted);
    }

    wf::signal::connection_t<wf::output_layout_configuration_changed_signal> on_change =
        [this] (wf::output_layout_configuration_changed_signal*) {
        for (auto output : wf::get_core().output_layout->get_outputs()) {
            auto known = last_size.find(output);
            if (known == last_size.end() || known->second == output->get_screen_size()) continue;
            for (auto& view : output->wset()->get_views(wf::WSET_MAPPED_ONLY)) {
                if (view->toplevel()->current().tiled_edges == wf::TILED_EDGES_ALL) {
                    view->store_data(std::make_unique<full_at_turn_t>());
                }
            }
        }
        /* Panels take their new place first */
        settle.set_timeout(250, [this] () { check(); });
        settle_apps.set_timeout(600, [this] () { center_smaller_ones(); });
    };

    /* AshlarOS apps fill an upright screen, and become windows again when it is turned back. The place Wayfire
     * gives them then is a leftover of the other shape: at the left edge, or hanging over the bottom. */
    void center_smaller_ones() {
        for (auto output : wf::get_core().output_layout->get_outputs()) {
            auto area = area_without_keyboard(output);
            for (auto& view : output->wset()->get_views(wf::WSET_MAPPED_ONLY)) {
                if (!view->has_data<full_at_turn_t>()) continue;
                view->erase_data<full_at_turn_t>();
                auto state = view->toplevel()->pending();
                if (state.tiled_edges || state.fullscreen) continue;
                auto place = state.geometry;
                place.width = std::min(place.width, area.width);
                place.height = std::min(place.height, area.height);
                place.x = area.x + std::floor((area.width - place.width) / 2);
                place.y = area.y + std::floor((area.height - place.height) / 2);
                view->set_geometry(place);
            }
        }
    }

    void check() {
        for (auto output : wf::get_core().output_layout->get_outputs()) {
            auto size = output->get_screen_size();
            auto known = last_size.find(output);
            bool turned = known != last_size.end() && known->second != size;
            last_size[output] = size;
            if (!turned) continue;
            auto area = output->workarea->get_workarea();
            for (auto& view : output->wset()->get_views(wf::WSET_MAPPED_ONLY)) {
                auto state = view->toplevel()->current();
                if (state.fullscreen) continue;
                if (state.tiled_edges == wf::TILED_EDGES_ALL) {
                    if (view->get_geometry() != area) view->set_geometry(area);
                } else if (!state.tiled_edges) {
                    fit(view, area_without_keyboard(output), size.height > size.width);
                }
            }
        }
    }

  public:
    void start() {
        wf::get_core().output_layout->connect(&on_change);
        check();
    }

    void stop() {
        on_change.disconnect();
        settle.disconnect();
        settle_apps.disconnect();
    }

  private:
    wf::wl_timer<false> settle;
    wf::wl_timer<false> settle_apps;
};

/* Where a window was before it made room for the on-screen keyboard */
struct place_before_keyboard_t : public wf::custom_data_t {
    wf::geometry_t original{};
    wf::geometry_t fitted{};
};

/* The on-screen keyboard covered the lower part of a window, often with the text field in it. Maximized windows
 * and halves make room for it (ashlar-snap). This does the same for the other window that gets the text, and
 * puts it back when the keyboard is gone. */
class room_for_keyboard_t {
    static constexpr double LEAST_HEIGHT = 100; /* Less than that is the taskbar, not a keyboard */

    static void make_room(wayfire_toplevel_view view, const wf::geometry_t& area) {
        auto state = view->toplevel()->pending();
        if (!view->is_mapped() || view->minimized || state.fullscreen || state.tiled_edges) return;
        auto fitted = state.geometry;
        fitted.height = std::min(fitted.height, area.height);
        fitted.y = std::clamp(fitted.y, area.y, area.y + area.height - fitted.height);
        if (fitted == state.geometry) return;
        auto before = view->get_data<place_before_keyboard_t>();
        if (!before || !same_place(state.geometry, before->fitted)) {
            view->get_data_safe<place_before_keyboard_t>()->original = state.geometry;
        }
        view->get_data<place_before_keyboard_t>()->fitted = fitted;
        view->set_geometry(fitted);
    }

    /* An app may refuse to be so low, so the height says nothing. */
    static bool same_place(const wf::geometry_t& a, const wf::geometry_t& b) {
        return std::abs(a.x - b.x) < 2 && std::abs(a.y - b.y) < 2 && std::abs(a.width - b.width) < 2;
    }

    static bool is_open(wf::output_t *output) { return output->has_data<area_without_keyboard_t>(); }

    static void put_back(wf::output_t *output) {
        output->erase_data<area_without_keyboard_t>();
        for (auto& view : output->wset()->get_views()) {
            auto before = view->get_data<place_before_keyboard_t>();
            if (!before) continue;
            auto state = view->toplevel()->pending();
            bool untouched = same_place(state.geometry, before->fitted) && !state.fullscreen && !state.tiled_edges;
            auto original = before->original;
            view->erase_data<place_before_keyboard_t>();
            if (untouched) view->set_geometry(original);
        }
    }

    /* How high the app itself made this window, or 0. Check the view's live surface first
     * before scanning all Wayland client resources (which is only needed before map). */
    static double height_from_app(wf::view_interface_t *view) {
        if (auto *live = view->get_wlr_surface()) {
            if (auto *xdg = wlr_xdg_surface_try_from_wlr_surface(live)) {
                return xdg->geometry.height;
            }
        }
        struct search_t {
            void *view;
            double height;
        } search{view, 0};
        wl_client *client;
        wl_client_for_each(client, wl_display_get_client_list(wf::get_core().display)) {
            wl_client_for_each_resource(client, [] (wl_resource *resource, void *data) {
                auto search = static_cast<search_t*>(data);
                if (std::string(wl_resource_get_class(resource)) != "xdg_surface") return WL_ITERATOR_CONTINUE;
                auto surface = wlr_xdg_surface_from_resource(resource);
                if (!surface || surface->data != search->view) return WL_ITERATOR_CONTINUE;
                search->height = surface->geometry.height;
                return WL_ITERATOR_STOP;
            }, &search);
        }
        return search.height;
    }

    void make_room_for_active() {
        auto view = wf::toplevel_cast(wf::get_core().seat->get_active_view());
        auto output = view ? view->get_output() : nullptr;
        if (output && is_open(output)) make_room(view, output->workarea->get_workarea());
    }

    wf::signal::connection_t<wf::workarea_changed_signal> on_workarea = [this] (wf::workarea_changed_signal *ev) {
        auto now = ev->new_workarea;
        bool was_open = is_open(ev->output);
        auto without = was_open ? area_without_keyboard(ev->output) : ev->old_workarea;
        auto screen = ev->output->get_screen_size();
        if (was_open) {
            auto before = ev->output->get_data<area_without_keyboard_t>()->screen;
            if (before != screen) { /* The tablet was turned, and the keyboard is still open */
                put_back(ev->output);
                without.width += screen.width - before.width;
                without.height += screen.height - before.height;
                /* Apps may still change their windows for the new shape */
                after_turn.set_timeout(1000, [this] () { make_room_for_active(); });
            }
        }
        if (now.width == without.width && without.height - now.height >= LEAST_HEIGHT) {
            auto noted = ev->output->get_data_safe<area_without_keyboard_t>();
            noted->area = without;
            noted->screen = screen;
            make_room_for_active();
        } else if (was_open) {
            put_back(ev->output);
        }
    };
    wf::signal::connection_t<wf::keyboard_focus_changed_signal> on_focus =
        [this] (wf::keyboard_focus_changed_signal*) {
        /* The keyboard mostly closes now, and a new window has no place yet. */
        settle.set_timeout(300, [this] () { make_room_for_active(); });
    };
    /* Wayfire makes new windows no higher than the free area. Note before that how high this one wants to be, */
    wf::signal::connection_t<wf::txn::new_transaction_signal> on_new_tx = [] (wf::txn::new_transaction_signal *ev) {
        for (const auto& object : ev->tx->get_objects()) {
            auto toplevel = std::dynamic_pointer_cast<wf::toplevel_t>(object);
            if (!toplevel || toplevel->current().mapped || !toplevel->pending().mapped) continue;
            auto view = wf::find_view_for_toplevel(toplevel);
            if (!view || !view->get_output() || !is_open(view->get_output())) continue;
            if (double height = height_from_app(view.get())) {
                view->get_data_safe<place_before_keyboard_t>()->original.height = height;
            }
        }
    };
    /* and once it has a place, where it would be without the keyboard. */
    wf::signal::connection_t<wf::view_mapped_signal> on_mapped = [] (wf::view_mapped_signal *ev) {
        auto view = wf::toplevel_cast(ev->view);
        auto before = view ? view->get_data<place_before_keyboard_t>() : nullptr;
        if (!before) return;
        auto state = view->toplevel()->pending();
        double height = before->original.height + state.margins.top + state.margins.bottom;
        if (!view->get_output() || height <= state.geometry.height) {
            view->erase_data<place_before_keyboard_t>();
            return;
        }
        auto area = area_without_keyboard(view->get_output());
        before->original = before->fitted = state.geometry;
        before->original.height = std::min(height, area.height);
        before->original.y = area.y + (area.height - before->original.height) / 2;
    };
    wf::wl_timer<false> settle, after_turn;
    wf::signal::connection_t<wf::output_added_signal> on_output =
        [this] (wf::output_added_signal *ev) { ev->output->connect(&on_workarea); };

  public:
    void start() {
        auto& layout = wf::get_core().output_layout;
        for (auto output : layout->get_outputs()) output->connect(&on_workarea);
        layout->connect(&on_output);
        wf::get_core().connect(&on_focus);
        wf::get_core().connect(&on_mapped);
        wf::get_core().tx_manager->connect(&on_new_tx);
    }

    void stop() {
        on_workarea.disconnect();
        on_focus.disconnect();
        on_mapped.disconnect();
        on_new_tx.disconnect();
        on_output.disconnect();
        settle.disconnect();
        after_turn.disconnect();
        for (auto output : wf::get_core().output_layout->get_outputs()) put_back(output);
    }
};

/* Some apps, LocalSend for one, take their real size only after the window has been placed, and then reach past
 * the edge of the screen, where nobody can tap their close button. Look again shortly after a window opens. */
class fit_new_windows_t {
    static constexpr int CHECK_EVERY_MS = 500, CHECKS = 5;

    struct fresh_t {
        std::weak_ptr<wf::view_interface_t> view;
        int checks_left;
    };
    std::vector<fresh_t> fresh;
    wf::wl_timer<true> timer;

    static void fit(wayfire_toplevel_view view) {
        auto output = view->get_output();
        auto state = view->toplevel()->pending();
        if (!output || !view->is_mapped() || view->minimized || state.fullscreen || state.tiled_edges ||
            state.geometry != view->toplevel()->current().geometry ||
            view->has_data<place_before_keyboard_t>()) return;
        auto area = area_without_keyboard(output);
        auto fitted = state.geometry;
        fitted.width = std::min(fitted.width, area.width);
        fitted.height = std::min(fitted.height, area.height);
        fitted.x = std::clamp(fitted.x, area.x, area.x + area.width - fitted.width);
        fitted.y = std::clamp(fitted.y, area.y, area.y + area.height - fitted.height);
        if (fitted != state.geometry) view->set_geometry(fitted);
    }

    wf::signal::connection_t<wf::view_mapped_signal> on_mapped = [this] (wf::view_mapped_signal *ev) {
        if (!wf::toplevel_cast(ev->view)) return;
        fresh.push_back({ev->view->weak_from_this(), CHECKS});
        if (timer.is_connected()) return;
        timer.set_timeout(CHECK_EVERY_MS, [this] () {
            for (auto& entry : fresh) {
                auto view = entry.view.lock();
                /* A finger on the screen may be moving the window */
                if (!view || --entry.checks_left < 0) entry.checks_left = 0;
                else if (wf::get_core().get_touch_state().fingers.empty()) fit(wf::toplevel_cast(wayfire_view{view.get()}));
            }
            std::erase_if(fresh, [] (const fresh_t& e) { return e.checks_left <= 0; });
            return !fresh.empty();
        });
    };

  public:
    void start() { wf::get_core().connect(&on_mapped); }
    void stop() {
        on_mapped.disconnect();
        timer.disconnect();
        fresh.clear();
    }
};

/* Wayfire 0.11.0 only tells a text field's app that its window has the focus when the app already asked for a
 * keyboard, and apps ask only after they were told. So KeyboardPOP never opened by itself. Tell them here; once
 * an app has asked, Wayfire looks after it. */
class text_focus_t {
    wf::signal::connection_t<wf::keyboard_focus_changed_signal> on_focus =
        [] (wf::keyboard_focus_changed_signal *ev) {
        auto manager = wf::get_core().protocols.text_input;
        if (!manager) return;
        auto view = wf::node_to_view(ev->new_focus);
        auto surface = view ? view->get_wlr_surface() : nullptr;
        wlr_text_input_v3 *input;
        wl_list_for_each(input, &manager->text_inputs, link) {
            if (input->current_enabled || input->focused_surface == surface) continue;
            if (input->focused_surface) wlr_text_input_v3_send_leave(input);
            if (surface && wl_resource_get_client(input->resource) == wl_resource_get_client(surface->resource)) {
                wlr_text_input_v3_send_enter(input, surface);
            }
        }
    };

  public:
    void start() { wf::get_core().connect(&on_focus); }
    void stop() { on_focus.disconnect(); }
};

class ashlar_glass_anim_plugin_t : public wf::plugin_interface_t {
    wf::shared_data::ref_ptr_t<wf::animate::animate_effects_registry_t> registry;
    wf::shared_data::ref_ptr_t<wf::ipc::method_repository_t> ipc;
    pulled_window_t pulled;
    fit_after_turn_t fit_after_turn;
    room_for_keyboard_t room_for_keyboard;
    fit_new_windows_t fit_new_windows;
    text_focus_t text_focus;

    /* A finger on the last pixel reports exactly 1.0, which Wayfire maps to just outside the
     * screen. Its move plugin then drops the snap, so dragging a window to the right (or bottom)
     * edge showed the preview but left the window floating. Keep touches inside the screen. */
    wf::signal::connection_t<wf::input_event_signal<wlr_touch_motion_event>> on_touch_motion =
        [=] (wf::input_event_signal<wlr_touch_motion_event> *ev) {
        ev->event->x = std::clamp(ev->event->x, 0.0, 0.9995);
        ev->event->y = std::clamp(ev->event->y, 0.0, 0.9995);
    };

    wf::signal::connection_t<wf::view_unmapped_signal> on_view_unmapped =
        [] (wf::view_unmapped_signal *ev) {
        if (ev && ev->view) g_taskbar_targets.remove(ev->view->get_id());
    };

  public:
    void init() override {
        wf::get_core().connect(&on_touch_motion);
        wf::get_core().connect(&on_view_unmapped);
        fit_after_turn.start();
        room_for_keyboard.start();
        fit_new_windows.start();
        text_focus.start();
        registry->register_effect("glass-pop", wf::animate::effect_description_t{
            .generator = []() { return std::make_unique<glass_pop_animation_t>(); },
            .default_duration = []() {
                return wf::animation_description_t{
                    .length_ms = 220,
                    .easing = wf::animation::smoothing::linear,
                    .easing_name = "linear",
                };
            },
        });
        registry->register_effect("glass-dock", wf::animate::effect_description_t{
            .generator = []() { return std::make_unique<glass_dock_animation_t>(); },
            .default_duration = []() {
                return wf::animation_description_t{
                    .length_ms = 280,
                    .easing = wf::animation::smoothing::linear,
                    .easing_name = "linear",
                };
            },
        });
        ipc->register_method("ashlar/window-picture", save_window_picture);
        ipc->register_method("ashlar/taskbar-targets", [] (wf::json_t data) {
            g_taskbar_targets.replace(data);
            return wf::ipc::json_ok();
        });
        ipc->register_method("ashlar/pull-window", [this] (wf::json_t data) {
            auto phase = wf::ipc::json_get_string(data, "phase");
            double x = wf::ipc::json_get_double(data, "x");
            double y = wf::ipc::json_get_double(data, "y");
            if (phase == "begin") {
                if (!pulled.begin(x, y)) return wf::ipc::json_error("no window to pull");
            } else if (phase == "move") {
                pulled.move(x, y);
            } else if (phase == "drop") {
                pulled.drop();
            } else {
                pulled.end(phase == "close");
            }
            return wf::ipc::json_ok();
        });
        LOGI("ashlar-glass-anim: registered glass-pop, glass-dock and taskbar-targets");
    }

    void fini() override {
        on_view_unmapped.disconnect();
        g_taskbar_targets.clear();
        pulled.drop();
        fit_after_turn.stop();
        fit_new_windows.stop();
        room_for_keyboard.stop();
        text_focus.stop();
        ipc->unregister_method("ashlar/window-picture");
        ipc->unregister_method("ashlar/taskbar-targets");
        ipc->unregister_method("ashlar/pull-window");
        registry->unregister_effect("glass-pop");
        registry->unregister_effect("glass-dock");
    }

    int get_order_hint() const override {
        return -10;
    }
};

} // namespace

DECLARE_WAYFIRE_PLUGIN(ashlar_glass_anim_plugin_t);
