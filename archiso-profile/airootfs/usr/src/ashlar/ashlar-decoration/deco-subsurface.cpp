#include "wayfire/geometry.hpp"
#include "wayfire/scene-input.hpp"
#include "wayfire/scene-operations.hpp"
#include "wayfire/scene-render.hpp"
#include "wayfire/scene.hpp"
#include "wayfire/signal-provider.hpp"
#include "wayfire/toplevel.hpp"
#include <memory>
#define GLM_FORCE_RADIANS
#include <glm/gtc/matrix_transform.hpp>

#include <linux/input-event-codes.h>

#include <wayfire/nonstd/wlroots.hpp>
extern "C"
{
#include <wlr/types/wlr_buffer.h>
#include <wlr/types/wlr_compositor.h>
#include <wlr/types/wlr_subcompositor.h>
#include <wlr/types/wlr_xdg_shell.h>
}
#include <wayfire/output.hpp>
#include <wayfire/opengl.hpp>
#include <wayfire/core.hpp>
#include <wayfire/view-transform.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/toplevel-view.hpp>
#include "deco-subsurface.hpp"
#include "deco-layout.hpp"
#include "deco-theme.hpp"
#include <wayfire/window-manager.hpp>
#include <wayfire/txn/transaction-manager.hpp>

#include <wayfire/plugins/common/cairo-util.hpp>

#include <cairo.h>

/**
 * Websites installed as apps in Brave or Chromium. They always draw a bar, also with the system's title bar, and its
 * menu is nowhere else. So it takes the place of the frame's title bar, and only the corner with the frame's buttons is
 * seen, instead of theirs.
 *
 * Each has a name of its own: brave-<32 letters from a to p>-Default, or with "Profile 1" at the end. A website that is
 * only opened in its own window, as the YouTube tile does, is brave-www.youtube.com__-Default. It has no such bar.
 */
static bool is_web_app(const std::string& app_id)
{
    const auto start = app_id.find('-') + 1;
    const bool browser = app_id.starts_with("brave-") || app_id.starts_with("chrome-");
    return browser && (app_id.find_first_not_of("abcdefghijklmnop", start) == start + 32) && (app_id[start + 32] == '-');
}

