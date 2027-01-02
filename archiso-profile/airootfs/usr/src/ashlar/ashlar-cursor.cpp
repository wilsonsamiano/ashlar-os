/*
 * ashlar-cursor.cpp — Theme-matching GPU cursor animations for Ashlar OS (Wayfire 0.11+).
 *
 * Renders silky, renderer-agnostic (GLES, Vulkan, software, rotated & HiDPI outputs) cursor
 * animations in Wayfire's OVERLAY scene layer, completely click-through and with ZERO idle CPU
 * usage (frame hooks detach the instant effects settle).
 *
 * Animation styles (hot-reloaded from [ashlar-cursor] in wayfire.ini):
 *   - glass_ripple  : Translucent frosted-glass specular ring on click + subtle glint wake on fast sweeps
 *   - crystal_spark : 4 faceted Ashlar diamond crystals bursting from clicks + delicate crystalline motes
 *   - aurora        : Velvety theme-blended aurora ribbon trailing motion + luminous wave click pulse
 *   - halo_pulse    : Soft breathing ambient halo around active cursor + crisp sonar click pulse
 *   - soft_bloom    : Gentle pearlescent watercolor bloom on click + floating translucent dew motes
 *   - crisp_ring    : Minimal single precision click ring, zero motion trail
 *   - none          : Completely off
 *
 * Plus Shake-to-Locate: rapid mouse/touchpad shake smoothly expands a luminous frosted-glass
 * locator ring with Ashlar stone ticks around the pointer, then springs back cleanly.
 *
 * Exposes Wayfire IPC method `ashlar/cursor-ping` for live previews from Settings.
 * Compiled strictly for baseline x86-64 (NO AVX/AVX2) for Surface Go 2 compatibility.
 */

#include <wayfire/plugin.hpp>
#include <wayfire/core.hpp>
#include <wayfire/output.hpp>
#include <wayfire/output-layout.hpp>
#include <wayfire/per-output-plugin.hpp>
#include <wayfire/plugins/common/cairo-util.hpp>
#include <wayfire/plugins/common/shared-core-data.hpp>
#include <wayfire/plugins/ipc/ipc-helpers.hpp>
#include <wayfire/plugins/ipc/ipc-method-repository.hpp>
#include <wayfire/render-manager.hpp>
#include <wayfire/scene-operations.hpp>
#include <wayfire/scene-render.hpp>
#include <wayfire/scene.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/util.hpp>
#include <wayfire/util/log.hpp>

#include <cairo.h>
#include <linux/input-event-codes.h>

extern "C" {
#include <wlr/types/wlr_cursor.h>
#include <wlr/types/wlr_pointer.h>
#include <wlr/types/wlr_touch.h>
}

#include <algorithm>
#include <array>
#include <cmath>
#include <deque>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace {

static constexpr double PI = 3.14159265358979323846;

enum class anim_style_t {
    GLASS_RIPPLE,
    CRYSTAL_SPARK,
    AURORA,
    HALO_PULSE,
    SOFT_BLOOM,
    CRISP_RING,
    NONE,
};

static anim_style_t parse_style(const std::string& name) {
    if (name == "crystal_spark") return anim_style_t::CRYSTAL_SPARK;
    if (name == "aurora")        return anim_style_t::AURORA;
    if (name == "halo_pulse")    return anim_style_t::HALO_PULSE;
    if (name == "soft_bloom")    return anim_style_t::SOFT_BLOOM;
    if (name == "crisp_ring")    return anim_style_t::CRISP_RING;
    if (name == "none")          return anim_style_t::NONE;
    return anim_style_t::GLASS_RIPPLE;
}

static double ease_out_cubic(double t) {
    double u = 1.0 - std::clamp(t, 0.0, 1.0);
    return 1.0 - u * u * u;
}

static double ease_out_quint(double t) {
    double u = 1.0 - std::clamp(t, 0.0, 1.0);
    double u2 = u * u;
    return 1.0 - u2 * u2 * u;
}

static wf::color_t mix_color(const wf::color_t& a, const wf::color_t& b, double t) {
    t = std::clamp(t, 0.0, 1.0);
    return {
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    };
}

static inline void cairo_quadratic_curve_to(cairo_t *cr, double cx, double cy, double x, double y) {
    double x0 = 0, y0 = 0;
    cairo_get_current_point(cr, &x0, &y0);
    cairo_curve_to(cr,
        x0 + (2.0 / 3.0) * (cx - x0), y0 + (2.0 / 3.0) * (cy - y0),
        x + (2.0 / 3.0) * (cx - x), y + (2.0 / 3.0) * (cy - y),
        x, y);
}

/* Sprite atlas baked with Cairo into renderer-agnostic wf::owned_texture_t (GLES/Vulkan/Pixman). */
struct sprite_atlas_t {
    wf::owned_texture_t glass_ring;
    wf::owned_texture_t double_ring;
    wf::owned_texture_t crystal_diamond;
    wf::owned_texture_t spark_star;
    wf::owned_texture_t aurora_orb;
    wf::owned_texture_t soft_bloom;
    wf::owned_texture_t crisp_ring;
    wf::owned_texture_t locate_ring;

