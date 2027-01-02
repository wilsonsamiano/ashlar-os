/*
 * ashlar-snap.cpp — side-by-side windows that behave like iPadOS, for Wayfire 0.11+.
 *
 * Takes the place of Wayfire's own `grid` plugin (parts of it are used here, MIT, see
 * ashlar-decoration/LICENSE). It answers to the same `grid/...` IPC calls and `[grid]` keys.
 *
 *   - Flick a window left or right: it fills that half. Flick it up: it fills the screen.
 *   - The window keeps the speed of the finger and settles like a spring. It can be caught in mid-air.
 *   - A full-screen window behind it takes the other half, and fills the screen again when it is alone.
 *   - Flicking a window over to its neighbour's half swaps the two.
 *   - A flick also counts when a busy app asks for the move only after the finger has lifted.
 *   - `ashlar/grab-window` puts the window under the finger into the hand: ashlar-shell calls it for a pull from the
 *     top edge of the screen, where a full-screen window has its title bar.
 *   - Drag the handle between two halves to share the screen differently.
 *   - Snapping uses the place where the finger lifted. Wayfire 0.11.0 looks at the mouse pointer instead, so
 *     dragging to an edge by touch never snapped.
 *
 * Compiled strictly for baseline x86-64 (NO AVX/AVX2) for Surface Go 2 compatibility.
 */

#include <wayfire/plugin.hpp>
#include <wayfire/core.hpp>
#include <wayfire/output.hpp>
#include <wayfire/output-layout.hpp>
#include <wayfire/per-output-plugin.hpp>
#include <wayfire/plugins/common/input-grab.hpp>
#include <wayfire/plugins/common/move-drag-interface.hpp>
#include <wayfire/plugins/common/preview-indication.hpp>
#include <wayfire/plugins/common/shared-core-data.hpp>
#include <wayfire/plugins/crossfade.hpp>
#include <wayfire/plugins/grid.hpp>
#include <wayfire/plugins/ipc/ipc-activator.hpp>
#include <wayfire/plugins/ipc/ipc-helpers.hpp>
#include <wayfire/plugins/ipc/ipc-method-repository.hpp>
#include <wayfire/render-manager.hpp>
#include <wayfire/scene-operations.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/toplevel-view.hpp>
#include <wayfire/touch/touch.hpp>
#include <wayfire/txn/transaction-manager.hpp>
#include <wayfire/util.hpp>
#include <wayfire/util/log.hpp>
#include <wayfire/view-helpers.hpp>
#include <wayfire/window-manager.hpp>
#include <wayfire/workarea.hpp>
#include <wayfire/workspace-set.hpp>

extern "C" {
#include <wlr/types/wlr_xdg_shell.h>
}

#include <algorithm>
#include <array>
#include <cmath>
#include <deque>
#include <functional>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

namespace {

using namespace wf::grid;

/* Speeds are in logical pixels per second; the tablet's screen is 1280 x 853 of them. */
constexpr double FLICK_SPEED = 650.0;
constexpr double FLICK_UP_SPEED = 900.0;
constexpr double FLICK_TRAVEL = 30.0;
constexpr double MAX_SPEED = 5000.0;
constexpr int64_t SPEED_WINDOW_MS = 90;
constexpr int64_t RESTED_MS = 70;      /* a finger that stopped before lifting did not flick */
constexpr double TOUCH_SIDE_ZONE = 36; /* dragging this close to the side also snaps */
constexpr double TOUCH_TOP_ZONE = 14;
constexpr int64_t LATE_MOVE_MS = 1500;  /* a slow app's move request still belongs to the last touch */
constexpr double GRAB_ZONE = 64;        /* how far below a window's top the finger may take hold of it */
constexpr double KEEP_VISIBLE = 140;   /* how much of a title bar has to stay on the screen */

/* A crisp, nearly critically damped spring — velvety iPadOS/macOS settle with zero bounce */
constexpr double SPRING_RESPONSE = 0.25;
constexpr double SPRING_DAMPING = 0.94;

constexpr double SPLIT_MIN = 0.28;

/* Smooth, shadow-aligned single-frame window geometry spring transformer.
 *
 * Maps the window so its logical client rect (view->get_geometry()) lands on the exact
 * `displayed` geometry while preserving full CSD rounded corners and drop shadows
 * proportionally outside it (zero +20px shadow shift).
 *
 * NEVER blends two mismatched layouts on top of each other (zero double-window ghosting):
 * - Before the app commits the new size (show_live_view == false): draws ONLY the pre-resize snapshot.
 * - The instant the app commits (show_live_view == true): draws ONLY the crisp live view as the
 *   spring smoothly finishes settling into the exact target frame.
 */
class snap_anim_node_t : public wf::scene::transformer_base_node_t {
  public:
    wayfire_toplevel_view view;
    wf::auxilliary_buffer_t old_buffer;
    wf::geometry_t old_geom{};
    wf::geometry_t old_bbox{};
    wf::geometry_t displayed{};
    /* Where it was really drawn last. The app's frame can change between two pictures, and then get_bounding_box()
     * no longer says where the old picture is: a strip of it stayed on the desktop. */
    wf::geometry_t drawn{};
    bool show_live_view = false;

    explicit snap_anim_node_t(wayfire_toplevel_view v)
        : transformer_base_node_t(false), view(v) {
        capture_current_contents(false);
    }

    void capture_current_contents(bool keep_displayed = false) {
        auto g = view->get_geometry();
        if (!keep_displayed) displayed = g;
        old_geom = g;
        show_live_view = false;

        auto output = view->get_output();
        auto root_node = view->get_surface_root_node();
        if (!output || !root_node || g.width < 1 || g.height < 1) return;

        old_bbox = root_node->get_bounding_box();
        if (old_bbox.width < 1 || old_bbox.height < 1) old_bbox = g;

        wf::dimensions_t dim{
            std::max(1, static_cast<int>(std::ceil(old_bbox.width))),
            std::max(1, static_cast<int>(std::ceil(old_bbox.height))),
        };
        old_bbox.width = dim.width;
        old_bbox.height = dim.height;

        const float scale = output->handle->scale;
        old_buffer.allocate(dim, scale,
            wf::buffer_allocation_hints_t{.hdr_linear = output->is_hdr()});

        wf::render_target_t target{old_buffer};
        target.geometry = old_bbox;
        target.scale = scale;

        std::vector<wf::scene::render_instance_uptr> instances;
        root_node->gen_render_instances(instances, [] (auto) {}, output);

        wf::render_pass_params_t params;
        params.background_color = {0, 0, 0, 0};
        params.damage = old_bbox;
        params.target = target;
        params.instances = &instances;
        params.flags = wf::RPASS_CLEAR_BACKGROUND;
        wf::render_pass_t::run(params);
    }