class simple_decoration_node_t : public wf::scene::node_t, public wf::pointer_interaction_t,
    public wf::touch_interaction_t
{
    std::weak_ptr<wf::toplevel_view_interface_t> _view;
    wf::signal::connection_t<wf::view_title_changed_signal> title_set =
        [=, this] (wf::view_title_changed_signal *ev)
    {
        if (auto view = _view.lock())
        {
            view->damage();
        }
    };

    void update_title(int width, int height, double scale)
    {
        if (auto view = _view.lock())
        {
            wf::dimensions_t target_size = {
                static_cast<int32_t>(width * scale),
                static_cast<int32_t>(height * scale)
            };

            if ((title_texture.tex.get_size() != target_size) ||
                (title_texture.current_text != view->get_title()))
            {
                auto surface = theme.render_text(view->get_title(), target_size.width, target_size.height);
                title_texture.tex = wf::owned_texture_t{surface};
                cairo_surface_destroy(surface);
                title_texture.current_text = view->get_title();
            }
        }
    }

    struct
    {
        wf::owned_texture_t tex;
        std::string current_text = "";
    } title_texture;

    struct
    {
        wf::owned_texture_t tex;
        int width    = 0;
        double scale = 0;
        bool active  = false;
        bool maximized = false;
        wf::color_t color{0, 0, 0, 0};
    } bar_texture;

    /** The glass strip behind the title. It is only drawn again when something about it changed. */
    void update_bar(int width, double scale)
    {
        auto& bar = bar_texture;
        wf::color_t want_color = theme.active ? theme.get_active_color() : theme.get_inactive_color();
        if ((bar.width != width) || (bar.scale != scale) || (bar.active != theme.active) ||
            (bar.maximized != theme.maximized) || (bar.color != want_color) || !bar.tex.get_texture())
        {
            auto surface = theme.render_titlebar(width, current_titlebar, scale, theme.active);
            bar.tex = wf::owned_texture_t{surface};
            cairo_surface_destroy(surface);
            bar.width     = width;
            bar.scale     = scale;
            bar.active    = theme.active;
            bar.maximized = theme.maximized;
            bar.color     = want_color;
        }
    }

  public:
    wf::decor::decoration_theme_t theme;
    wf::decor::decoration_layout_t layout;
    wf::regionf_t cached_region;

    wf::dimensions_t size;

    int current_thickness;
    int current_titlebar;
    /** How much of it is above the app: all of it, or only the edge when the app's own bar takes its place */
    int current_top;
    bool app_has_bar = false;

    /** The corner that button_cover_node_t kept the app from drawing. What is behind the app is still drawn there. */
    wf::regionf_t left_out;

    simple_decoration_node_t(wayfire_toplevel_view view) :
        node_t(false),
        theme{},
        layout{theme, [=, this] (wf::geometry_t box)
        {
            wf::scene::damage_node(shared_from_this(), box + get_offset());
        }}
    {
        this->_view = view->weak_from_this();
        view->connect(&title_set);
        if (view->parent)
        {
            theme.set_buttons(wf::decor::button_type_t(wf::decor::BUTTON_TOGGLE_MAXIMIZE |
                wf::decor::BUTTON_CLOSE));
        } else
        {
            theme.set_buttons(wf::decor::button_type_t(wf::decor::BUTTON_MINIMIZE |
                wf::decor::BUTTON_TOGGLE_MAXIMIZE | wf::decor::BUTTON_CLOSE));
        }

        app_has_bar = !view->parent && is_web_app(view->get_app_id());
        // make sure to hide frame if the view is fullscreen
        update_decoration_size();
    }

    /** Some apps keep an invisible edge around their window, which they grab to resize it. The frame goes inside. */
    wf::pointf_t get_client_inset()
    {
        auto view     = _view.lock();
        auto surface  = view ? view->get_wlr_surface() : nullptr;
        auto toplevel = surface ? wlr_xdg_toplevel_try_from_wlr_surface(surface) : nullptr;
        if (!toplevel)
        {
            return {0, 0};
        }

        return {(double)toplevel->base->geometry.x, (double)toplevel->base->geometry.y};
    }

    wf::pointf_t get_offset()
    {
        return get_client_inset() + wf::pointf_t{(double)-current_thickness, (double)-current_top};
    }

    void render(const wf::scene::render_instruction_t& data)
    {
        auto origin = get_offset();
        // A new window is empty at first, and lower than the title bar if the bar is not above the app.
        if ((current_titlebar <= 0) || (size.width <= 0) || (size.height <= current_titlebar))
        {
            return;
        }

        /* The frame below the title bar */
        wf::geometry_t frame{origin.x, origin.y + current_titlebar,
            (double)size.width, (double)(size.height - current_titlebar)};
        theme.render_background(data, frame, theme.active);

        /* The glass title bar */
        update_bar(size.width, data.target.scale);
        data.pass->add_texture(bar_texture.tex.get_texture(), data.target,
            wf::geometry_t{origin.x, origin.y, (double)size.width, (double)current_titlebar}, data.damage);

        /* Draw title & buttons */
        auto renderables = layout.get_renderable_areas();
        for (auto item : renderables)
        {
            if (item->get_type() == wf::decor::DECORATION_AREA_TITLE)
            {
                if (app_has_bar)
                {
                    continue;
                }

                wf::geometry_t title_geometry = item->get_geometry() + origin;
                update_title(title_geometry.width, title_geometry.height, data.target.scale);
                if (title_texture.tex.get_texture() != NULL)
                {
                    data.pass->add_texture(title_texture.tex.get_texture(), data.target,
                        title_geometry, data.damage);
                }
            } else // button
            {
                item->as_button().render(data, item->get_geometry() + origin);
            }
        }
    }

    std::optional<wf::scene::input_node_t> find_node_at(const wf::pointf_t& at) override
    {
        if (auto view = _view.lock())
        {
            wf::pointf_t local = at - get_offset();
            if (cached_region.contains_pointf(local) && view->is_mapped())
            {
                return wf::scene::input_node_t{
                    .node = this,
                    .local_coords = local,
                };
            }
        }

        return {};
    }

    pointer_interaction_t& pointer_interaction() override
    {
        return *this;
    }

    touch_interaction_t& touch_interaction() override
    {
        return *this;
    }

    class decoration_render_instance_t : public wf::scene::render_instance_t
    {
        std::shared_ptr<simple_decoration_node_t> self;
        wf::scene::damage_callback push_damage;

        wf::signal::connection_t<wf::scene::node_damage_signal> on_surface_damage =
            [=, this] (wf::scene::node_damage_signal *data)
        {
            push_damage(data->region);
        };

      public:
        decoration_render_instance_t(simple_decoration_node_t *self, wf::scene::damage_callback push_damage)
        {
            this->self = std::dynamic_pointer_cast<simple_decoration_node_t>(self->shared_from_this());
            this->push_damage = push_damage;
            self->connect(&on_surface_damage);
        }

        void schedule_instructions(std::vector<wf::scene::render_instruction_t>& instructions,
            const wf::render_target_t& target, wf::regionf_t& damage) override
        {
            damage |= self->left_out;
            self->left_out.clear();
            auto our_region = self->get_bounding_box();
            wf::regionf_t our_damage = damage & our_region;
            if (!our_damage.empty())
            {
                instructions.push_back(wf::scene::render_instruction_t{
                    .instance = this,
                    .target   = target,
                    .damage   = std::move(our_damage),
                });
            }
        }

        void render(const wf::scene::render_instruction_t& data) override
        {
            self->render(data);
        }
    };

    void gen_render_instances(std::vector<wf::scene::render_instance_uptr>& instances,
        wf::scene::damage_callback push_damage, wf::output_t *output = nullptr) override
    {
        instances.push_back(std::make_unique<decoration_render_instance_t>(this, push_damage));
    }

    wf::geometry_t get_bounding_box() override
    {
        return wf::construct_box(get_offset(), size);
    }

    /* wf::compositor_surface_t implementation */
    void handle_pointer_enter(wf::pointf_t point) override
    {
        point -= get_offset();
        layout.handle_motion(point.x, point.y);
    }

    void handle_pointer_leave() override
    {
        layout.handle_focus_lost();
    }

    void handle_pointer_motion(wf::pointf_t to, uint32_t) override
    {
        to -= get_offset();
        handle_action(layout.handle_motion(to.x, to.y));
    }

    void handle_pointer_button(const wlr_pointer_button_event& ev) override
    {
        handle_action(layout.handle_press_event(ev.state == WL_POINTER_BUTTON_STATE_PRESSED, ev.button));
    }

    void toogle_maximize_all_edges(std::shared_ptr<wf::toplevel_view_interface_t> view,
        uint32_t edges_to_switch)
    {
        uint32_t current_edges = view->pending_tiled_edges();
        if ((current_edges & edges_to_switch) == edges_to_switch)
        {
            return wf::get_core().default_wm->tile_request(view, 0);
        } else
        {
            return wf::get_core().default_wm->tile_request(view, edges_to_switch);
        }
    }

    void toogle_maximize_edges(std::shared_ptr<wf::toplevel_view_interface_t> view, uint32_t edges_to_switch)
    {
        uint32_t current_edges = view->pending_tiled_edges();
        if (current_edges & edges_to_switch)
        {
            return wf::get_core().default_wm->tile_request(view, current_edges & ~edges_to_switch);
        } else
        {
            return wf::get_core().default_wm->tile_request(view, current_edges | edges_to_switch);
        }
    }

    void handle_action(wf::decor::decoration_layout_t::action_response_t action)
    {
        if (auto view = _view.lock())
        {
            switch (action.action)
            {
              case wf::decor::DECORATION_ACTION_MOVE:
                return wf::get_core().default_wm->move_request(view);

              case wf::decor::DECORATION_ACTION_RESIZE:
                return wf::get_core().default_wm->resize_request(view, action.edges);

              case wf::decor::DECORATION_ACTION_CLOSE:
                return view->close();

              case wf::decor::DECORATION_ACTION_TOGGLE_MAXIMIZE:
                return toogle_maximize_all_edges(view, wf::TILED_EDGES_ALL);

              case wf::decor::DECORATION_ACTION_TOGGLE_MAXIMIZE_VERTICAL:
                return toogle_maximize_edges(view, WLR_EDGE_TOP | WLR_EDGE_BOTTOM);

              case wf::decor::DECORATION_ACTION_TOGGLE_MAXIMIZE_HORIZONTAL:
                return toogle_maximize_edges(view, WLR_EDGE_LEFT | WLR_EDGE_RIGHT);

              case wf::decor::DECORATION_ACTION_MINIMIZE:
                return wf::get_core().default_wm->minimize_request(view, true);
                break;

              default:
                break;
            }
        }
    }

    void handle_touch_down(uint32_t time_ms, int finger_id, wf::pointf_t position) override
    {
        handle_touch_motion(time_ms, finger_id, position);
        handle_action(layout.handle_press_event());
    }

    void handle_touch_up(uint32_t time_ms, int finger_id, wf::pointf_t lift_off_position) override
    {
        handle_action(layout.handle_press_event(false));
        layout.handle_focus_lost();
    }

    void handle_touch_motion(uint32_t time_ms, int finger_id, wf::pointf_t position) override
    {
        position -= get_offset();
        handle_action(layout.handle_motion(position.x, position.y));
    }

    void update_active()
    {
        if (auto view = _view.lock())
        {
            theme.active = view->activated;
            layout.redraw_buttons();
        }
    }

    void resize(wf::dimensions_t dims)
    {
        if (auto view = _view.lock())
        {
            view->damage();
            theme.active    = view->activated;
            theme.maximized = view->toplevel()->current().tiled_edges == wf::TILED_EDGES_ALL;
            size = dims;
            layout.resize(size.width, size.height);
            if (!view->toplevel()->current().fullscreen)
            {
                update_region();
            }

            view->damage();
        }
    }

    /** Where the frame takes touches. The app moves the window by its own bar. */
    void update_region()
    {
        cached_region = layout.calculate_region();
        if (app_has_bar)
        {
            for (auto area : layout.get_renderable_areas())
            {
                // A new window has no size yet, and the title less than none.
                auto title = area->get_geometry();
                if ((area->get_type() == wf::decor::DECORATION_AREA_TITLE) && (title.width > 0) && (title.height > 0))
                {
                    cached_region ^= title;
                }
            }
        }
    }

    void update_decoration_size()
    {
        bool fullscreen = _view.lock()->toplevel()->current().fullscreen;
        if (fullscreen)
        {
            current_thickness = 0;
            current_titlebar  = 0;
            current_top = 0;
            this->cached_region.clear();
        } else
        {
            current_thickness = theme.get_border_size();
            current_titlebar  =
                theme.get_title_height() + theme.get_border_size();
            current_top = app_has_bar ? current_thickness : current_titlebar;
            update_region();
        }
    }
};