    wf::color_t last_primary{0, 0, 0, -1};
    wf::color_t last_accent{0, 0, 0, -1};

    bool valid_for(const wf::color_t& primary, const wf::color_t& accent) const {
        return glass_ring.get_texture() && primary == last_primary && accent == last_accent;
    }

    static wf::owned_texture_t bake(int side, auto&& draw_fn) {
        cairo_surface_t *surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, side, side);
        cairo_t *cr = cairo_create(surface);
        cairo_set_operator(cr, CAIRO_OPERATOR_SOURCE);
        cairo_set_source_rgba(cr, 0, 0, 0, 0);
        cairo_paint(cr);
        cairo_set_operator(cr, CAIRO_OPERATOR_OVER);
        draw_fn(cr, static_cast<double>(side));
        cairo_destroy(cr);
        wf::owned_texture_t tex{surface};
        cairo_surface_destroy(surface);
        return tex;
    }

    void rebuild(const wf::color_t& col, const wf::color_t& acc) {
        last_primary = col;
        last_accent = acc;
        wf::color_t white{1.0, 1.0, 1.0, 1.0};
        wf::color_t rim = mix_color(col, acc, 0.28);

        /* 1. Glass Ripple ring: translucent outer aura + theme rim + crisp top-left specular arc */
        glass_ring = bake(160, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            double r = s * 0.38;
            /* Soft glow band around ring */
            auto *glow = cairo_pattern_create_radial(c, c, r * 0.68, c, c, r * 1.24);
            cairo_pattern_add_color_stop_rgba(glow, 0.0, col.r, col.g, col.b, 0.0);
            cairo_pattern_add_color_stop_rgba(glow, 0.52, col.r, col.g, col.b, 0.36);
            cairo_pattern_add_color_stop_rgba(glow, 0.72, acc.r, acc.g, acc.b, 0.20);
            cairo_pattern_add_color_stop_rgba(glow, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, glow);
            cairo_paint(cr);
            cairo_pattern_destroy(glow);

            /* Subtle dark glass shadow rim so ring stays crisp on bright white pages */
            cairo_set_line_width(cr, s * 0.056);
            cairo_set_source_rgba(cr, 0.04, 0.08, 0.14, 0.22);
            cairo_arc(cr, c, c, r, 0, 2.0 * PI);
            cairo_stroke(cr);

            /* Main frosted theme ring stroke */
            cairo_set_line_width(cr, s * 0.038);
            cairo_set_source_rgba(cr, rim.r, rim.g, rim.b, 0.92);
            cairo_arc(cr, c, c, r, 0, 2.0 * PI);
            cairo_stroke(cr);

            /* Crisp specular glass crescent along top-left & subtle opposite corner glint */
            cairo_set_line_cap(cr, CAIRO_LINE_CAP_ROUND);
            cairo_set_line_width(cr, s * 0.022);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.90);
            cairo_arc(cr, c, c, r, PI * 0.92, PI * 1.62);
            cairo_stroke(cr);

            cairo_set_line_width(cr, s * 0.016);
            cairo_set_source_rgba(cr, acc.r, acc.g, acc.b, 0.70);
            cairo_arc(cr, c, c, r, PI * 0.02, PI * 0.42);
            cairo_stroke(cr);
        });

        /* 2. Double glass ring for right/secondary click */
        double_ring = bake(160, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            auto *glow = cairo_pattern_create_radial(c, c, s * 0.16, c, c, s * 0.48);
            cairo_pattern_add_color_stop_rgba(glow, 0.0, col.r, col.g, col.b, 0.0);
            cairo_pattern_add_color_stop_rgba(glow, 0.60, col.r, col.g, col.b, 0.30);
            cairo_pattern_add_color_stop_rgba(glow, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, glow);
            cairo_paint(cr);
            cairo_pattern_destroy(glow);

            cairo_set_line_width(cr, s * 0.026);
            cairo_set_source_rgba(cr, rim.r, rim.g, rim.b, 0.88);
            cairo_arc(cr, c, c, s * 0.39, 0, 2.0 * PI);
            cairo_stroke(cr);

            cairo_set_line_width(cr, s * 0.018);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.72);
            cairo_arc(cr, c, c, s * 0.27, 0, 2.0 * PI);
            cairo_stroke(cr);
        });

        /* 3. Faceted Ashlar diamond crystal */
        crystal_diamond = bake(96, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            double r = s * 0.36;
            auto *halo = cairo_pattern_create_radial(c, c, 0, c, c, s * 0.48);
            cairo_pattern_add_color_stop_rgba(halo, 0.0, acc.r, acc.g, acc.b, 0.45);
            cairo_pattern_add_color_stop_rgba(halo, 0.5, col.r, col.g, col.b, 0.16);
            cairo_pattern_add_color_stop_rgba(halo, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, halo);
            cairo_paint(cr);
            cairo_pattern_destroy(halo);

            /* Left bright facet */
            cairo_move_to(cr, c, c - r);
            cairo_line_to(cr, c - r * 0.68, c);
            cairo_line_to(cr, c, c + r);
            cairo_close_path(cr);
            cairo_set_source_rgba(cr, acc.r, acc.g, acc.b, 0.94);
            cairo_fill(cr);

            /* Right theme facet */
            cairo_move_to(cr, c, c - r);
            cairo_line_to(cr, c + r * 0.68, c);
            cairo_line_to(cr, c, c + r);
            cairo_close_path(cr);
            cairo_set_source_rgba(cr, col.r, col.g, col.b, 0.92);
            cairo_fill(cr);

            /* Specular white rim */
            cairo_move_to(cr, c, c - r);
            cairo_line_to(cr, c + r * 0.68, c);
            cairo_line_to(cr, c, c + r);
            cairo_line_to(cr, c - r * 0.68, c);
            cairo_close_path(cr);
            cairo_set_line_width(cr, s * 0.028);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.85);
            cairo_stroke(cr);
        });

        /* 4. 4-point luminous spark star */
        spark_star = bake(64, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            double r = s * 0.42;
            double m = s * 0.09;
            auto *halo = cairo_pattern_create_radial(c, c, 0, c, c, s * 0.46);
            cairo_pattern_add_color_stop_rgba(halo, 0.0, white.r, white.g, white.b, 0.80);
            cairo_pattern_add_color_stop_rgba(halo, 0.4, col.r, col.g, col.b, 0.35);
            cairo_pattern_add_color_stop_rgba(halo, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, halo);
            cairo_paint(cr);
            cairo_pattern_destroy(halo);

            cairo_move_to(cr, c, c - r);
            cairo_quadratic_curve_to(cr, c + m, c - m, c + r, c);
            cairo_quadratic_curve_to(cr, c + m, c + m, c, c + r);
            cairo_quadratic_curve_to(cr, c - m, c + m, c - r, c);
            cairo_quadratic_curve_to(cr, c - m, c - m, c, c - r);
            cairo_close_path(cr);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.95);
            cairo_fill(cr);
        });

        /* 5. Velvety Aurora glow orb */
        aurora_orb = bake(96, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            auto *grad = cairo_pattern_create_radial(c, c, 0, c, c, c);
            cairo_pattern_add_color_stop_rgba(grad, 0.0, acc.r, acc.g, acc.b, 0.82);
            cairo_pattern_add_color_stop_rgba(grad, 0.34, col.r, col.g, col.b, 0.52);
            cairo_pattern_add_color_stop_rgba(grad, 0.70, col.r, col.g, col.b, 0.16);
            cairo_pattern_add_color_stop_rgba(grad, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, grad);
            cairo_paint(cr);
            cairo_pattern_destroy(grad);
        });

        /* 6. Soft pearlescent bloom */
        soft_bloom = bake(160, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            auto *grad = cairo_pattern_create_radial(c, c, 0, c, c, s * 0.48);
            cairo_pattern_add_color_stop_rgba(grad, 0.0, acc.r, acc.g, acc.b, 0.24);
            cairo_pattern_add_color_stop_rgba(grad, 0.55, col.r, col.g, col.b, 0.34);
            cairo_pattern_add_color_stop_rgba(grad, 0.78, white.r, white.g, white.b, 0.42);
            cairo_pattern_add_color_stop_rgba(grad, 0.88, col.r, col.g, col.b, 0.14);
            cairo_pattern_add_color_stop_rgba(grad, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, grad);
            cairo_paint(cr);
            cairo_pattern_destroy(grad);
        });

        /* 7. Minimal crisp ring */
        crisp_ring = bake(160, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            cairo_set_line_width(cr, s * 0.022);
            cairo_set_source_rgba(cr, rim.r, rim.g, rim.b, 0.90);
            cairo_arc(cr, c, c, s * 0.40, 0, 2.0 * PI);
            cairo_stroke(cr);

            cairo_set_line_width(cr, s * 0.011);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.72);
            cairo_arc(cr, c, c, s * 0.386, 0, 2.0 * PI);
            cairo_stroke(cr);
        });

        /* 8. Shake-to-Locate frosted glass beacon ring with 4 Ashlar cardinal notches */
        locate_ring = bake(256, [&] (cairo_t *cr, double s) {
            double c = s * 0.5;
            double r = s * 0.37;
            auto *aura = cairo_pattern_create_radial(c, c, r * 0.50, c, c, s * 0.50);
            cairo_pattern_add_color_stop_rgba(aura, 0.0, col.r, col.g, col.b, 0.0);
            cairo_pattern_add_color_stop_rgba(aura, 0.48, col.r, col.g, col.b, 0.24);
            cairo_pattern_add_color_stop_rgba(aura, 0.74, acc.r, acc.g, acc.b, 0.36);
            cairo_pattern_add_color_stop_rgba(aura, 1.0, col.r, col.g, col.b, 0.0);
            cairo_set_source(cr, aura);
            cairo_paint(cr);
            cairo_pattern_destroy(aura);

            /* Subtle shadow rim for light backgrounds */
            cairo_set_line_width(cr, s * 0.044);
            cairo_set_source_rgba(cr, 0.04, 0.08, 0.14, 0.24);
            cairo_arc(cr, c, c, r, 0, 2.0 * PI);
            cairo_stroke(cr);

            /* Outer luminous ring */
            cairo_set_line_width(cr, s * 0.030);
            cairo_set_source_rgba(cr, rim.r, rim.g, rim.b, 0.94);
            cairo_arc(cr, c, c, r, 0, 2.0 * PI);
            cairo_stroke(cr);

            /* Inner frosted rim */
            cairo_set_line_width(cr, s * 0.014);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.85);
            cairo_arc(cr, c, c, r - s * 0.022, 0, 2.0 * PI);
            cairo_stroke(cr);

            /* 4 Ashlar stone directional ticks */
            cairo_set_line_cap(cr, CAIRO_LINE_CAP_ROUND);
            cairo_set_line_width(cr, s * 0.022);
            cairo_set_source_rgba(cr, white.r, white.g, white.b, 0.92);
            for (int i = 0; i < 4; ++i) {
                double a = i * (PI * 0.5);
                double r0 = r - s * 0.065;
                double r1 = r + s * 0.040;
                cairo_move_to(cr, c + std::cos(a) * r0, c + std::sin(a) * r0);
                cairo_line_to(cr, c + std::cos(a) * r1, c + std::sin(a) * r1);
                cairo_stroke(cr);
            }
        });
    }
};