    static wf::geometry_t map_rect(const wf::geometry_t& src_geom, const wf::geometry_t& src_bbox,
        const wf::geometry_t& dst_geom) {
        double sw = std::max(1.0, static_cast<double>(src_geom.width));
        double sh = std::max(1.0, static_cast<double>(src_geom.height));
        double sx = dst_geom.width / sw;
        double sy = dst_geom.height / sh;
        double ml = src_geom.x - src_bbox.x;
        double mt = src_geom.y - src_bbox.y;
        return {
            dst_geom.x - ml * sx,
            dst_geom.y - mt * sy,
            src_bbox.width * sx,
            src_bbox.height * sy,
        };
    }

    wf::geometry_t old_dst() const {
        if (old_bbox.width < 1 || old_bbox.height < 1) return displayed;
        return map_rect(old_geom, old_bbox, displayed);
    }

    wf::geometry_t live_dst() {
        auto g = view->get_geometry();
        auto b = get_children_bounding_box();
        if (b.width < 1 || b.height < 1) b = g;
        return map_rect(g, b, displayed);
    }

    std::string stringify() const override { return "ashlar-snap-anim"; }

    wf::pointf_t to_local(const wf::pointf_t& point) override {
        auto g = view->get_geometry();
        double dw = std::max(1.0, static_cast<double>(displayed.width));
        double dh = std::max(1.0, static_cast<double>(displayed.height));
        return {
            g.x + (point.x - displayed.x) * (g.width / dw),
            g.y + (point.y - displayed.y) * (g.height / dh),
        };
    }

    wf::pointf_t to_global(const wf::pointf_t& point) override {
        auto g = view->get_geometry();
        double gw = std::max(1.0, static_cast<double>(g.width));
        double gh = std::max(1.0, static_cast<double>(g.height));
        return {
            displayed.x + (point.x - g.x) * (displayed.width / gw),
            displayed.y + (point.y - g.y) * (displayed.height / gh),
        };
    }

    wf::geometry_t get_bounding_box() override {
        if (show_live_view) return live_dst();
        if (old_buffer.get_buffer()) return old_dst();
        return displayed;
    }

    class render_instance_t : public wf::scene::transformer_render_instance_t<snap_anim_node_t> {
      public:
        using transformer_render_instance_t::transformer_render_instance_t;

        void transform_damage_region(wf::regionf_t& region) override {
            region |= self->get_bounding_box();
        }

        void render(const wf::scene::render_instruction_t& data) override {
            if (self->show_live_view) {
                auto live_tex = this->get_texture(data.target.scale);
                if (live_tex) {
                    data.pass->add_texture(live_tex, data.target, self->live_dst(), data.damage, 1.0f);
                }
            } else if (self->old_buffer.get_buffer()) {
                auto old_tex = wf::texture_t::from_buffer(
                    self->old_buffer.get_buffer(), self->old_buffer.get_texture());
                data.pass->add_texture(old_tex, data.target, self->old_dst(), data.damage, 1.0f);
            }
        }
    };

    void gen_render_instances(std::vector<wf::scene::render_instance_uptr>& instances,
        wf::scene::damage_callback push_damage, wf::output_t *shown_on) override {
        instances.push_back(std::make_unique<render_instance_t>(this, push_damage, shown_on));
    }
};

struct slot_data_t : public wf::custom_data_t {
    int slot = 0;
};

/* Set on a full-screen window that made room for another one. */
struct made_room_t : public wf::custom_data_t {
    uint32_t for_view = 0;
};

int slot_of(wayfire_toplevel_view view) {
    auto data = view->get_data<slot_data_t>();
    return data ? data->slot : 0;
}

bool is_side(int slot) {
    return slot == SLOT_LEFT || slot == SLOT_RIGHT;
}

int other_side(int slot) {
    return slot == SLOT_LEFT ? SLOT_RIGHT : SLOT_LEFT;
}

/* The path of a finger, and what it meant when it lifted */
struct finger_path_t {
    struct sample_t { int64_t ms; wf::pointf_t at; };
    std::deque<sample_t> samples;
    wf::pointf_t origin{};

    void start(wf::pointf_t at) {
        samples.clear();
        origin = at;
    }

    void add(wf::pointf_t at) {
        int64_t now = wf::get_current_time();
        samples.push_back({now, at});
        while (samples.size() > 2 && now - samples.front().ms > SPEED_WINDOW_MS) samples.pop_front();
    }

    wf::pointf_t travel() const {
        return samples.empty() ? wf::pointf_t{0, 0} : samples.back().at - origin;
    }

    wf::pointf_t speed(int64_t lifted) const {
        if (samples.size() < 2 || lifted - samples.back().ms > RESTED_MS) return {0, 0};
        double dt = (samples.back().ms - samples.front().ms) / 1000.0;
        if (dt < 0.008) return {0, 0};
        auto d = samples.back().at - samples.front().at;
        return {std::clamp(d.x / dt, -MAX_SPEED, MAX_SPEED), std::clamp(d.y / dt, -MAX_SPEED, MAX_SPEED)};
    }

    int flick(wf::pointf_t v) const {
        auto d = travel();
        if (std::abs(v.x) >= FLICK_SPEED && std::abs(v.x) > 1.2 * std::abs(v.y) && d.x * v.x > 0 &&
            std::abs(d.x) >= FLICK_TRAVEL) {
            return v.x < 0 ? SLOT_LEFT : SLOT_RIGHT;
        }
        if (v.y <= -FLICK_UP_SPEED && -v.y > 1.2 * std::abs(v.x) && d.y <= -FLICK_TRAVEL) return SLOT_CENTER;
        return SLOT_NONE;
    }
};

/* Moves and resizes a window on the screen with a spring, starting at any place and speed.
 * Like macOS/iPadOS, it animates purely on the GPU first and defers the Wayland resize configure until
 * the spring has mostly arrived, so client apps never reflow or stutter during the animation. */
class spring_move_t : public wf::custom_data_t {
  public:
    static inline std::function<void()> on_settled;

  private:
    static constexpr const char *MOVE_TR_NAME = "ashlar-spring-move";

    wayfire_toplevel_view view;
    wf::output_t *output;
    std::shared_ptr<snap_anim_node_t> node;
    std::shared_ptr<wf::scene::view_2d_transformer_t> move_tr;
    std::array<double, 4> pos{}, vel{}, target{};
    wf::geometry_t target_box{};
    int target_edges = -1;
    bool size_changed = false;
    bool tx_sent = false;
    int64_t started_ms = 0;
    int64_t last_ms = 0;
    int64_t applied_ms = 0;
    uint64_t serial = 0;

    wf::effect_hook_t on_frame = [this] () { step(); };
    wf::signal::connection_t<wf::view_disappeared_signal> on_gone = [this] (wf::view_disappeared_signal *ev) {
        if (ev->view == view) {
            tx_sent = true; /* gone, nothing to commit */
            finish();
        }
    };

    static std::array<double, 4> to_array(const wf::geometry_t& g) {
        return {(double)g.x, (double)g.y, (double)g.width, (double)g.height};
    }