/**
 * The frame is drawn behind the app, but gets touches first: the invisible edge of some apps lies over the
 * lower part of the title bar and would take them.
 */
class decoration_input_node_t : public wf::scene::node_t
{
    std::weak_ptr<simple_decoration_node_t> deco;

  public:
    decoration_input_node_t(std::shared_ptr<simple_decoration_node_t> deco) : node_t(false), deco(deco)
    {}

    std::optional<wf::scene::input_node_t> find_node_at(const wf::pointf_t& at) override
    {
        auto frame = deco.lock();
        return frame ? frame->find_node_at(at) : std::nullopt;
    }
};

/**
 * Apps that always draw window buttons of their own in the top right corner and have no setting to leave them
 * out. The width and height of that corner are in the app's own units, measured from its top right.
 */
struct own_buttons_t
{
    const char *app_id;
    double width, height;
};

static const own_buttons_t apps_with_own_buttons[] = {
    {"ai.storyteller.artcraft-launcher", 140, 62}, // three buttons of 46 and a line, in a header 62 high
    {"com.discordapp.Discord", 108, 32},
    {"org.telegram.desktop", 108, 23},
    {"Standard Notes", 108, 34},
    {"marktext", 138, 32},
    {"Notesnook", 114, 36},
    {"itch", 115, 40},
    {"com.mattermost.Desktop", 116, 39},
    {"beekeeper-studio", 114, 35},
    {"CherryStudio", 114, 41},
    {"dev.edfloreshz.WritingTools", 126, 46},
    {"rocket-chat", 138, 39},
    {"podman-desktop", 102, 36},
    {"Logseq", 144, 47},
    {"trilium", 112, 38},
    {"org.spotube.spotube", 120, 44},
    {"ai.storyteller.craft-anything", 140, 40}, // the same buttons, in a header 40 high
    {"antigravity-app", 100, 41},
    {"grok-bot", 140, 52},
};