struct draw_item_t {
    std::shared_ptr<wf::texture_t> tex;
    wf::geometry_t box{}; /* output-local logical coordinates */
    float alpha = 1.0f;
};

/* Click-through OVERLAY scene node per output. Draws only its active tight bounding box. */
class cursor_fx_node_t : public wf::scene::node_t {
  public:
    wf::output_t *output;
    std::vector<draw_item_t> items;
    wf::geometry_t current_bbox{0, 0, 0, 0};
    wf::geometry_t drawn_bbox{0, 0, 0, 0};

    explicit cursor_fx_node_t(wf::output_t *wo) : node_t(false), output(wo) {}

    std::string stringify() const override {
        return "ashlar-cursor-fx " + stringify_flags();
    }

    std::optional<wf::scene::input_node_t> find_node_at(const wf::pointf_t&) override {
        return {}; /* Always 100% click-through */
    }

    wf::geometry_t get_bounding_box() override {
        return current_bbox;
    }

    void set_items(std::vector<draw_item_t> next) {
        wf::geometry_t box{0, 0, 0, 0};
        bool any = false;
        for (const auto& item : next) {
            if (!item.tex || item.alpha <= 0.004f || item.box.width <= 0 || item.box.height <= 0) continue;
            if (!any) {
                box = item.box;
                any = true;
            } else {
                double x1 = std::min(box.x, item.box.x);
                double y1 = std::min(box.y, item.box.y);
                double x2 = std::max(box.x + box.width, item.box.x + item.box.width);
                double y2 = std::max(box.y + box.height, item.box.y + item.box.height);
                box = {x1, y1, x2 - x1, y2 - y1};
            }
        }
        items = std::move(next);
        wf::regionf_t dirty;
        if (drawn_bbox.width > 0 && drawn_bbox.height > 0) dirty |= drawn_bbox;
        if (box.width > 0 && box.height > 0) dirty |= box;
        current_bbox = box;
        drawn_bbox = box;
        if (!dirty.empty()) {
            wf::scene::damage_node(shared_from_this(), dirty);
        }
    }