    static bool same_size(const std::array<double, 4>& a, const std::array<double, 4>& b) {
        return std::abs(a[2] - b[2]) < 1.5 && std::abs(a[3] - b[3]) < 1.5;
    }

    void send_tx() {
        if (tx_sent) return;
        tx_sent = true;
        auto& pending = view->toplevel()->pending();
        if (target_edges >= 0) {
            wf::get_core().default_wm->update_last_windowed_geometry(view);
            pending.fullscreen = false;
            pending.tiled_edges = target_edges;
        }
        pending.geometry = target_box;

        auto tx = wf::txn::transaction_t::create();
        tx->add_object(view->toplevel());
        auto weak = view->weak_from_this();
        auto mine = ++serial;
        tx->add_object(std::make_shared<animation_start_transaction_object_t>([weak, mine] () {
            auto v = weak.lock();
            auto self = v ? v->get_data<spring_move_t>() : nullptr;
            if (self && self->serial == mine) self->applied_ms = wf::get_current_time();
        }));
        wf::get_core().tx_manager->schedule_transaction(std::move(tx));
    }

    void finish() {
        if (!tx_sent) send_tx();
        view->erase_data<spring_move_t>(); /* deletes this */
    }

    void clear_transformers() {
        if (node) {
            wf::scene::damage_node(node, wf::regionf_t{node->drawn});
            view->get_transformed_node()->rem_transformer<snap_anim_node_t>();
            node.reset();
        }
        if (move_tr) {
            view->get_transformed_node()->rem_transformer(MOVE_TR_NAME);
            move_tr.reset();
        }
    }

    void show() {
        view->get_transformed_node()->begin_transform_update();
        if (node) {
            wf::regionf_t changed{node->drawn};
            changed |= node->get_bounding_box();
            node->displayed = shown();
            node->show_live_view = applied_ms != 0;
            node->drawn = node->get_bounding_box();
            changed |= node->drawn;
            /* Explicitly damage our node so parent transformers (ashlar-blur) always refresh inner_content. */
            wf::scene::damage_node(node, changed);
        } else if (move_tr) {
            auto cur = view->get_geometry();
            move_tr->scale_x = 1.0f;
            move_tr->scale_y = 1.0f;
            move_tr->translation_x = static_cast<float>((pos[0] + pos[2] * 0.5) - (cur.x + cur.width * 0.5));
            move_tr->translation_y = static_cast<float>((pos[1] + pos[3] * 0.5) - (cur.y + cur.height * 0.5));
            move_tr->alpha = 1.0f;
        }
        view->get_transformed_node()->end_transform_update();
    }

    void step() {
        int64_t now = wf::get_current_time();
        double left = std::clamp((now - last_ms) / 1000.0, 0.0, 0.033);
        last_ms = now;

        if (applied_ms) {
            /* Converge smoothly to the app's real committed geometry (e.g. terminal grid cells)
             * so removing the transformer on settle causes zero final-frame pop. */
            target = to_array(view->get_geometry());
        }

        const double w = 2.0 * M_PI / SPRING_RESPONSE;
        while (left > 0.0) {
            double dt = std::min(left, 0.004);
            left -= dt;
            for (int i = 0; i < 4; i++) {
                double a = w * w * (target[i] - pos[i]) - 2.0 * SPRING_DAMPING * w * vel[i];
                vel[i] += a * dt;
                pos[i] += vel[i] * dt;
            }
        }
        pos[2] = std::max(pos[2], 1.0);
        pos[3] = std::max(pos[3], 1.0);

        bool ready = !size_changed || applied_ms != 0;
        bool still = tx_sent && ready;
        for (int i = 0; i < 4; i++) {
            still = still && std::abs(target[i] - pos[i]) < 0.4 && std::abs(vel[i]) < 12.0;
        }
        if (still) {
            finish();
            return;
        }
        show();
        output->render->schedule_redraw();
    }

  public:
    void cancel() {
        tx_sent = true; /* never fire a stale snap target when the user takes over the window */
        view->erase_data<spring_move_t>(); /* deletes this */
    }

    spring_move_t(wayfire_toplevel_view v) : view(v), output(v->get_output()) {
        pos = to_array(view->get_geometry());
        output->render->add_effect(&on_frame, wf::OUTPUT_EFFECT_PRE);
        output->connect(&on_gone);
    }

    ~spring_move_t() {
        clear_transformers();
        output->render->rem_effect(&on_frame);
        if (on_settled) on_settled();
    }

    spring_move_t(const spring_move_t&) = delete;
    spring_move_t& operator =(const spring_move_t&) = delete;

    wf::geometry_t shown() const {
        return {pos[0], pos[1], pos[2], pos[3]};
    }

    /* edges: the tiled edges the window gets, or -1 to leave them alone. */
    void go(wf::geometry_t to, int edges, std::optional<wf::geometry_t> from, wf::pointf_t speed) {
        bool restarted = started_ms != 0;
        if (from) pos = to_array(*from);
        if (speed.x != 0.0 || speed.y != 0.0) vel = {speed.x, speed.y, 0.0, 0.0};
        target_box = to;
        target_edges = edges;
        target = to_array(to);
        size_changed = !same_size(pos, target) || !same_size(to_array(view->get_geometry()), target);
        started_ms = wf::get_current_time();
        last_ms = started_ms;
        bool had_applied = applied_ms != 0;
        applied_ms = 0;
        tx_sent = false;
        ++serial; /* invalidate any previous tx callback */

        if (size_changed) {
            if (move_tr) {
                view->get_transformed_node()->rem_transformer(MOVE_TR_NAME);
                move_tr.reset();
            }
            if (!node) {
                node = std::make_shared<snap_anim_node_t>(view);
                view->get_transformed_node()->add_transformer(node, wf::TRANSFORMER_2D);
            } else if (restarted && had_applied) {
                /* Preserve current displayed frame so retargeting mid-spring never jumps back. */
                node->capture_current_contents(true);
            }
            show();
            /* Send the single configure immediately so the app renders in parallel with the spring. */
            send_tx();
        } else {
            if (node) {
                view->get_transformed_node()->rem_transformer<snap_anim_node_t>();
                node.reset();
            }
            if (!move_tr) {
                move_tr = std::make_shared<wf::scene::view_2d_transformer_t>(view);
                view->get_transformed_node()->add_transformer(move_tr, wf::TRANSFORMER_2D, MOVE_TR_NAME);
            }
            send_tx();
            show();
        }
        output->render->schedule_redraw();
    }
};

/* The bar between two halves. Only a short piece in the middle takes touches, so apps keep the rest.
 * While held, draws a crisp full-height glass split line locked 1:1 to the finger/cursor (zero lag,
 * zero rubber-stretching, zero reflow spam). */
class divider_node_t : public wf::scene::node_t, public wf::pointer_interaction_t, public wf::touch_interaction_t {
  public:
    static constexpr double GRIP_W = 30, GRIP_H = 200, BAR_W = 6, BAR_H = 72;
    wf::output_t *output;
    double x = 0, y = 0;
    double line_top = 0, line_height = 0;
    bool held = false;
    bool centered = false;
    double offset = 0;
    std::function<void(double, bool)> on_drag; /* new x, and whether the finger lifted */

