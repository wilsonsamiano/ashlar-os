/*
 * ashlar-slide.cpp — iPadOS-style bottom swipe between windows, for Wayfire 0.11.
 *
 * `ashlar/slide` is driven by ashlar-gestures while the Type Cover is off. The finger's x is a fraction of the
 * screen, 0 at the left. The current window and its neighbour keep their real size and slide with the finger,
 * with a gap between them. Letting go springs to the neighbour or back. The apps do not reflow.
 *
 * A plugin of its own, so a running desktop can load it without unloading ashlar-snap (Wayfire keeps a plugin
 * library mapped for as long as that plugin has ever been loaded).
 *
 * Compiled strictly for baseline x86-64 (NO AVX/AVX2) for Surface Go 2 compatibility.
 */

#include <wayfire/plugin.hpp>
#include <wayfire/core.hpp>
#include <wayfire/plugins/common/shared-core-data.hpp>
#include <wayfire/util.hpp>
#include <wayfire/output.hpp>
#include <wayfire/per-output-plugin.hpp>
#include <wayfire/plugins/ipc/ipc-method-repository.hpp>
#include <wayfire/plugins/ipc/ipc-helpers.hpp>
#include <wayfire/render-manager.hpp>
#include <wayfire/seat.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/toplevel-view.hpp>
#include <wayfire/view-transform.hpp>
#include <wayfire/view-helpers.hpp>
#include <wayfire/window-manager.hpp>
#include <wayfire/workspace-set.hpp>

#include <algorithm>
#include <cmath>
#include <functional>
#include <memory>
#include <vector>

namespace {

constexpr double SPRING_RESPONSE = 0.36;
constexpr double SPRING_DAMPING = 0.88;
constexpr double SLIDE_GAP = 28.0;
constexpr double SLIDE_COMMIT = 0.30;
constexpr double SLIDE_FLICK = 0.85;
constexpr double SLIDE_MIN_FLICK = 0.05;
constexpr const char *SLIDE_NODE = "ashlar-slide";

class app_slide_t {
    struct card_t {
        std::weak_ptr<wf::view_interface_t> view;
        std::shared_ptr<wf::scene::view_2d_transformer_t> node;
        bool woke = false;
        bool front = false;
    };

    wf::plugin_activation_data_t activation{
        .name = "ashlar-slide",
        .capabilities = wf::CAPABILITY_MANAGE_DESKTOP,
    };
    wf::output_t *output = nullptr;
    std::vector<card_t> cards;
    size_t current = 0;
    double width = 1.0;
    double origin_x = 0.0;
    double offset = 0.0;
    double velocity = 0.0;
    double target = 0.0;
    int commit_dir = 0;
    bool dragging = false;
    bool settling = false;
    bool halting = false;
    int64_t last_ms = 0;

    wf::effect_hook_t on_frame = [this] () { step(); };
    // A window also disappears when it is minimized. It lives on then, so what moved it has to be taken off as well.
    wf::signal::connection_t<wf::view_disappeared_signal> on_gone = [this] (wf::view_disappeared_signal *ev) {
        if (!ev->view) return;
        uint32_t id = ev->view->get_id();
        for (auto& card : cards) {
            auto view = open(card);
            if (view && view->get_id() == id) {
                halt();
                return;
            }
        }
    };

    static wayfire_toplevel_view open(const card_t& card) {
        auto held = card.view.lock();
        return held ? wf::toplevel_cast(wayfire_view{held.get()}) : nullptr;
    }

    wayfire_toplevel_view neighbor(int dir) const {
        if (cards.size() < 2 || dir == 0) return nullptr;
        size_t count = cards.size();
        size_t index = dir > 0 ? (current + 1) % count : (current + count - 1) % count;
        return open(cards[index]);
    }

    double followed(double dx) const {
        if (cards.size() >= 2) return dx;
        double cap = width * 0.15;
        double sign = dx < 0.0 ? -1.0 : 1.0;
        return sign * cap * (1.0 - std::exp(-std::abs(dx) / cap));
    }

    void drop_node(card_t& card) {
        if (!card.node) return;
        if (auto view = open(card)) view->get_transformed_node()->rem_transformer(SLIDE_NODE);
        card.node.reset();
    }

    void show(card_t& card, double dx) {
        auto view = open(card);
        if (!view || !view->is_mapped()) return;
        bool visible = std::abs(dx) < width * 0.98;
        if (visible && view->minimized && !card.woke) {
            card.woke = true;
            // Not `minimize_request`: that gives it the keyboard, and Wayfire can crash when it changes to and fro.
            view->set_minimized(false);
        }
        if (!card.node) {
            card.node = std::make_shared<wf::scene::view_2d_transformer_t>(view);
            view->get_transformed_node()->add_transformer(card.node, wf::TRANSFORMER_2D, SLIDE_NODE);
        }
        if (visible && !card.front) {
            card.front = true;
            wf::view_bring_to_front(view);
            if (auto keep = open(cards[current]); keep && keep != view) wf::view_bring_to_front(keep);
        }
        view->get_transformed_node()->begin_transform_update();
        card.node->translation_x = static_cast<float>(dx);
        card.node->translation_y = 0.0f;
        card.node->scale_x = card.node->scale_y = 1.0f;
        card.node->alpha = 1.0f;
        view->get_transformed_node()->end_transform_update();
    }

    void place(double shown) {
        if (cards.empty() || !output) return;
        double span = width + SLIDE_GAP;
        show(cards[current], shown);
        if (cards.size() >= 2) {
            size_t count = cards.size();
            size_t next = (current + 1) % count;
            size_t prev = (current + count - 1) % count;
            if (next == prev) show(cards[next], shown <= 0.0 ? span + shown : -span + shown);
            else {
                show(cards[next], span + shown);
                show(cards[prev], -span + shown);
            }
        }
        output->render->schedule_redraw();
    }

