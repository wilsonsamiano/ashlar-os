#include <map>
#include <memory>
#include <wayfire/util.hpp>
#include <wayfire/per-output-plugin.hpp>
#include <wayfire/view.hpp>
#include <wayfire/workarea.hpp>
#include <wayfire/matcher.hpp>
#include <wayfire/workspace-set.hpp>
#include <wayfire/output.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/txn/transaction-manager.hpp>

#include "deco-subsurface.hpp"
#include "wayfire/core.hpp"
#include "wayfire/plugin.hpp"
#include "wayfire/signal-provider.hpp"
#include "wayfire/toplevel-view.hpp"
#include "wayfire/toplevel.hpp"

// Not wayfire/nonstd/wlroots-full.hpp, which needs the Vulkan headers
extern "C"
{
#include <wlr/types/wlr_xdg_decoration_v1.h>
#include <wlr/types/wlr_xdg_shell.h>
#include <wlr/util/edges.h>
}

/**
 * Apps such as Discord, VS Code and Chromium ask for no frame, because they draw a title bar of their own
 * that does not follow the theme. They are told that they get the frame anyway, and that every edge
 * touches something, so that they leave out their own shadow, which would push the window out of the frame.
 * GTK apps do not take part in this: they draw the themed title bar themselves.
 */
class frame_for_everyone_t
{
    struct decoration_t
    {
        wf::wl_listener_wrapper on_request, on_commit, on_destroy;
    };

    std::map<wlr_xdg_toplevel_decoration_v1*, std::unique_ptr<decoration_t>> decorations;
    wf::wl_listener_wrapper on_new;

    static void insist(wlr_xdg_toplevel_decoration_v1 *deco)
    {
        // Before a window's first commit, wlroots does not allow answering it
        if (deco->toplevel->base->initialized &&
            (deco->requested_mode == WLR_XDG_TOPLEVEL_DECORATION_V1_MODE_CLIENT_SIDE))
        {
            wlr_xdg_toplevel_decoration_v1_set_mode(deco, WLR_XDG_TOPLEVEL_DECORATION_V1_MODE_SERVER_SIDE);
        }
    }

    /** Electron 41 and later draw a shadow whatever the answer, except along the edges that touch something */
    static void leave_out_shadow(wlr_xdg_toplevel_decoration_v1 *deco)
    {
        const uint32_t all_edges = WLR_EDGE_LEFT | WLR_EDGE_RIGHT | WLR_EDGE_TOP | WLR_EDGE_BOTTOM;
        if (deco->toplevel->base->initialized &&
            (deco->requested_mode == WLR_XDG_TOPLEVEL_DECORATION_V1_MODE_CLIENT_SIDE) &&
            (deco->toplevel->scheduled.tiled != all_edges))
        {
            wlr_xdg_toplevel_set_tiled(deco->toplevel, all_edges);
        }

        // Electron 42 calls an area opaque that reaches past its window, so the frame there would not be drawn
        auto surface = deco->toplevel->base->surface;
        const auto& window = deco->toplevel->base->geometry;
        if (window.x || window.y)
        {
            pixman_region32_intersect_rect(&surface->opaque_region, &surface->opaque_region,
                window.x, window.y, window.width, window.height);
        }
    }

  public:
    void start()
    {
        auto manager = wf::get_core().protocols.xdg_decorator;
        if (!manager)
        {
            return;
        }

        // Connected after Wayfire's own handlers, which grant what the app asks for, so this answer is the last
        on_new.set_callback([this] (void *data)
        {
            auto deco    = static_cast<wlr_xdg_toplevel_decoration_v1*>(data);
            auto& handle = decorations[deco] = std::make_unique<decoration_t>();
            handle->on_request.set_callback([deco] (void*) { insist(deco); });
            handle->on_commit.set_callback([deco] (void*)
            {
                if (deco->toplevel->base->initial_commit)
                {
                    insist(deco);
                }

                // On every commit, because Wayfire resets the edges when a window is restored
                leave_out_shadow(deco);
            });
            handle->on_destroy.set_callback([this, deco] (void*) { decorations.erase(deco); });
            handle->on_request.connect(&deco->events.request_mode);
            handle->on_commit.connect(&deco->toplevel->base->surface->events.commit);
            handle->on_destroy.connect(&deco->events.destroy);
            insist(deco);
        });
        on_new.connect(&manager->events.new_toplevel_decoration);
    }

    void stop()
    {
        on_new.disconnect();
        decorations.clear();
    }

    /** Splash screens, pop-ups and other windows without a frame that have no use for the three buttons */
    bool is_better_without(wayfire_toplevel_view view)
    {
        auto surface  = view->get_wlr_surface();
        auto toplevel = surface ? wlr_xdg_toplevel_try_from_wlr_surface(surface) : nullptr;
        if (!toplevel)
        {
            return false;
        }

        for (auto& [deco, _] : decorations)
        {
            if ((deco->toplevel == toplevel) &&
                (deco->requested_mode == WLR_XDG_TOPLEVEL_DECORATION_V1_MODE_CLIENT_SIDE))
            {
                const auto& state = toplevel->current;
                return toplevel->parent || (state.max_width && state.max_height &&
                    (state.min_width == state.max_width) && (state.min_height == state.max_height));
            }
        }

        return false;
    }
};