    divider_node_t(wf::output_t *wo) : node_t(false), output(wo) {}

    std::string stringify() const override {
        return "ashlar-divider " + stringify_flags();
    }

    wf::geometry_t get_bounding_box() override {
        if (held && line_height > 0) {
            return {x - GRIP_W / 2, line_top, GRIP_W, line_height};
        }
        return {x - GRIP_W / 2, y - GRIP_H / 2, GRIP_W, GRIP_H};
    }

    std::optional<wf::scene::input_node_t> find_node_at(const wf::pointf_t& at) override {
        wf::geometry_t grip{x - GRIP_W / 2, y - GRIP_H / 2, GRIP_W, GRIP_H};
        if (!(grip & at)) return {};
        return wf::scene::input_node_t{.node = this, .local_coords = at};
    }

    wf::pointer_interaction_t& pointer_interaction() override { return *this; }
    wf::touch_interaction_t& touch_interaction() override { return *this; }

    void set_held(bool h) {
        auto before = get_bounding_box();
        held = h;
        if (!held) centered = false;
        auto after = get_bounding_box();
        wf::scene::damage_node(shared_from_this(), wf::regionf_t{before} | after);
    }

    double finger_x(wf::pointf_t global) const {
        return global.x - output->get_layout_geometry().x;
    }

    void begin(double at) {
        offset = x - at;
        set_held(true);
    }

    void motion(double at) {
        if (held) on_drag(at + offset, false);
    }

    void end() {
        if (!held) return;
        set_held(false);
        on_drag(x, true);
    }

    void handle_pointer_enter(wf::pointf_t) override { wf::get_core().set_cursor("ew-resize"); }
    void handle_pointer_leave() override { wf::get_core().set_cursor("default"); }

    void handle_pointer_button(const wlr_pointer_button_event& ev) override {
        if (ev.state == WL_POINTER_BUTTON_STATE_PRESSED) begin(finger_x(wf::get_core().get_cursor_position()));
        else end();
    }

    void handle_pointer_motion(wf::pointf_t, uint32_t) override {
        motion(finger_x(wf::get_core().get_cursor_position()));
    }

    void handle_touch_down(uint32_t, int id, wf::pointf_t) override {
        if (!held) begin(finger_x(wf::get_core().get_touch_position(id)));
    }

    void handle_touch_motion(uint32_t, int id, wf::pointf_t) override {
        motion(finger_x(wf::get_core().get_touch_position(id)));
    }

    void handle_touch_up(uint32_t, int, wf::pointf_t) override { end(); }

    class instance_t : public wf::scene::simple_render_instance_t<divider_node_t> {
      public:
        using simple_render_instance_t::simple_render_instance_t;

        void render(const wf::scene::render_instruction_t& data) override {
            if (self->held && self->line_height > 0) {
                wf::geometry_t shadow{self->x - 2.0, self->line_top, 4.0, self->line_height};
                wf::geometry_t line{self->x - 1.0, self->line_top, 2.0, self->line_height};
                data.pass->add_rect({0.0, 0.0, 0.0, 0.28}, data.target, shadow, data.damage);
                wf::color_t line_col = self->centered
                    ? wf::color_t{0.55, 0.80, 1.0, 0.88}
                    : wf::color_t{0.96, 0.98, 1.0, 0.80};
                data.pass->add_rect(line_col, data.target, line, data.damage);
            }
            double w = self->held ? BAR_W + 2 : BAR_W, h = self->held ? BAR_H + 24 : BAR_H;
            wf::geometry_t bar{self->x - w / 2, self->y - h / 2, w, h};
            wf::geometry_t rim{bar.x - 1, bar.y - 1, w + 2, h + 2};
            data.pass->add_rect({0.0, 0.0, 0.0, 0.45}, data.target, rim, data.damage);
            wf::color_t bar_col = (self->held && self->centered)
                ? wf::color_t{0.62, 0.84, 1.0, 0.98}
                : wf::color_t{0.95, 0.97, 1.0, 0.95};
            data.pass->add_rect(bar_col, data.target, bar, data.damage);
        }
    };

    void gen_render_instances(std::vector<wf::scene::render_instance_uptr>& instances,
        wf::scene::damage_callback push_damage, wf::output_t *shown_on) override {
        if (shown_on == output) instances.push_back(std::make_unique<instance_t>(this, push_damage, shown_on));
    }
};

class ashlar_snap_t : public wf::plugin_interface_t, public wf::per_output_tracker_mixin_t<> {
    const std::array<std::string, 10> names = {"unused", "bl", "b", "br", "l", "c", "r", "tl", "t", "tr"};
    wf::ipc_activator_t bindings[10];
    wf::ipc_activator_t restore{"grid/restore"};
    wf::option_wrapper_t<int> snap_threshold{"move/snap_threshold"};
    wf::option_wrapper_t<int> quarter_snap_threshold{"move/quarter_snap_threshold"};
    wf::shared_data::ref_ptr_t<wf::move_drag::core_drag_t> drag;

    struct output_state_t {
        double split = 0.5; /* the left window's share of the width */
        std::shared_ptr<divider_node_t> divider;
        std::weak_ptr<wf::view_interface_t> left, right;
        bool shown = false;
    };
    std::map<wf::output_t*, output_state_t> outputs;

    struct {
        std::shared_ptr<wf::preview_indication_t> view;
        int slot = 0;
    } preview;

    wf::plugin_activation_data_t grab_interface{
        .name = "grid",
        .capabilities = wf::CAPABILITY_MANAGE_DESKTOP,
    };

    // ---- What the finger did --------------------------------------------------
    finger_path_t path;    /* of the window being dragged */
    finger_path_t touched; /* of the last touch, whatever it was on */
    int64_t lifted_ms = 0;
    bool by_touch = false;
    bool dragging = false;
    int slot_before_drag = 0;

    /* Comes before the window leaves its slot */
    wf::signal::connection_t<wf::move_drag::drag_focus_output_signal> on_drag_begin =
        [this] (wf::move_drag::drag_focus_output_signal*) {
        if (dragging || !drag->view) return;
        dragging = true;
        if (auto moving = drag->view->get_data<spring_move_t>()) {
            moving->cancel();
        }
        path.start(drag->tentative_grab_position.value_or(wf::pointf_t{0, 0}));
        slot_before_drag = slot_of(drag->view);
        hide_dividers();
    };

    wf::signal::connection_t<wf::move_drag::drag_motion_signal> on_drag_motion =
        [this] (wf::move_drag::drag_motion_signal *ev) {
        if (drag->view) {
            if (auto moving = drag->view->get_data<spring_move_t>()) {
                moving->cancel();
            }
        }
        by_touch = !wf::get_core().get_touch_state().fingers.empty();
        path.add(ev->current_position);
    };