    class instance_t : public wf::scene::simple_render_instance_t<cursor_fx_node_t> {
      public:
        using simple_render_instance_t::simple_render_instance_t;

        void render(const wf::scene::render_instruction_t& data) override {
            for (const auto& item : self->items) {
                if (!item.tex || item.alpha <= 0.004f) continue;
                data.pass->add_texture(item.tex, data.target, item.box, data.damage, item.alpha);
            }
        }
    };

    void gen_render_instances(std::vector<wf::scene::render_instance_uptr>& instances,
        wf::scene::damage_callback push_damage, wf::output_t *shown_on) override {
        if (shown_on == output) {
            instances.push_back(std::make_unique<instance_t>(this, push_damage, shown_on));
        }
    }
};

struct click_fx_t {
    double x = 0.0;
    double y = 0.0;
    int64_t start_ms = 0;
    double duration_ms = 380.0;
    bool secondary = false;
    anim_style_t style = anim_style_t::GLASS_RIPPLE;
    double base_scale = 1.0;
};

struct trail_dot_t {
    double x = 0.0;
    double y = 0.0;
    double vx = 0.0;
    double vy = 0.0;
    int64_t start_ms = 0;
    double duration_ms = 240.0;
    double size = 14.0;
    anim_style_t style = anim_style_t::GLASS_RIPPLE;
};

struct shake_sample_t {
    int64_t ms = 0;
    double dx = 0.0;
    double dy = 0.0;
};