static const own_buttons_t *find_own_buttons(const std::string& app_id)
{
    for (auto& buttons : apps_with_own_buttons)
    {
        if (app_id == buttons.app_id)
        {
            return &buttons;
        }
    }

    return nullptr;
}

/**
 * Covers those buttons, as the frame has them already. The app's own background from just beside them is
 * stretched over the corner, so that it fits whatever colors the app uses, and touches there do nothing.
 * The app itself is not drawn in that corner, or its buttons would shine through a bar made of glass.
 */
class button_cover_node_t : public wf::scene::node_t, public wf::pointer_interaction_t,
    public wf::touch_interaction_t
{
    std::weak_ptr<wf::toplevel_view_interface_t> _view;
    std::weak_ptr<simple_decoration_node_t> deco;
    const own_buttons_t buttons;
    /** The frame's own buttons are behind this corner, and are to be seen there. */
    const bool is_window;
    static constexpr double OVERHANG = 60;

    wlr_surface *get_surface()
    {
        auto view = _view.lock();
        // Full screen there is no frame, so the app's own buttons are the only ones
        if (!view || !view->is_mapped() || view->toplevel()->current().fullscreen)
        {
            return nullptr;
        }

        auto surface = view->get_wlr_surface();
        return surface && surface->buffer && (surface->current.width > 2 * buttons.width) &&
               (surface->current.transform == WL_OUTPUT_TRANSFORM_NORMAL) ? surface : nullptr;
    }

  public:
    button_cover_node_t(wayfire_toplevel_view view, std::shared_ptr<simple_decoration_node_t> deco,
        const own_buttons_t& buttons, bool is_window = false) :
        node_t(false), _view(view->weak_from_this()), deco(deco), buttons(buttons), is_window(is_window)
    {}

    /** This is in front of the app and the frame is right behind it, so between the two only the app is left out. */
    void leave_out(const wf::regionf_t& corner, wf::regionf_t& damage)
    {
        if (auto frame = deco.lock())
        {
            frame->left_out = corner;
            damage ^= corner;
        }
    }

    wf::geometry_t get_bounding_box() override
    {
        auto surface = get_surface();
        if (!surface)
        {
            return {0, 0, 0, 0};
        }

        // An X11 app's window is all of its surface
        auto toplevel = wlr_xdg_toplevel_try_from_wlr_surface(surface);
        const wlr_box window = toplevel ? toplevel->base->geometry :
            wlr_box{0, 0, surface->current.width, surface->current.height};
        return {window.x + window.width - buttons.width, (double)window.y, buttons.width, buttons.height};
    }

    std::optional<wf::scene::input_node_t> find_node_at(const wf::pointf_t& at) override
    {
        auto box = get_bounding_box();
        if (is_window || (at.x < box.x) || (at.y < box.y) || (at.x >= box.x + box.width) || (at.y >= box.y + box.height))
        {
            return {};
        }

        return wf::scene::input_node_t{.node = this, .local_coords = at};
    }

    pointer_interaction_t& pointer_interaction() override
    {
        return *this;
    }

    touch_interaction_t& touch_interaction() override
    {
        return *this;
    }

    void render(const wf::scene::render_instruction_t& data)
    {
        auto surface = get_surface();
        if (!surface)
        {
            return;
        }

        const auto box = get_bounding_box();
        // Some apps draw everything on a layer above an empty window (Flutter, for one)
        double x = box.x - 2, y = box.y;
        auto window = surface;
        wlr_subsurface *layer;
        wl_list_for_each(layer, &window->current.subsurfaces_above, current.link)
        {
            auto s = layer->surface;
            const double lx = box.x - 2 - layer->current.x, ly = box.y - layer->current.y;
            if (s->mapped && s->buffer && (s->current.transform == WL_OUTPUT_TRANSFORM_NORMAL) && (lx >= 0) &&
                (ly >= 0) && (lx + 1 <= s->current.width) && (ly + box.height <= s->current.height))
            {
                surface = s;
                x = lx;
                y = ly;
            }
        }

        auto texture = wlr_surface_get_texture(surface);
        if (!texture)
        {
            return;
        }

        wlr_fbox source;
        wlr_surface_get_buffer_source_box(surface, &source);
        const double sx = source.width / surface->current.width;
        const double sy = source.height / surface->current.height;

        auto strip = wf::texture_t::from_buffer(&surface->buffer->base, texture);
        strip->set_source_box(wlr_fbox{source.x + x * sx, source.y + y * sy, sx, box.height * sy});
        data.pass->add_texture(strip, data.target, box, data.damage);
    }

    class cover_render_instance_t : public wf::scene::render_instance_t
    {
        std::shared_ptr<button_cover_node_t> self;

      public:
        cover_render_instance_t(button_cover_node_t *self) :
            self(std::dynamic_pointer_cast<button_cover_node_t>(self->shared_from_this()))
        {}

        void schedule_instructions(std::vector<wf::scene::render_instruction_t>& instructions,
            const wf::render_target_t& target, wf::regionf_t& damage) override
        {
            auto corner = self->get_bounding_box();
            wf::regionf_t our_damage = damage & corner;
            // In a narrow window, Brave's bar is wider than the window and sticks out past the frame.
            corner.width += corner.width > 0 ? OVERHANG : 0;
            self->leave_out(damage & corner, damage);
            if (!our_damage.empty() && !self->is_window)
            {
                instructions.push_back(wf::scene::render_instruction_t{
                    .instance = this,
                    .target   = target,
                    .damage   = std::move(our_damage),
                });
            }
        }

        void render(const wf::scene::render_instruction_t& data) override
        {
            self->render(data);
        }
    };

    void gen_render_instances(std::vector<wf::scene::render_instance_uptr>& instances,
        wf::scene::damage_callback, wf::output_t* = nullptr) override
    {
        instances.push_back(std::make_unique<cover_render_instance_t>(this));
    }
};