    /* The move plugin puts the window down (see on_move) before or after this, and needs the samples for it */
    wf::signal::connection_t<wf::move_drag::drag_done_signal> on_drag_done =
        [this] (wf::move_drag::drag_done_signal*) {
        dragging = false;
        update_soon();
    };

    /* The slot for a window let go at this place without a flick. A finger is too thick for the corner quarters:
     * following the top of the screen to the side means "that half". The mouse keeps them. */
    int resting_slot(wf::output_t *output, wf::point_t at) {
        if (!by_touch) return calc_slot(output, at, snap_threshold, quarter_snap_threshold);
        auto area = output->workarea->get_workarea();
        if (at.x - area.x <= TOUCH_SIDE_ZONE) return SLOT_LEFT;
        if (area.x + area.width - at.x <= TOUCH_SIDE_ZONE) return SLOT_RIGHT;
        if (at.y - area.y <= TOUCH_TOP_ZONE) return SLOT_CENTER;
        return SLOT_NONE;
    }

    // ---- Placing windows ------------------------------------------------------
    wf::geometry_t slot_box(wf::output_t *output, int slot) {
        auto box = get_slot_dimensions(output, slot);
        if (!is_side(slot)) return box;
        auto area = output->workarea->get_workarea();
        double left = std::round(area.width * outputs[output].split);
        box.x = slot == SLOT_LEFT ? area.x : area.x + left;
        box.width = slot == SLOT_LEFT ? left : area.width - left;
        return box;
    }

    static bool can_adjust(wayfire_toplevel_view view) {
        const uint32_t need = wf::VIEW_ALLOW_MOVE | wf::VIEW_ALLOW_RESIZE;
        return view && (view->get_allowed_actions() & need) == need && view->get_output() &&
               view->toplevel()->pending().mapped;
    }

    static nonstd::observer_ptr<spring_move_t> spring(wayfire_toplevel_view view) {
        if (!view->has_data<spring_move_t>()) view->store_data(std::make_unique<spring_move_t>(view));
        return view->get_data<spring_move_t>();
    }

    void send(wayfire_toplevel_view view, int slot, wf::geometry_t to,
        std::optional<wf::geometry_t> from = {}, wf::pointf_t speed = {0, 0}) {
        view->get_data_safe<slot_data_t>()->slot = slot;
        view->erase_data<made_room_t>();
        spring(view)->go(to, get_tiled_edges_for_slot(slot), from, speed);
    }

    /* The windows of this workspace that can be seen, topmost first, without their dialogs. */
    static std::vector<wayfire_toplevel_view> visible_windows(wf::output_t *output) {
        std::vector<wayfire_toplevel_view> out;
        for (auto& v : output->wset()->get_views(wf::WSET_MAPPED_ONLY | wf::WSET_EXCLUDE_MINIMIZED |
            wf::WSET_CURRENT_WORKSPACE | wf::WSET_SORT_STACKING)) {
            if (!v->parent) out.push_back(v);
        }
        return out;
    }

    wayfire_toplevel_view window_in(wf::output_t *output, int slot, wayfire_toplevel_view but) {
        for (auto& v : visible_windows(output)) {
            if (v != but && slot_of(v) == slot && v->pending_tiled_edges()) return v;
        }
        return nullptr;
    }

    /* Puts a window into a slot, and its neighbour into what is left. from_slot: where it was before. */
    void put(wayfire_toplevel_view view, int slot, int from_slot,
        std::optional<wf::geometry_t> from = {}, wf::pointf_t speed = {0, 0}) {
        auto output = view->get_output();
        if (!is_side(slot)) {
            send(view, slot, slot_box(output, slot), from, speed);
            free_neighbour(view);
            update_soon();
            return;
        }

        wayfire_toplevel_view neighbour = nullptr;
        auto beside = window_in(output, other_side(slot), view);
        auto below = window_in(output, slot, view);
        if (is_side(from_slot) && from_slot != slot && below) {
            neighbour = below; /* swap */
        } else if (!beside) {
            for (auto& v : visible_windows(output)) {
                if (v == view) continue;
                if (v->pending_tiled_edges() == wf::TILED_EDGES_ALL && !v->pending_fullscreen() && can_adjust(v)) {
                    neighbour = v;
                }
                break; /* only the one that can be seen behind this window */
            }
        }
        if (!beside && !neighbour) outputs[output].split = 0.5;
        send(view, slot, slot_box(output, slot), from, speed);
        if (neighbour) {
            bool full = neighbour->pending_tiled_edges() == wf::TILED_EDGES_ALL;
            auto room = neighbour->get_data<made_room_t>();
            uint32_t kept = room ? room->for_view : 0;
            if (full) outputs[output].split = 0.5;
            send(neighbour, other_side(slot), slot_box(output, other_side(slot)));
            if (full) kept = view->get_id();
            if (kept) neighbour->get_data_safe<made_room_t>()->for_view = kept;
        }
        update_soon();
    }

    /* The window that this one pushed aside gets the whole screen back. */
    void free_neighbour(wayfire_toplevel_view view) {
        auto output = view->get_output();
        if (!output) return;
        for (auto& v : output->wset()->get_views(wf::WSET_MAPPED_ONLY)) {
            auto room = v->get_data<made_room_t>();
            if (v != view && room && room->for_view == view->get_id() && can_adjust(v) && is_side(slot_of(v))) {
                send(v, SLOT_CENTER, slot_box(output, SLOT_CENTER));
            }
        }
    }

    // ---- Called by the move plugin while a window is dragged ----------------------
    void show_preview(wf::output_t *output, int slot, bool instant_close = false) {
        if (preview.slot == slot) return;
        if (preview.view) {
            if (instant_close) {
                /* Close cleanly on drop so no shrinking preview box floats over the snapping window */
                preview.view->view->close();
                preview.view->view->damage();
            } else {
                preview.view->set_target_geometry(preview.view->get_target_geometry(), 0, true);
            }
            preview.view = nullptr;
        }
        preview.slot = slot;
        if (!slot) return;
        auto box = slot_box(output, slot);
        if (box.width <= 0 || box.height <= 0) return;
        wf::geometry_t card{
            box.x + 6,
            box.y + 6,
            std::max(1.0, box.width - 12),
            std::max(1.0, box.height - 12),
        };
        preview.view = std::make_shared<wf::preview_indication_t>(card, output, "move");
        preview.view->set_target_geometry(card, 1);
    }