class ashlar_cursor_plugin_t : public wf::plugin_interface_t, public wf::per_output_tracker_mixin_t<> {
    wf::option_wrapper_t<std::string> opt_style{"ashlar-cursor/cursor_anim_style"};
    wf::option_wrapper_t<wf::color_t> opt_color{"ashlar-cursor/cursor_anim_color"};
    wf::option_wrapper_t<wf::color_t> opt_accent{"ashlar-cursor/cursor_anim_accent"};
    wf::option_wrapper_t<bool> opt_click{"ashlar-cursor/cursor_anim_click"};
    wf::option_wrapper_t<bool> opt_trail{"ashlar-cursor/cursor_anim_trail"};
    wf::option_wrapper_t<bool> opt_shake{"ashlar-cursor/cursor_anim_shake"};
    wf::option_wrapper_t<double> opt_intensity{"ashlar-cursor/cursor_anim_intensity"};
    wf::option_wrapper_t<double> opt_speed{"ashlar-cursor/cursor_anim_speed"};
    wf::option_wrapper_t<int> opt_size{"ashlar-cursor/cursor_anim_size"};

    wf::shared_data::ref_ptr_t<wf::ipc::method_repository_t> ipc;
    sprite_atlas_t atlas;
    std::map<wf::output_t*, std::shared_ptr<cursor_fx_node_t>> nodes;

    std::vector<click_fx_t> clicks;
    std::deque<trail_dot_t> trail;
    std::deque<shake_sample_t> shake_window;

    wf::pointf_t last_pos{0.0, 0.0};
    bool has_last_pos = false;
    int64_t last_move_ms = 0;
    int64_t last_trail_ms = 0;
    wf::pointf_t last_trail_pos{0.0, 0.0};

    bool pressed = false;
    double press_alpha = 0.0;
    double halo_alpha = 0.0;
    double locate_alpha = 0.0;
    int64_t locate_until_ms = 0;
    int64_t last_step_ms = 0;
    bool animating = false;

    wf::effect_hook_t on_frame = [this] () { step(); };

    double size_scale() const {
        return std::clamp(static_cast<double>(opt_size) / 24.0, 0.72, 2.4);
    }

    double speed_mult() const {
        return std::clamp(static_cast<double>(opt_speed), 0.5, 2.0);
    }

    double intensity_mult() const {
        return std::clamp(static_cast<double>(opt_intensity), 0.15, 1.0);
    }

    void ensure_atlas() {
        wf::color_t col = opt_color;
        wf::color_t acc = opt_accent;
        if (!atlas.valid_for(col, acc)) {
            atlas.rebuild(col, acc);
        }
    }

    void ensure_animating() {
        if (!animating) {
            animating = true;
            last_step_ms = wf::get_current_time();
            for (auto& [out, _] : nodes) {
                out->render->add_effect(&on_frame, wf::OUTPUT_EFFECT_PRE);
            }
        }
        for (auto& [out, _] : nodes) {
            out->render->schedule_redraw();
        }
    }

    void stop_animating() {
        if (!animating) return;
        animating = false;
        for (auto& [out, node] : nodes) {
            out->render->rem_effect(&on_frame);
            node->set_items({});
        }
    }

    void spawn_click(double x, double y, bool secondary) {
        anim_style_t style = parse_style(opt_style);
        if (style == anim_style_t::NONE || !static_cast<bool>(opt_click)) return;
        if (clicks.size() >= 16) clicks.erase(clicks.begin());

        double base_dur = 390.0;
        switch (style) {
            case anim_style_t::CRYSTAL_SPARK: base_dur = 430.0; break;
            case anim_style_t::AURORA:        base_dur = 440.0; break;
            case anim_style_t::SOFT_BLOOM:    base_dur = 460.0; break;
            case anim_style_t::CRISP_RING:    base_dur = 310.0; break;
            default:                          base_dur = 390.0; break;
        }
        clicks.push_back(click_fx_t{
            .x = x,
            .y = y,
            .start_ms = wf::get_current_time(),
            .duration_ms = base_dur / speed_mult(),
            .secondary = secondary,
            .style = style,
            .base_scale = size_scale(),
        });
        ensure_animating();
    }