    void stop_hook() {
        if (output && settling) output->render->rem_effect(&on_frame);
        settling = false;
    }

  public:
    app_slide_t() {
        activation.cancel = [this] () { halt(); };
    }

    app_slide_t(const app_slide_t&) = delete;
    app_slide_t& operator =(const app_slide_t&) = delete;

    /** Puts every window back where it belongs, and those that were only woken for this to sleep, apart from `keep`. */
    void halt(wayfire_toplevel_view keep = nullptr) {
        if (halting) return;
        halting = true;
        on_gone.disconnect();
        stop_hook();
        dragging = false;
        // First all windows are back in their places, and only then something else may happen to them.
        for (auto& card : cards) drop_node(card);
        auto done = std::move(cards);
        cards.clear();
        if (output) output->deactivate_plugin(&activation);
        output = nullptr;
        for (auto& card : done) {
            auto view = open(card);
            if (card.woke && view && view != keep && view->is_mapped()) {
                view->set_minimized(true);
            }
        }
        halting = false;
    }

    wf::json_t begin(double x) {
        halt();
        output = wf::get_core().seat->get_active_output();
        if (!output || !output->wset()) return wf::ipc::json_error("no screen");
        if (!output->can_activate_plugin(&activation)) {
            output = nullptr;
            return wf::ipc::json_error("busy");
        }
        current = 0;
        for (auto& view : output->wset()->get_views(wf::WSET_MAPPED_ONLY | wf::WSET_CURRENT_WORKSPACE)) {
            if (view->parent || view->role != wf::VIEW_ROLE_TOPLEVEL || !view->is_mapped()) continue;
            if (view->activated) current = cards.size();
            cards.push_back(card_t{view->weak_from_this(), {}, false, false});
        }
        if (cards.empty()) {
            output = nullptr;
            return wf::ipc::json_error("no window");
        }
        if (!output->activate_plugin(&activation)) {
            cards.clear();
            output = nullptr;
            return wf::ipc::json_error("busy");
        }
        output->connect(&on_gone);
        width = std::max(1.0, output->get_screen_size().width);
        origin_x = x;
        offset = 0.0;
        dragging = true;
        return wf::ipc::json_ok();
    }

    void move(double x, double speed) {
        if (!dragging || !output) return;
        velocity = speed * width;
        offset = followed((x - origin_x) * width);
        place(offset);
    }

    void release(double x, double speed, bool finish) {
        if (!dragging || !output) return;
        dragging = false;
        double dx = (x - origin_x) * width;
        offset = followed(dx);
        velocity = speed * width;
        if (cards.size() < 2) velocity *= 0.25;
        bool flicked = finish && std::abs(speed) >= SLIDE_FLICK && speed * dx > 0.0 &&
            std::abs(dx) >= width * SLIDE_MIN_FLICK;
        bool far = finish && std::abs(dx) >= width * SLIDE_COMMIT;
        commit_dir = (cards.size() >= 2 && (flicked || far)) ? (dx < 0.0 ? 1 : -1) : 0;
        target = commit_dir == 0 ? 0.0 : (commit_dir > 0 ? -(width + SLIDE_GAP) : width + SLIDE_GAP);
        last_ms = wf::get_current_time();
        settling = true;
        output->render->add_effect(&on_frame, wf::OUTPUT_EFFECT_PRE);
        output->render->schedule_redraw();
    }

    void step() {
        if (!settling || !output) return;
        int64_t now = wf::get_current_time();
        double left = std::clamp((now - last_ms) / 1000.0, 0.0, 0.05);
        last_ms = now;
        const double w = 2.0 * M_PI / SPRING_RESPONSE;
        while (left > 0.0) {
            double dt = std::min(left, 0.004);
            left -= dt;
            double a = w * w * (target - offset) - 2.0 * SPRING_DAMPING * w * velocity;
            velocity += a * dt;
            offset += velocity * dt;
        }
        if (std::abs(target - offset) < 0.5 && std::abs(velocity) < 20.0) {
            offset = target;
            place(offset);
            auto incoming = neighbor(commit_dir);
            if (incoming && incoming->is_mapped()) wf::get_core().default_wm->focus_raise_view(incoming);
            halt(incoming);
            return;
        }
        place(offset);
    }
};

class ashlar_slide_t : public wf::plugin_interface_t {
    wf::shared_data::ref_ptr_t<wf::ipc::method_repository_t> ipc;
    app_slide_t slide;

  public:
    void init() override {
        ipc->register_method("ashlar/slide", [this] (wf::json_t data) {
            auto phase = wf::ipc::json_get_string(data, "phase");
            double x = wf::ipc::json_get_double(data, "x");
            double speed = wf::ipc::json_get_optional_double(data, "velocity").value_or(0.0);
            if (phase == "begin") return slide.begin(x);
            if (phase == "move") {
                slide.move(x, speed);
                return wf::ipc::json_ok();
            }
            if (phase == "end") slide.release(x, speed, true);
            else if (phase == "cancel") slide.release(x, 0.0, false);
            else return wf::ipc::json_error("unknown phase");
            return wf::ipc::json_ok();
        });
        LOGI("ashlar-slide: windows follow a bottom swipe");
    }

    void fini() override {
        slide.halt();
        ipc->unregister_method("ashlar/slide");
    }
};

} // namespace

DECLARE_WAYFIRE_PLUGIN(ashlar_slide_t);