    wf::signal::connection_t<grid_handle_move_signal> on_move = [this] (grid_handle_move_signal *ev) {
        ev->carried_out = true;
        if (ev->operation == wf::grid::MOVE_OP_CLEAR_PREVIEW) return show_preview(ev->output, 0, false);
        if (ev->operation == wf::grid::MOVE_OP_UPDATE_PREVIEW) {
            return show_preview(ev->output, resting_slot(ev->output, ev->input), false);
        }

        /* Dropped. ev->input is the mouse pointer once the finger is up, so use the last place of the drag. */
        auto at = ev->input;
        if (!path.samples.empty()) {
            auto p = path.samples.back().at - wf::origin(ev->output->get_layout_geometry());
            at = {(int)std::floor(p.x), (int)std::floor(p.y)};
        }
        auto speed = path.speed(wf::get_current_time());
        int slot = path.flick(speed);
        if (!slot) slot = resting_slot(ev->output, at);
        show_preview(ev->output, 0, slot != 0);
        auto view = ev->view;
        if (!can_adjust(view)) return;

        /* Where the window is on the screen right now */
        auto box = view->get_pending_geometry();
        auto cur = view->get_geometry();
        auto from = box;
        if (auto moving = view->get_data<spring_move_t>()) {
            auto now = moving->shown();
            double rx = (at.x - box.x) / std::max(1.0, (double)box.width);
            double ry = (at.y - box.y) / std::max(1.0, (double)box.height);
            from = {at.x - rx * now.width, at.y - ry * now.height, now.width, now.height};
        } else if (std::abs(cur.width - box.width) > 2.0 || std::abs(cur.height - box.height) > 2.0) {
            /* Dropped during snap-off before client committed the smaller geometry: start from actual visible size. */
            double rx = (at.x - box.x) / std::max(1.0, (double)box.width);
            double ry = (at.y - box.y) / std::max(1.0, (double)box.height);
            from = {at.x - rx * cur.width, at.y - ry * cur.height, cur.width, cur.height};
        }
        if (slot) return put(view, slot, slot_before_drag, from, speed);

        /* Left floating: keep hold of its title bar */
        auto to = keep_reachable(ev->output, box);
        if (to != box || view->has_data<spring_move_t>()) spring(view)->go(to, 0, from, speed);
        view->erase_data<slot_data_t>();
        view->erase_data<made_room_t>();
        free_neighbour(view);
    };

    // ---- Touches that are over before the app has asked for the move ------------------
    static std::optional<wf::pointf_t> only_finger() {
        auto& fingers = wf::get_core().get_touch_state().fingers;
        if (fingers.size() != 1) return {};
        auto p = fingers.begin()->second.current;
        return wf::pointf_t{p.x, p.y};
    }

    wf::signal::connection_t<wf::post_input_event_signal<wlr_touch_down_event>> on_touch_down = [this] (auto) {
        lifted_ms = 0;
        if (auto at = only_finger()) {
            touched.start(*at);
            touched.add(*at);
        }
    };
    wf::signal::connection_t<wf::post_input_event_signal<wlr_touch_motion_event>> on_touch_motion = [this] (auto) {
        if (auto at = only_finger()) touched.add(*at);
    };
    wf::signal::connection_t<wf::post_input_event_signal<wlr_touch_up_event>> on_touch_up = [this] (auto) {
        if (wf::get_core().get_touch_state().fingers.empty()) lifted_ms = wf::get_current_time();
    };
    wf::signal::connection_t<wf::input_event_signal<wlr_pointer_button_event>> on_button = [this] (auto) {
        lifted_ms = 0;
    };

    /* Wayfire only accepts an app's move request while nothing was pressed or lifted since the touch it answers. A
     * busy app asks later than that, and its flick would do nothing. */
    struct move_listener_t : public wf::custom_data_t {
        wf::wl_listener_wrapper on_request, on_destroy;
    };

    void listen(wayfire_view v) {
        auto view = wf::toplevel_cast(v);
        auto surface = view ? view->get_wlr_surface() : nullptr;
        auto xdg = surface ? wlr_xdg_toplevel_try_from_wlr_surface(surface) : nullptr;
        if (!xdg || view->has_data<move_listener_t>()) return;
        auto data = std::make_unique<move_listener_t>();
        data->on_request.set_callback([this, view] (void*) { app_wants_move(view); });
        data->on_request.connect(&xdg->events.request_move);
        /* wlroots stops the whole session if anything still listens when the app's window is destroyed. Wayfire
         * reports a window as gone later than that while it is still being resized, such as when the screen turns. */
        data->on_destroy.set_callback([d = data.get()] (void*) {
            d->on_request.disconnect();
            d->on_destroy.disconnect();
        });
        data->on_destroy.connect(&xdg->events.destroy);
        view->store_data(std::move(data));
    }

    /* Comes after Wayfire's own handling */
    void app_wants_move(wayfire_toplevel_view view) {
        if (drag->view || !view->get_output()) return;
        if (!lifted_ms) {
            if (only_finger()) wf::get_core().default_wm->move_request(view);
            return;
        }
        if (wf::get_current_time() - lifted_ms > LATE_MOVE_MS) return;
        auto speed = touched.speed(lifted_ms);
        int slot = touched.flick(speed);
        lifted_ms = 0;
        if (!can_adjust(view)) return;
        auto from = view->get_pending_geometry();
        if (slot) return put(view, slot, slot_of(view), from, speed);
        auto d = touched.travel();
        if (view->pending_tiled_edges() || std::hypot(d.x, d.y) < 8) return;
        auto to = from;
        to.x += d.x;
        to.y += d.y;
        spring(view)->go(keep_reachable(view->get_output(), to), 0, from, {0, 0});
    }

    static wf::geometry_t keep_reachable(wf::output_t *output, wf::geometry_t box) {
        auto area = output->workarea->get_workarea();
        double keep = std::min<double>(KEEP_VISIBLE, box.width);
        box.x = std::clamp<double>(box.x, area.x + keep - box.width, area.x + area.width - keep);
        box.y = std::clamp<double>(box.y, area.y, std::max<double>(area.y, area.y + area.height - 60));
        return box;
    }

    wf::shared_data::ref_ptr_t<wf::ipc::method_repository_t> ipc;

    wf::json_t grab_window() {
        if (drag->view) return wf::ipc::json_ok(); /* the app was quicker */
        auto at = only_finger();
        if (!at) return wf::ipc::json_error("no finger on the screen");
        auto view = wf::toplevel_cast(wf::get_core().get_view_at(touched.origin));
        if (!view || !view->get_output() || view->role != wf::VIEW_ROLE_TOPLEVEL) {
            return wf::ipc::json_error("no window there");
        }
        view = wf::find_topmost_parent(view);
        double top = view->get_geometry().y + view->get_output()->get_layout_geometry().y;
        if (touched.origin.y - top > GRAB_ZONE) return wf::ipc::json_error("not at the top of a window");
        wf::get_core().default_wm->focus_raise_view(view);
        wf::get_core().default_wm->move_request(view);
        return drag->view ? wf::ipc::json_ok() : wf::ipc::json_error("this window cannot be moved");
    }