class wayfire_decoration : public wf::plugin_interface_t
{
    wf::view_matcher_t ignore_views{"decoration/ignore_views"};
    wf::view_matcher_t forced_views{"decoration/forced_views"};
    frame_for_everyone_t frame_for_everyone;

    wf::signal::connection_t<wf::txn::new_transaction_signal> on_new_tx =
        [=, this] (wf::txn::new_transaction_signal *ev)
    {
        // For each transaction, we need to consider what happens with participating views
        for (const auto& obj : ev->tx->get_objects())
        {
            if (auto toplevel = std::dynamic_pointer_cast<wf::toplevel_t>(obj))
            {
                // First check whether the toplevel already has decoration
                // In that case, we should just set the correct margins
                if (auto deco = toplevel->get_data<wf::simple_decorator_t>())
                {
                    toplevel->pending().margins = deco->get_margins(toplevel->pending());
                    continue;
                }

                // Second case: the view is already mapped, or the transaction does not map it.
                // The view is not being decorated, so nothing to do here.
                if (toplevel->current().mapped || !toplevel->pending().mapped)
                {
                    continue;
                }

                // Third case: the transaction will map the toplevel.
                auto view = wf::find_view_for_toplevel(toplevel);
                wf::dassert(view != nullptr, "Mapping a toplevel means there must be a corresponding view!");
                if (should_decorate_view(view))
                {
                    adjust_new_decorations(view);
                }
            }
        }
    };

    wf::signal::connection_t<wf::view_decoration_state_updated_signal> on_decoration_state_changed =
        [=, this] (wf::view_decoration_state_updated_signal *ev)
    {
        update_view_decoration(ev->view);
    };

    // allows criteria containing maximized or floating check
    wf::signal::connection_t<wf::view_tiled_signal> on_view_tiled =
        [=, this] (wf::view_tiled_signal *ev)
    {
        update_view_decoration(ev->view);
    };

  public:
    void init() override
    {
        frame_for_everyone.start();
        wf::get_core().connect(&on_decoration_state_changed);
        wf::get_core().tx_manager->connect(&on_new_tx);
        wf::get_core().connect(&on_view_tiled);

        for (auto& view : wf::get_core().get_all_views())
        {
            update_view_decoration(view);
        }
    }

    void fini() override
    {
        frame_for_everyone.stop();
        for (auto view : wf::get_core().get_all_views())
        {
            if (auto toplevel = wf::toplevel_cast(view))
            {
                remove_decoration(toplevel);
                wf::get_core().tx_manager->schedule_object(toplevel->toplevel());
            }
        }
    }

    /**
     * Uses view_matcher_t to match whether the given view needs to be
     * ignored for decoration
     *
     * @param view The view to match
     * @return Whether the given view should be decorated?
     */
    bool ignore_decoration_of_view(wayfire_view view)
    {
        return ignore_views.matches(view);
    }

    /**
     * Uses view_matcher_t to match whether to force decorations onto the
     * given view
     *
     * @param view The view to match
     * @return Whether the given view should be decorated?
     */
    bool force_decoration_of_view(wayfire_view view)
    {
        return forced_views.matches(view);
    }

    bool should_decorate_view(wayfire_toplevel_view view)
    {
        return !ignore_decoration_of_view(view) &&
               (force_decoration_of_view(view) ||
                (view->should_be_decorated() && !frame_for_everyone.is_better_without(view)));
    }

    void adjust_new_decorations(wayfire_toplevel_view view)
    {
        auto toplevel = view->toplevel();

        toplevel->store_data(std::make_unique<wf::simple_decorator_t>(view));
        auto deco     = toplevel->get_data<wf::simple_decorator_t>();
        auto& pending = toplevel->pending();
        pending.margins = deco->get_margins(pending);

        if (!pending.fullscreen && !pending.tiled_edges)
        {
            pending.geometry = wf::expand_geometry_by_margins(pending.geometry, pending.margins);
            if (view->get_output())
            {
                pending.geometry = wf::clamp(pending.geometry, view->get_output()->workarea->get_workarea());
            }
        }
    }

    void remove_decoration(wayfire_toplevel_view view)
    {
        view->toplevel()->erase_data<wf::simple_decorator_t>();
        auto& pending = view->toplevel()->pending();
        if (!pending.fullscreen && !pending.tiled_edges)
        {
            pending.geometry = wf::shrink_geometry_by_margins(pending.geometry, pending.margins);
        }

        pending.margins = {0, 0, 0, 0};
    }

    bool is_toplevel_decorated(const std::shared_ptr<wf::toplevel_t>& toplevel)
    {
        return toplevel->has_data<wf::simple_decorator_t>();
    }

    void update_view_decoration(wayfire_view view)
    {
        if (auto toplevel = wf::toplevel_cast(view))
        {
            const bool wants_decoration = should_decorate_view(toplevel);
            if (wants_decoration != is_toplevel_decorated(toplevel->toplevel()))
            {
                if (wants_decoration)
                {
                    adjust_new_decorations(toplevel);
                } else
                {
                    remove_decoration(toplevel);
                }

                wf::get_core().tx_manager->schedule_object(toplevel->toplevel());
            }
        }
    }
};

DECLARE_WAYFIRE_PLUGIN(wayfire_decoration);
