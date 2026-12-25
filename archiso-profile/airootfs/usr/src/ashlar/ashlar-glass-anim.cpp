/*
 * ashlar-glass-anim.cpp — Authentic Glass Desktop DWM animations for Wayfire 0.11+
 *
 * Registers two bespoke effects into Wayfire's [animate] effects registry:
 *   - glass-pop  (open_animation / close_animation):
 *       Open:  gentle scale 0.90 -> 1.00, subtle lift +14px -> 0, alpha 0 -> 1 (240ms)
 *       Close: gentle scale 1.00 -> 0.91, subtle recede 0 -> +10px, alpha 1 -> 0 (210ms)
 *   - glass-dock (minimize_animation):
 *       Minimize: glides & shrinks smoothly down into the bottom Prism Bar (scale 1.0 -> 0.28,
 *                 y -> bottom of output, alpha 1 -> 0, 260ms)
 *       Restore:  rises & expands smoothly back up from the bottom Prism Bar (260ms)
 *
 * Compiled strictly for baseline x86-64 (NO AVX/AVX2) for Surface Go 2 compatibility.
 */

#include <wayfire/plugin.hpp>
#include <wayfire/core.hpp>
#include <wayfire/output.hpp>
#include <wayfire/view.hpp>
#include <wayfire/toplevel-view.hpp>
#include <wayfire/view-transform.hpp>
#include <wayfire/plugins/animate/animate.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/plugins/common/shared-core-data.hpp>
#include <wayfire/util/log.hpp>

#include <algorithm>
#include <cmath>
#include <memory>
#include <string>

namespace {

static constexpr const char *GLASS_TR_NAME = "ashlar-glass-anim-2d";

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
    return (u < 0.5) ? (4.0 * u * u * u) : (1.0 - std::pow(-2.0 * u + 2.0, 3.0) / 2.0);
}

class glass_pop_animation_t : public wf::animate::animation_base_t {
    wayfire_view view;
    wf::animation::duration_t prog;
    bool hiding = false;
    bool initialized = false;

  public:
    void init(wayfire_view v, wf::animation_description_t dur, wf::animate::animation_type type) override {
        view = v;
        hiding = (type & WF_ANIMATE_HIDING_ANIMATION) != 0;
        if (dur.length_ms <= 0) dur.length_ms = hiding ? 210 : 240;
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
        double e = hiding ? ease_in_cubic(raw) : ease_out_cubic(raw);

        double s, ty, a;
        if (!hiding) {
            /* Open: gentle scale 0.90 -> 1.00, soft lift +14px -> 0, alpha 0 -> 1 */
            s  = 0.90 + 0.10 * e;
            ty = 14.0 * (1.0 - e);
            a  = std::clamp(e * 1.15, 0.0, 1.0);
        } else {
            /* Close: gentle dissolve & subtle recede 1.00 -> 0.91, y 0 -> +10px, alpha 1 -> 0 */
            s  = 1.00 - 0.09 * e;
            ty = 10.0 * e;
            a  = std::clamp(1.0 - e, 0.0, 1.0);
        }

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
    double drop_y = 320.0;

  public:
    void init(wayfire_view v, wf::animation_description_t dur, wf::animate::animation_type type) override {
        view = v;
        hiding = (type & WF_ANIMATE_HIDING_ANIMATION) != 0;
        if (dur.length_ms <= 0) dur.length_ms = 260;

        /* Compute smooth downward glide distance toward the bottom Prism Bar */
        if (auto out = view->get_output()) {
            auto og = out->get_layout_geometry();
            auto vg = view->get_bounding_box();
            double view_cy = vg.y + vg.height * 0.5;
            double target_y = og.height - 24.0;
            drop_y = std::clamp(target_y - view_cy, 160.0, static_cast<double>(og.height) * 0.75);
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
        double e = ease_in_out_cubic(raw);

        double s, ty, a;
        if (hiding) {
            /* Minimize: smoothly glide & shrink down into bottom Prism Bar */
            s  = 1.00 - 0.72 * e;
            ty = drop_y * e;
            a  = std::clamp(1.0 - e * 1.15, 0.0, 1.0);
        } else {
            /* Restore: smoothly rise & expand back up from bottom Prism Bar */
            s  = 0.28 + 0.72 * e;
            ty = drop_y * (1.0 - e);
            a  = std::clamp(e * 1.20, 0.0, 1.0);
        }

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

    ~glass_dock_animation_t() override {
        if (initialized && view) {
            view->get_transformed_node()->rem_transformer(GLASS_TR_NAME);
        }
    }
};

class ashlar_glass_anim_plugin_t : public wf::plugin_interface_t {
    wf::shared_data::ref_ptr_t<wf::animate::animate_effects_registry_t> registry;

    /* A finger on the last pixel reports exactly 1.0, which Wayfire maps to just outside the
     * screen. Its move plugin then drops the snap, so dragging a window to the right (or bottom)
     * edge showed the preview but left the window floating. Keep touches inside the screen. */
    wf::signal::connection_t<wf::input_event_signal<wlr_touch_motion_event>> on_touch_motion =
        [=] (wf::input_event_signal<wlr_touch_motion_event> *ev) {
        ev->event->x = std::clamp(ev->event->x, 0.0, 0.9995);
        ev->event->y = std::clamp(ev->event->y, 0.0, 0.9995);
    };

  public:
    void init() override {
        wf::get_core().connect(&on_touch_motion);
        registry->register_effect("glass-pop", wf::animate::effect_description_t{
            .generator = []() { return std::make_unique<glass_pop_animation_t>(); },
            .default_duration = []() {
                return wf::animation_description_t{
                    .length_ms = 230,
                    .easing = wf::animation::smoothing::linear,
                    .easing_name = "linear",
                };
            },
        });
        registry->register_effect("glass-dock", wf::animate::effect_description_t{
            .generator = []() { return std::make_unique<glass_dock_animation_t>(); },
            .default_duration = []() {
                return wf::animation_description_t{
                    .length_ms = 260,
                    .easing = wf::animation::smoothing::linear,
                    .easing_name = "linear",
                };
            },
        });
        LOGI("ashlar-glass-anim: registered glass-pop and glass-dock effects");
    }

    void fini() override {
        registry->unregister_effect("glass-pop");
        registry->unregister_effect("glass-dock");
    }

    int get_order_hint() const override {
        return -10;
    }
};

} // namespace

DECLARE_WAYFIRE_PLUGIN(ashlar_glass_anim_plugin_t);