    // ---- Requests from apps, buttons, keys and IPC --------------------------------
    wf::signal::connection_t<wf::view_tile_request_signal> on_tile = [this] (wf::view_tile_request_signal *ev) {
        if (ev->carried_out || !can_adjust(ev->view) || !ev->view->get_wset()) return;
        int slot = get_slot_from_tiled_edges(ev->edges);
        auto output = ev->view->get_output();
        auto area = output->workarea->get_workarea();
        if (slot) {
            ev->carried_out = true;
            auto delta = ev->workspace - ev->view->get_wset()->get_current_workspace();
            if (delta.x || delta.y) {
                auto box = slot_box(output, slot);
                auto screen = output->get_screen_size();
                box.x += delta.x * screen.width;
                box.y += delta.y * screen.height;
                return send(ev->view, slot, box);
            }
            return put(ev->view, slot, slot_of(ev->view));
        }

        /* Back to its own size. One that never had one, or was as big as the screen, gets a comfortable one:
         * otherwise pulling a full-screen window off the top changes nothing. */
        auto want = ev->desired_size;
        if (want.width <= 0 || (want.width > area.width * 0.9 && want.height > area.height * 0.85)) {
            want.width = std::round(area.width * (area.width > area.height ? 0.62 : 0.8));
            want.height = std::round(area.height * (area.width > area.height ? 0.72 : 0.55));
            want.x = area.x + std::round((area.width - want.width) / 2);
            want.y = area.y + std::round((area.height - want.height) / 2);
        }
        ev->carried_out = true;
        if (drag->view == ev->view) {
            /* Do not attach spring_move_t/snap_anim_node_t while move-drag owns the view,
             * even before drag_focus_output_signal sets dragging=true. */
            if (auto moving = ev->view->get_data<spring_move_t>()) {
                moving->cancel();
            }
            ev->view->erase_data<slot_data_t>();
            ev->view->erase_data<made_room_t>();
            auto& pending = ev->view->toplevel()->pending();
            wf::get_core().default_wm->update_last_windowed_geometry(ev->view);
            pending.fullscreen = false;
            pending.tiled_edges = 0;
            pending.geometry = want;
            auto tx = wf::txn::transaction_t::create();
            tx->add_object(ev->view->toplevel());
            wf::get_core().tx_manager->schedule_transaction(std::move(tx));
            update_soon();
            return;
        }
        send(ev->view, 0, want);
        if (!dragging && !drag->view) free_neighbour(ev->view); /* a dragged one may go to the other side next */
        update_soon();
    };

    wf::signal::connection_t<wf::view_fullscreen_request_signal> on_fullscreen =
        [this] (wf::view_fullscreen_request_signal *ev) {
        if (ev->carried_out || ev->desired_size.width <= 0 || !can_adjust(ev->view) || !ev->view->get_wset()) return;
        int edges = -1;
        auto box = ev->desired_size;
        int slot = slot_of(ev->view);
        if (!ev->state && slot > 0) {
            box = slot_box(ev->view->get_output(), slot);
            edges = get_tiled_edges_for_slot(slot);
        }
        ev->carried_out = true;
        spring(ev->view)->go(box, edges, {}, {0, 0});
        update_soon();
    };

    wf::signal::connection_t<wf::view_tiled_signal> on_tiled = [this] (wf::view_tiled_signal *ev) {
        if (ev->new_edges != get_tiled_edges_for_slot(slot_of(ev->view))) {
            ev->view->erase_data<slot_data_t>();
            ev->view->erase_data<made_room_t>();
        }
        update_soon();
    };

    wf::signal::connection_t<wf::workarea_changed_signal> on_workarea = [this] (wf::workarea_changed_signal *ev) {
        auto screen = ev->output->get_relative_geometry();
        for (auto& view : ev->output->wset()->get_views(wf::WSET_MAPPED_ONLY)) {
            auto now = view->get_pending_geometry();
            /* Maximized by something else, such as a window rule */
            if (view->pending_tiled_edges() && now.width == ev->old_workarea.width &&
                now.height == ev->old_workarea.height) {
                view->get_data_safe<slot_data_t>()->slot = SLOT_CENTER;
            }
            int slot = slot_of(view);
            if (!slot || view->pending_fullscreen() || !can_adjust(view)) continue;
            auto box = slot_box(ev->output, slot);
            box.x += std::floor(now.x / screen.width) * screen.width;
            box.y += std::floor(now.y / screen.height) * screen.height;
            if (box != now) spring(view)->go(box, get_tiled_edges_for_slot(slot), {}, {0, 0});
        }
        update_soon();
    };

    // ---- The handle between two halves ----------------------------------------------
    wf::wl_idle_call update_idle;
    wf::wl_timer<false> divider_retry;

    void update_soon() {
        update_idle.run_once([this] () { update_dividers(); });
    }

    void hide(output_state_t& s) {
        if (s.shown) {
            wf::scene::remove_child(s.divider);
            s.shown = false;
            s.divider->held = false;
            s.divider->centered = false;
        }
    }

    void hide_dividers() {
        for (auto& [_, s] : outputs) hide(s);
    }

    static bool is_glass_animating(wayfire_toplevel_view v) {
        return v && v->get_transformed_node()->get_transformer("ashlar-glass-anim-2d") != nullptr;
    }

    void update_dividers() {
        bool retry_later = false;
        for (auto& [output, s] : outputs) {
            if (s.divider && s.divider->held) continue;
            auto views = visible_windows(output);
            bool animating = views.size() >= 2 && (is_glass_animating(views[0]) || is_glass_animating(views[1]));
            if (animating) retry_later = true;
            bool pair = !dragging && !animating && views.size() >= 2 && is_side(slot_of(views[0])) &&
                slot_of(views[1]) == other_side(slot_of(views[0])) &&
                !views[0]->pending_fullscreen() && !views[1]->pending_fullscreen() &&
                !views[0]->has_data<spring_move_t>() && !views[1]->has_data<spring_move_t>();
            if (!pair) {
                hide(s);
                continue;
            }
            auto left = slot_of(views[0]) == SLOT_LEFT ? views[0] : views[1];
            auto right = left == views[0] ? views[1] : views[0];
            s.left = left->weak_from_this();
            s.right = right->weak_from_this();
            place_divider(output, s);
            stack_divider(views[0], s);
        }
        if (retry_later) {
            divider_retry.set_timeout(60, [this] () { update_dividers(); });
        }
    }