    void record_motion(wf::pointf_t pos) {
        int64_t now = wf::get_current_time();
        anim_style_t style = parse_style(opt_style);

        double dx = has_last_pos ? (pos.x - last_pos.x) : 0.0;
        double dy = has_last_pos ? (pos.y - last_pos.y) : 0.0;
        double dist = std::hypot(dx, dy);
        double dt_s = has_last_pos ? std::max(0.004, (now - last_move_ms) / 1000.0) : 0.016;
        double speed_px_s = dist / dt_s;

        last_pos = pos;
        has_last_pos = true;
        last_move_ms = now;

        /* 1. Shake-to-Locate detection (rapid back-and-forth reversals within 450 ms) */
        if (static_cast<bool>(opt_shake) && dist >= 2.0) {
            shake_window.push_back({now, dx, dy});
            while (!shake_window.empty() && (now - shake_window.front().ms) > 450) {
                shake_window.pop_front();
            }
            int flips = 0;
            double run_x = 0.0, run_y = 0.0;
            int last_sx = 0, last_sy = 0;
            for (const auto& s : shake_window) {
                run_x += s.dx;
                run_y += s.dy;
                if (std::abs(run_x) >= 26.0) {
                    int sx = run_x > 0 ? 1 : -1;
                    if (last_sx != 0 && sx != last_sx) ++flips;
                    last_sx = sx;
                    run_x = 0.0;
                }
                if (std::abs(run_y) >= 26.0) {
                    int sy = run_y > 0 ? 1 : -1;
                    if (last_sy != 0 && sy != last_sy) ++flips;
                    last_sy = sy;
                    run_y = 0.0;
                }
            }
            if (flips >= 3) {
                locate_until_ms = now + 720;
                ensure_animating();
            }
        }

        if (style == anim_style_t::NONE) return;

        /* 2. Motion trail / ambient halo */
        if (static_cast<bool>(opt_trail)) {
            if (style == anim_style_t::HALO_PULSE) {
                ensure_animating();
                return;
            }
            if (style == anim_style_t::CRISP_RING) {
                return;
            }

            double trail_dist = std::hypot(pos.x - last_trail_pos.x, pos.y - last_trail_pos.y);
            double min_step = (style == anim_style_t::AURORA) ? 5.0 : 12.0;
            double min_speed = (style == anim_style_t::AURORA) ? 60.0 : 210.0;
            int64_t min_gap = (style == anim_style_t::AURORA) ? 10 : 18;

            if (trail_dist >= min_step && speed_px_s >= min_speed && (now - last_trail_ms) >= min_gap) {
                if (trail.size() >= 28) trail.pop_front();
                double perp_x = dist > 0.1 ? (-dy / dist) : 0.0;
                double perp_y = dist > 0.1 ? (dx / dist) : 0.0;
                double side = ((trail.size() % 2) == 0) ? 1.0 : -1.0;
                double drift = (style == anim_style_t::CRYSTAL_SPARK) ? 16.0
                    : (style == anim_style_t::SOFT_BLOOM) ? 9.0 : 0.0;
                double dur = (style == anim_style_t::AURORA) ? 260.0
                    : (style == anim_style_t::CRYSTAL_SPARK) ? 310.0
                    : (style == anim_style_t::SOFT_BLOOM) ? 320.0 : 210.0;
                double dot_sz = ((style == anim_style_t::AURORA) ? 24.0
                    : (style == anim_style_t::SOFT_BLOOM) ? 18.0
                    : (style == anim_style_t::CRYSTAL_SPARK) ? 14.0 : 16.0) * size_scale();

                trail.push_back(trail_dot_t{
                    .x = pos.x,
                    .y = pos.y,
                    .vx = perp_x * side * drift,
                    .vy = perp_y * side * drift,
                    .start_ms = now,
                    .duration_ms = dur / speed_mult(),
                    .size = dot_sz,
                    .style = style,
                });
                last_trail_pos = pos;
                last_trail_ms = now;
                ensure_animating();
            }
        }
    }

    static wf::geometry_t centered_box(double cx, double cy, double side) {
        double s = std::max(2.0, side);
        return {
            cx - s * 0.5,
            cy - s * 0.5,
            s,
            s,
        };
    }