wf::simple_decorator_t::simple_decorator_t(wayfire_toplevel_view view)
{
    this->view = view;
    deco = std::make_shared<simple_decoration_node_t>(view);
    deco->resize(wf::dimensions(view->get_pending_geometry()));
    wf::scene::add_back(view->get_surface_root_node(), deco);
    deco_input = std::make_shared<decoration_input_node_t>(deco);
    wf::scene::add_front(view->get_surface_root_node(), deco_input);

    // Some apps say who they are only after they got their frame
    on_app_id_changed = [this] (wf::view_app_id_changed_signal *ev)
    {
        if (ev->view == this->view)
        {
            cover_own_buttons();
        }
    };
    wf::get_core().connect(&on_app_id_changed);
    cover_own_buttons();

    view->connect(&on_view_activated);
    view->connect(&on_view_geometry_changed);
    view->connect(&on_view_fullscreen);

    on_view_activated = [this] (auto)
    {
        deco->update_active();
        wf::scene::damage_node(deco, deco->get_bounding_box());
    };

    on_view_geometry_changed = [this] (auto)
    {
        deco->resize(wf::dimensions(this->view->get_geometry()));
    };

    on_view_fullscreen = [this] (auto)
    {
        deco->update_decoration_size();
        if (!this->view->toplevel()->current().fullscreen)
        {
            deco->resize(wf::dimensions(this->view->get_geometry()));
        }
    };
}