    /* Puts the bar right in front of its two windows and behind everything else. Wayfire keeps the dialogs of a window
     * inside of the node of that window, so the bar goes in there, too, between the front window and its dialogs. */
    void stack_divider(wayfire_toplevel_view front, output_state_t& s) {
        auto parent = std::dynamic_pointer_cast<wf::scene::floating_inner_node_t>(front->get_root_node());
        if (s.shown && s.divider->parent() != parent.get()) hide(s);
        if (!parent) return;
        auto old = parent->get_children();
        auto list = old;
        list.erase(std::remove(list.begin(), list.end(), s.divider), list.end());
        /* The first one is the one in front. */
        auto window = std::find_if(list.begin(), list.end(), [&] (const wf::scene::node_ptr& child) {
            for (wf::scene::node_t *at = front->get_surface_root_node().get(); at; at = at->parent()) {
                if (at == child.get()) return true;
            }
            return false;
        });
        list.insert(window, s.divider);
        if (list != old) {
            parent->set_children_list(list);
            wf::scene::update(parent, wf::scene::update_flag::CHILDREN_LIST);
            wf::scene::damage_node(s.divider, s.divider->get_bounding_box());
        }
        s.shown = true;
    }

    void place_divider(wf::output_t *output, output_state_t& s) {
        auto area = output->workarea->get_workarea();
        if (!s.divider) {
            s.divider = std::make_shared<divider_node_t>(output);
            s.divider->on_drag = [this, output] (double x, bool done) { drag_divider(output, x, done); };
        }
        auto before = s.divider->get_bounding_box();
        s.divider->x = area.x + std::round(area.width * s.split);
        s.divider->y = area.y + area.height / 2.0;
        s.divider->line_top = area.y;
        s.divider->line_height = area.height;
        if (s.shown) {
            wf::scene::damage_node(s.divider, wf::regionf_t{before} | s.divider->get_bounding_box());
        }
    }

    void drag_divider(wf::output_t *output, double x, bool done) {
        auto& s = outputs[output];
        auto left = wf::toplevel_cast(wayfire_view{s.left.lock().get()});
        auto right = wf::toplevel_cast(wayfire_view{s.right.lock().get()});
        auto area = output->workarea->get_workarea();
        if (!left || !right || slot_of(left) != SLOT_LEFT || slot_of(right) != SLOT_RIGHT) {
            return update_soon();
        }
        s.split = std::clamp((x - area.x) / area.width, SPLIT_MIN, 1.0 - SPLIT_MIN);
        bool near_center = std::abs(s.split - 0.5) < 0.035;
        if (s.divider) s.divider->centered = !done && near_center;
        if (done && near_center) s.split = 0.5;
        auto left_box = slot_box(output, SLOT_LEFT);
        auto right_box = slot_box(output, SLOT_RIGHT);
        if (done) {
            /* Hide the divider while both windows spring cleanly into their new halves;
             * spring_move_t::on_settled brings it back once they finish settling. */
            hide(s);
            if (left_box != left->get_pending_geometry()) {
                spring(left)->go(left_box, get_tiled_edges_for_slot(SLOT_LEFT), {}, {0, 0});
            }
            if (right_box != right->get_pending_geometry()) {
                spring(right)->go(right_box, get_tiled_edges_for_slot(SLOT_RIGHT), {}, {0, 0});
            }
            update_soon();
            return;
        }
        place_divider(output, s);
    }

    wf::signal::connection_t<wf::view_mapped_signal> on_mapped = [this] (wf::view_mapped_signal *ev) {
        listen(ev->view);
        update_soon();
    };
    wf::signal::connection_t<wf::view_unmapped_signal> on_unmapped = [] (wf::view_unmapped_signal *ev) {
        ev->view->erase_data<move_listener_t>();
    };
    wf::signal::connection_t<wf::view_focus_request_signal> on_focus = [this] (auto) { update_soon(); };
    wf::signal::connection_t<wf::keyboard_focus_changed_signal> on_kbd_focus = [this] (auto) { update_soon(); };
    wf::signal::connection_t<wf::view_disappeared_signal> on_gone = [this] (wf::view_disappeared_signal *ev) {
        if (auto view = wf::toplevel_cast(ev->view)) free_neighbour(view);
        /* The bar is inside of a window, and must be out of it before that is gone. */
        for (auto& [_, s] : outputs) {
            if (s.shown && s.divider->parent() == ev->view->get_root_node().get()) hide(s);
        }
        update_soon();
    };
    wf::signal::connection_t<wf::view_minimized_signal> on_minimized = [this] (wf::view_minimized_signal *ev) {
        if (ev->view->minimized) free_neighbour(ev->view);
        update_soon();
    };

  public:
    void init() override {
        init_output_tracking();
        spring_move_t::on_settled = [this] () { update_soon(); };
        restore.set_handler([this] (wf::output_t *wo, wayfire_view v) {
            auto view = wf::toplevel_cast(v);
            if (!view || !wo->can_activate_plugin(&grab_interface)) return false;
            wf::get_core().default_wm->tile_request(view, 0);
            return true;
        });
        for (int i = 1; i < 10; i++) {
            bindings[i].load_from_xml_option("grid/slot_" + names[i]);
            bindings[i].set_handler([this, i] (wf::output_t *wo, wayfire_view v) {
                auto view = wf::toplevel_cast(v);
                if (!wo->can_activate_plugin(&grab_interface) || !can_adjust(view)) return false;
                if (view->minimized) wf::get_core().default_wm->minimize_request(view, false);
                put(view, i, slot_of(view));
                return true;
            });
        }
        wf::get_core().connect(&on_move);
        wf::get_core().connect(&on_mapped);
        wf::get_core().connect(&on_unmapped);
        wf::get_core().connect(&on_focus);
        wf::get_core().connect(&on_kbd_focus);
        for (auto& view : wf::get_core().get_all_views()) {
            if (view->is_mapped()) listen(view);
        }
        wf::get_core().connect(&on_touch_down);
        wf::get_core().connect(&on_touch_motion);
        wf::get_core().connect(&on_touch_up);
        wf::get_core().connect(&on_button);
        ipc->register_method("ashlar/grab-window", [this] (wf::json_t) { return grab_window(); });
        drag->connect(&on_drag_begin);
        drag->connect(&on_drag_motion);
        drag->connect(&on_drag_done);
        LOGI("ashlar-snap: flick, spring and side-by-side windows ready");
    }

    void handle_new_output(wf::output_t *output) override {
        outputs[output];
        output->connect(&on_workarea);
       output->connect(&on_tile);
        output->connect(&on_fullscreen);
        output->connect(&on_tiled);
        output->connect(&on_gone);
        output->connect(&on_minimized);
    }

    void handle_output_removed(wf::output_t *output) override {
        auto it = outputs.find(output);
        if (it == outputs.end()) return;
        hide(it->second);
        outputs.erase(it);
    }

    void fini() override {
        spring_move_t::on_settled = nullptr;
        ipc->unregister_method("ashlar/grab-window");
        update_idle.disconnect();
        divider_retry.disconnect();
        hide_dividers();
        preview.view = nullptr;
        for (auto& view : wf::get_core().get_all_views()) {
            view->erase_data<move_listener_t>();
            view->erase_data<spring_move_t>();
            view->erase_data<slot_data_t>();
            view->erase_data<made_room_t>();
        }
        fini_output_tracking();
        outputs.clear();
    }
};

} // namespace

DECLARE_WAYFIRE_PLUGIN(ashlar_snap_t);