    void step() {
        int64_t now = wf::get_current_time();
        double dt = std::clamp((now - last_step_ms) / 1000.0, 0.001, 0.05);
        last_step_ms = now;

        ensure_atlas();
        anim_style_t style = parse_style(opt_style);
        double intens = intensity_mult();
        double scale = size_scale();

        /* Update smooth press glow, ambient halo, and shake-to-locate envelope */
        double press_target = (pressed && style != anim_style_t::NONE && static_cast<bool>(opt_click)) ? 1.0 : 0.0;
        press_alpha += (press_target - press_alpha) * std::min(1.0, dt * 18.0);
        if (press_alpha < 0.004 && press_target == 0.0) press_alpha = 0.0;

        bool halo_want = (style == anim_style_t::HALO_PULSE) && static_cast<bool>(opt_trail) &&
            has_last_pos && (now - last_move_ms) < 500;
        double halo_target = halo_want ? 1.0 : 0.0;
        halo_alpha += (halo_target - halo_alpha) * std::min(1.0, dt * (halo_want ? 12.0 : 5.5));
        if (halo_alpha < 0.004 && halo_target == 0.0) halo_alpha = 0.0;

        bool locate_want = static_cast<bool>(opt_shake) && now < locate_until_ms;
        double locate_target = locate_want ? 1.0 : 0.0;
        locate_alpha += (locate_target - locate_alpha) * std::min(1.0, dt * (locate_want ? 14.0 : 6.0));
        if (locate_alpha < 0.004 && locate_target == 0.0) locate_alpha = 0.0;

        /* Expire finished clicks & trail items */
        clicks.erase(std::remove_if(clicks.begin(), clicks.end(),
            [now] (const click_fx_t& fx) { return (now - fx.start_ms) >= fx.duration_ms; }), clicks.end());
        while (!trail.empty() && (now - trail.front().start_ms) >= trail.front().duration_ms) {
            trail.pop_front();
        }

        bool any_active = !clicks.empty() || !trail.empty() || press_alpha > 0.004 ||
            halo_alpha > 0.004 || locate_alpha > 0.004;
        if (!any_active) {
            stop_animating();
            return;
        }

        wf::pointf_t cur = wf::get_core().get_cursor_position();

        for (auto& [out, node] : nodes) {
            auto og = out->get_layout_geometry();
            std::vector<draw_item_t> items;
            items.reserve(clicks.size() * 5 + trail.size() + 4);

            auto push = [&] (const wf::owned_texture_t& sprite, double gx, double gy, double side, double alpha) {
                if (alpha <= 0.005 || side < 2.0) return;
                auto tex = sprite.get_texture();
                if (!tex) return;
                double lx = gx - og.x;
                double ly = gy - og.y;
                if (lx + side < 0 || ly + side < 0 || lx - side > og.width || ly - side > og.height) return;
                items.push_back(draw_item_t{
                    .tex = tex,
                    .box = centered_box(lx, ly, side),
                    .alpha = static_cast<float>(std::clamp(alpha, 0.0, 1.0)),
                });
            };

            /* 1. Motion trail */
            for (const auto& dot : trail) {
                double t = std::clamp((now - dot.start_ms) / dot.duration_ms, 0.0, 1.0);
                double fade = (1.0 - t) * (1.0 - t);
                double px = dot.x + dot.vx * t;
                double py = dot.y + dot.vy * t;
                switch (dot.style) {
                    case anim_style_t::AURORA:
                        push(atlas.aurora_orb, px, py, dot.size * (0.45 + 0.65 * (1.0 - t)), fade * 0.52 * intens);
                        break;
                    case anim_style_t::CRYSTAL_SPARK:
                        push(atlas.spark_star, px, py, dot.size * (0.6 + 0.5 * (1.0 - t)), fade * 0.72 * intens);
                        break;
                    case anim_style_t::SOFT_BLOOM:
                        push(atlas.soft_bloom, px, py, dot.size * (0.75 + 0.55 * t), fade * 0.48 * intens);
                        break;
                    default: /* glass_ripple subtle glint wake */
                        push(atlas.aurora_orb, px, py, dot.size * (0.5 + 0.5 * (1.0 - t)), fade * 0.34 * intens);
                        break;
                }
            }

            /* 2. Ambient Halo Pulse */
            if (halo_alpha > 0.004) {
                double pulse = 1.0 + 0.09 * std::sin(now * 0.006 * speed_mult());
                double side = 46.0 * scale * pulse;
                push(atlas.aurora_orb, cur.x, cur.y, side, halo_alpha * 0.44 * intens);
                push(atlas.glass_ring, cur.x, cur.y, side * 0.78, halo_alpha * 0.30 * intens);
            }

            /* 3. Press micro-glow */
            if (press_alpha > 0.004) {
                push(atlas.aurora_orb, cur.x, cur.y, 26.0 * scale, press_alpha * 0.42 * intens);
            }

            /* 4. Click bursts */
            for (const auto& fx : clicks) {
                double t = std::clamp((now - fx.start_ms) / fx.duration_ms, 0.0, 1.0);
                double e = ease_out_cubic(t);
                double eq = ease_out_quint(t);
                double fade = std::pow(1.0 - t, 1.45);
                double sc = fx.base_scale;

                switch (fx.style) {
                    case anim_style_t::CRYSTAL_SPARK: {
                        /* Crisp center flash + 4 radiating Ashlar diamond facets */
                        double flash_a = (1.0 - std::min(1.0, t * 2.5)) * 0.65 * intens;
                        push(atlas.glass_ring, fx.x, fx.y, (14.0 + 38.0 * eq) * sc, fade * 0.68 * intens);
                        push(atlas.aurora_orb, fx.x, fx.y, 24.0 * sc, flash_a);
                        double dist = (8.0 + 32.0 * eq) * sc;
                        double facet_sz = (15.0 - 5.0 * t) * sc;
                        double base_angle = fx.secondary ? 0.0 : (PI * 0.25);
                        for (int k = 0; k < 4; ++k) {
                            double a = base_angle + k * (PI * 0.5) + t * 0.35;
                            push(atlas.crystal_diamond,
                                fx.x + std::cos(a) * dist,
                                fx.y + std::sin(a) * dist,
                                facet_sz,
                                fade * 0.92 * intens);
                        }
                        break;
                    }
                    case anim_style_t::AURORA: {
                        push(atlas.aurora_orb, fx.x, fx.y, (18.0 + 54.0 * e) * sc, fade * 0.68 * intens);
                        const auto& ring = fx.secondary ? atlas.double_ring : atlas.glass_ring;
                        push(ring, fx.x, fx.y, (14.0 + 58.0 * eq) * sc, fade * 0.78 * intens);
                        break;
                    }
                    case anim_style_t::SOFT_BLOOM: {
                        push(atlas.soft_bloom, fx.x, fx.y, (16.0 + 60.0 * e) * sc, fade * 0.85 * intens);
                        if (fx.secondary) {
                            push(atlas.double_ring, fx.x, fx.y, (12.0 + 46.0 * eq) * sc, fade * 0.65 * intens);
                        }
                        break;
                    }
                    case anim_style_t::CRISP_RING: {
                        const auto& ring = fx.secondary ? atlas.double_ring : atlas.crisp_ring;
                        push(ring, fx.x, fx.y, (12.0 + 44.0 * eq) * sc, fade * 0.84 * intens);
                        break;
                    }
                    case anim_style_t::HALO_PULSE: {
                        push(atlas.glass_ring, fx.x, fx.y, (16.0 + 58.0 * eq) * sc, fade * 0.85 * intens);
                        push(atlas.aurora_orb, fx.x, fx.y, (22.0 + 24.0 * e) * sc, fade * 0.45 * intens);
                        break;
                    }
                    default: { /* GLASS_RIPPLE */
                        const auto& ring = fx.secondary ? atlas.double_ring : atlas.glass_ring;
                        push(ring, fx.x, fx.y, (14.0 + 54.0 * eq) * sc, fade * 0.88 * intens);
                        /* Inner subtle specular flash */
                        double inner_a = std::max(0.0, 1.0 - t * 2.2) * 0.45 * intens;
                        push(atlas.aurora_orb, fx.x, fx.y, (16.0 + 14.0 * e) * sc, inner_a);
                        break;
                    }
                }
            }

            /* 5. Shake-to-Locate spotlight beacon */
            if (locate_alpha > 0.004) {
                double pulse = 1.0 + 0.07 * std::sin(now * 0.012);
                double beacon = (64.0 + 46.0 * ease_out_cubic(locate_alpha)) * scale * pulse;
                push(atlas.aurora_orb, cur.x, cur.y, beacon * 0.88, locate_alpha * 0.36 * intens);
                push(atlas.locate_ring, cur.x, cur.y, beacon, locate_alpha * 0.94);
            }

            node->set_items(std::move(items));
            out->render->schedule_redraw();
        }
    }