void wf::simple_decorator_t::cover_own_buttons()
{
    if (!view->parent && !cover && is_web_app(view->get_app_id()))
    {
        // The frame's buttons are squares as high as the title bar, and reach over the edge on the right.
        const double height = deco->theme.get_title_height();
        const double edge   = deco->theme.get_border_size();
        cover = std::make_shared<button_cover_node_t>(view, deco, own_buttons_t{"", 3 * (height + edge) - edge, height}, true);
        wf::scene::add_front(view->get_surface_root_node(), cover);
        if (!deco->app_has_bar)
        {
            // It got a whole title bar before it said who it is.
            deco->app_has_bar = true;
            deco->update_decoration_size();
            wf::get_core().tx_manager->schedule_object(view->toplevel());
        }

        return;
    }

    auto buttons = find_own_buttons(view->get_app_id());
    if (buttons && !cover && !view->parent)
    {
        cover = std::make_shared<button_cover_node_t>(view, deco, *buttons);
        wf::scene::add_front(view->get_surface_root_node(), cover);
    }
}

wf::simple_decorator_t::~simple_decorator_t()
{
    if (cover)
    {
        wf::scene::remove_child(cover);
    }

    wf::scene::remove_child(deco_input);
    wf::scene::remove_child(deco);
}

wf::decoration_margins_t wf::simple_decorator_t::get_margins(const wf::toplevel_state_t& state)
{
    if (state.fullscreen)
    {
        return {0, 0, 0, 0};
    }

    const int thickness = deco->theme.get_border_size();
    const int titlebar  = deco->theme.get_title_height() + deco->theme.get_border_size();
    return wf::decoration_margins_t{
        .left   = (double)thickness,
        .right  = (double)thickness,
        .bottom = (double)thickness,
        .top    = (double)(deco->app_has_bar ? thickness : titlebar),
    };
}