    /* Pointer & touch listeners */
    wf::signal::connection_t<wf::input_event_signal<wlr_pointer_motion_event>> on_motion =
        [this] (wf::input_event_signal<wlr_pointer_motion_event>*) {
        record_motion(wf::get_core().get_cursor_position());
    };

    wf::signal::connection_t<wf::input_event_signal<wlr_pointer_motion_absolute_event>> on_motion_abs =
        [this] (wf::input_event_signal<wlr_pointer_motion_absolute_event>*) {
        record_motion(wf::get_core().get_cursor_position());
    };

    wf::signal::connection_t<wf::input_event_signal<wlr_pointer_button_event>> on_button =
        [this] (wf::input_event_signal<wlr_pointer_button_event> *ev) {
        if (!ev || !ev->event) return;
        if (ev->event->state == WL_POINTER_BUTTON_STATE_PRESSED) {
            pressed = true;
            auto pos = wf::get_core().get_cursor_position();
            bool secondary = (ev->event->button == BTN_RIGHT || ev->event->button == BTN_MIDDLE);
            spawn_click(pos.x, pos.y, secondary);
        } else {
            pressed = false;
        }
    };

    /* Touch input immediately clears ambient mouse halo & shake beacon so touch feels pure */
    wf::signal::connection_t<wf::input_event_signal<wlr_touch_down_event>> on_touch =
        [this] (wf::input_event_signal<wlr_touch_down_event>*) {
        pressed = false;
        locate_until_ms = 0;
        shake_window.clear();
        has_last_pos = false;
    };

    wf::json_t handle_ping(const wf::json_t& data) {
        auto pos = wf::get_core().get_cursor_position();
        double x = wf::ipc::json_get_optional_double(data, "x").value_or(pos.x);
        double y = wf::ipc::json_get_optional_double(data, "y").value_or(pos.y);
        std::string kind = wf::ipc::json_get_optional_string(data, "kind").value_or("click");
        if (kind == "locate") {
            locate_until_ms = wf::get_current_time() + 1100;
            ensure_animating();
        } else {
            spawn_click(x, y, kind == "right");
        }
        return wf::ipc::json_ok();
    }

  public:
    void init() override {
        init_output_tracking();
        auto& core = wf::get_core();
        core.connect(&on_motion);
        core.connect(&on_motion_abs);
        core.connect(&on_button);
        core.connect(&on_touch);
        ipc->register_method("ashlar/cursor-ping", [this] (const wf::json_t& data) {
            return handle_ping(data);
        });
        LOGI("ashlar-cursor: theme-matching cursor animations ready");
    }

    void handle_new_output(wf::output_t *output) override {
        auto node = std::make_shared<cursor_fx_node_t>(output);
        wf::scene::add_front(output->node_for_layer(wf::scene::layer::OVERLAY), node);
        nodes[output] = node;
        if (animating) {
            output->render->add_effect(&on_frame, wf::OUTPUT_EFFECT_PRE);
        }
    }

    void handle_output_removed(wf::output_t *output) override {
        auto it = nodes.find(output);
        if (it == nodes.end()) return;
        output->render->rem_effect(&on_frame);
        wf::scene::remove_child(it->second);
        nodes.erase(it);
    }

    void fini() override {
        ipc->unregister_method("ashlar/cursor-ping");
        on_motion.disconnect();
        on_motion_abs.disconnect();
        on_button.disconnect();
        on_touch.disconnect();
        stop_animating();
        for (auto& [out, node] : nodes) {
            out->render->rem_effect(&on_frame);
            wf::scene::remove_child(node);
        }
        nodes.clear();
        fini_output_tracking();
    }
};

} // namespace

DECLARE_WAYFIRE_PLUGIN(ashlar_cursor_plugin_t);
