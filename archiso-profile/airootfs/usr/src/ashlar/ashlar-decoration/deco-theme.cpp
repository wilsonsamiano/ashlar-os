#include "deco-theme.hpp"
#include <wayfire/core.hpp>
#include <wayfire/opengl.hpp>
#include <algorithm>
#include <array>
#include <cmath>

namespace wf
{
namespace decor
{
/** Create a new theme with the default parameters */
decoration_theme_t::decoration_theme_t()
{}

/** @return The available height for displaying the title */
int decoration_theme_t::get_title_height() const
{
    return title_height;
}

/** @return The available border for resizing */
int decoration_theme_t::get_border_size() const
{
    return border_size;
}

/** @return The available border for resizing */
void decoration_theme_t::set_buttons(button_type_t flags)
{
    button_flags = flags;
}

/**
 * Fill the given rectangle with the background color(s).
 *
 * @param fb The target framebuffer, must have been bound already
 * @param rectangle The rectangle to redraw.
 * @param scissor The GL scissor rectangle to use.
 * @param active Whether to use active or inactive colors
 */
void decoration_theme_t::render_background(const wf::scene::render_instruction_t& data,
    wf::geometry_t rectangle, bool active) const
{
    wf::color_t color = active ? active_color : inactive_color;
    const double edge = maximized ? 0 : border_size;
    auto rect = [&] (double x, double y, double width, double height, wf::color_t color)
    {
        // It wants the color multiplied by how solid it is.
        color.r *= color.a;
        color.g *= color.a;
        color.b *= color.a;
        data.pass->add_rect(color, data.target,
            wf::geometry_t{rectangle.x + x, rectangle.y + y, width, height}, data.damage);
    };
    const double width = rectangle.width, height = rectangle.height;
    rect(edge, 0, width - 2 * edge, height - edge, color);
    if (edge < 3)
    {
        return;
    }

    // The strip of glass around the window: clear, whatever the glass of the title bar is, with a line of light on both
    // sides. The desktop does not blur behind something this thin.
    // The same as "strip" and "rim" in theme.rs.
    auto light = [] (double alpha) { return wf::color_t{1, 1, 1, alpha}; };
    auto frame = [&] (double from, double size, wf::color_t color)
    {
        rect(from, 0, size, height - from, color);
        rect(width - from - size, 0, size, height - from, color);
        rect(from + size, height - from - size, width - 2 * (from + size), size, color);
    };
    const double part = active ? 1.0 : 0.5;
    frame(0, 1, light(0.62 * part));
    frame(1, edge - 2, light(0.02));
    frame(edge - 1, 1, light(0.36 * part));

    // Two opposite corners catch the light, and it fades along the strip: the same as LIGHT in theme.rs. The title bar covers
    // the upper corner, so there it is on the side only.
    const double step = 6, inner = edge - 2;
    for (double at = 6; at < std::min({120.0, width / 2, height / 2}); at += step)
    {
        const double beam = (at + step / 2) * M_SQRT1_2;
        const double bright = 0.80 * std::clamp(std::min(0.125 + (beam - 4) / 25, (84 - beam) / 50), 0.0, 1.0);
        rect(1, at, inner, step, light(bright * part));
        rect(width - 1 - inner, height - at - step, inner, step, light(bright * part));
        rect(width - at - step, height - 1 - inner, step, inner, light(bright * part));
    }
}

static void add_stops(cairo_pattern_t *pattern, std::initializer_list<std::array<double, 5>> stops)
{
    for (auto& [at, r, g, b, a] : stops)
    {
        cairo_pattern_add_color_stop_rgba(pattern, at, r, g, b, a);
    }
}

static void fill_and_free(cairo_t *cr, cairo_pattern_t *pattern)
{
    cairo_set_source(cr, pattern);
    cairo_paint(cr);
    cairo_pattern_destroy(pattern);
}

cairo_surface_t*decoration_theme_t::render_titlebar(int width, int height, double scale, bool active) const
{
    auto surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32,
        std::max(1, int(std::ceil(width * scale))), std::max(1, int(std::ceil(height * scale))));
    auto cr = cairo_create(surface);
    cairo_scale(cr, scale, scale);

    const double radius = maximized ? 0 : 8;
    cairo_new_path(cr);
    cairo_arc(cr, radius, radius, radius, M_PI, 1.5 * M_PI);
    cairo_arc(cr, width - radius, radius, radius, 1.5 * M_PI, 2 * M_PI);
    cairo_line_to(cr, width, height);
    cairo_line_to(cr, 0, height);
    cairo_close_path(cr);
    cairo_clip(cr);

    // The theme's own colour and the glossy upper half
    wf::color_t color = active ? active_color : inactive_color;
    cairo_set_source_rgba(cr, color.r, color.g, color.b, color.a);
    cairo_paint(cr);

    auto gloss = cairo_pattern_create_linear(0, 0, 0, height);
    add_stops(gloss, {
        {0.00, 1, 1, 1, 0.28}, {0.47, 1, 1, 1, 0.11}, {0.50, 0, 0, 0, 0.12}, {1.00, 1, 1, 1, 0.06}});
    fill_and_free(cr, gloss);

    cairo_set_line_width(cr, 1);
    cairo_set_source_rgba(cr, 1, 1, 1, active ? 0.62 : 0.30);
    cairo_move_to(cr, 0, 0.5);
    cairo_line_to(cr, width, 0.5);
    cairo_stroke(cr);
    if (!maximized)
    {
        // The line of light goes on down both sides, to the strip around the window.
        cairo_move_to(cr, 0.5, radius);
        cairo_line_to(cr, 0.5, height);
        cairo_move_to(cr, width - 0.5, radius);
        cairo_line_to(cr, width - 0.5, height);
        cairo_stroke(cr);
    }
    cairo_set_source_rgba(cr, 0.04, 0.11, 0.19, 0.40);
    cairo_move_to(cr, 0, height - 0.5);
    cairo_line_to(cr, width, height - 0.5);
    cairo_stroke(cr);
    cairo_destroy(cr);
    return surface;
}

/**
 * Render the given text on a cairo_surface_t with the given size.
 * The caller is responsible for freeing the memory afterwards.
 */
cairo_surface_t*decoration_theme_t::render_text(std::string text,
    int width, int height) const
{
    const auto format = CAIRO_FORMAT_ARGB32;
    auto surface = cairo_image_surface_create(format, width, height);

    if (height == 0)
    {
        return surface;
    }

    wf::color_t color = font_color;
    auto cr = cairo_create(surface);

    const float font_size = height * font_scale;

    PangoFontDescription *font_desc;
    PangoLayout *layout;

    font_desc = pango_font_description_from_string(((std::string)font).c_str());
    pango_font_description_set_absolute_size(font_desc, font_size * PANGO_SCALE);
    pango_font_description_set_weight(font_desc, PANGO_WEIGHT_BOLD);

    layout = pango_cairo_create_layout(cr);
    pango_layout_set_font_description(layout, font_desc);
    pango_layout_set_text(layout, text.c_str(), text.size());
    pango_layout_set_width(layout, std::max(1, width) * PANGO_SCALE);
    pango_layout_set_ellipsize(layout, PANGO_ELLIPSIZE_END);
    pango_layout_set_single_paragraph_mode(layout, true);
    pango_layout_set_alignment(layout, PANGO_ALIGN_CENTER);

    int text_height;
    pango_layout_get_pixel_size(layout, nullptr, &text_height);
    const double y = (height - text_height) / 2.0;
    cairo_set_source_rgba(cr, 0, 0, 0, 0.72);
    cairo_move_to(cr, 0, y + std::max(1.0, height / 30.0));
    pango_cairo_show_layout(cr, layout);
    cairo_set_source_rgba(cr, color.r, color.g, color.b, color.a);
    cairo_move_to(cr, 0, y);
    pango_cairo_show_layout(cr, layout);
    pango_font_description_free(font_desc);
    g_object_unref(layout);
    cairo_destroy(cr);

    return surface;
}

/** The same shapes as /usr/share/ashlar/icons/win-*.svg, on a 16x16 grid */
static void trace_symbol(cairo_t *cr, button_type_t button, bool maximized)
{
    auto polygon = [cr] (std::initializer_list<std::pair<double, double>> points)
    {
        cairo_new_sub_path(cr);
        for (auto& [x, y] : points)
        {
            cairo_line_to(cr, x, y);
        }

        cairo_close_path(cr);
    };

    if (button == BUTTON_MINIMIZE)
    {
        cairo_rectangle(cr, 2, 10, 12, 3.2);
    } else if (button == BUTTON_CLOSE)
    {
        polygon({{3.9, 1.4}, {8, 5.5}, {12.1, 1.4}, {14.6, 3.9}, {10.5, 8}, {14.6, 12.1},
            {12.1, 14.6}, {8, 10.5}, {3.9, 14.6}, {1.4, 12.1}, {5.5, 8}, {1.4, 3.9}});
    } else if (maximized)
    {
        polygon({{5, 1}, {15, 1}, {15, 11}, {12, 11}, {12, 15}, {1, 15}, {1, 5}, {5, 5}});
        polygon({{7, 4}, {7, 5}, {12, 5}, {12, 9}, {13, 9}, {13, 4}});
        cairo_rectangle(cr, 3.2, 8.2, 6.6, 4.6);
    } else
    {
        cairo_rectangle(cr, 2, 2, 12, 12);
        cairo_rectangle(cr, 4.4, 5.6, 7.2, 6);
    }
}

cairo_surface_t*decoration_theme_t::get_button_surface(button_type_t button,
    const button_state_t& state) const
{
    const double w = state.width, h = state.height, unit = state.border;
    cairo_surface_t *button_surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, w, h);
    auto cr = cairo_create(button_surface);

    if ((button == BUTTON_CLOSE) && !maximized)
    {
        const double radius = 8 * unit;
        cairo_move_to(cr, 0, 0);
        cairo_arc(cr, w - radius, radius, radius, 1.5 * M_PI, 2 * M_PI);
        cairo_line_to(cr, w, h);
        cairo_line_to(cr, 0, h);
        cairo_close_path(cr);
        cairo_clip(cr);
    }

    auto mix_c = [] (double a, double b, double t) { return std::clamp(a * (1.0 - t) + b * t, 0.0, 1.0); };
    wf::color_t ac = active_color;
    // Match ashlar-theme's exact HSL lightness/saturation stops so GTK & server-side buttons look identical
    double cmax = std::max({ac.r, ac.g, ac.b});
    double cmin = std::min({ac.r, ac.g, ac.b});
    double d = cmax - cmin;
    double l_in = 0.5 * (cmax + cmin);
    double h_deg = 0.0;
    double s_in = (d < 1e-6) ? 0.0 : (d / (1.0 - std::fabs(2.0 * l_in - 1.0)));
    if (d >= 1e-6)
    {
        if (cmax == ac.r)      h_deg = std::fmod((ac.g - ac.b) / d + 6.0, 6.0);
        else if (cmax == ac.g) h_deg = (ac.b - ac.r) / d + 2.0;
        else                   h_deg = (ac.r - ac.g) / d + 4.0;
    }
    auto hsl_rgb = [h_deg] (double l, double s) -> std::array<double, 3>
    {
        double c = (1.0 - std::fabs(2.0 * l - 1.0)) * std::clamp(s, 0.0, 1.0);
        double x = c * (1.0 - std::fabs(std::fmod(h_deg, 2.0) - 1.0));
        double m = l - 0.5 * c;
        double r = 0, g = 0, b = 0;
        if (h_deg < 1.0)      { r = c; g = x; }
        else if (h_deg < 2.0) { r = x; g = c; }
        else if (h_deg < 3.0) { g = c; b = x; }
        else if (h_deg < 4.0) { g = x; b = c; }
        else if (h_deg < 5.0) { r = x; b = c; }
        else                  { r = c; b = x; }
        return {std::clamp(r + m, 0.0, 1.0), std::clamp(g + m, 0.0, 1.0), std::clamp(b + m, 0.0, 1.0)};
    };
    double sat = std::min(s_in, 0.50); // the color is softened already, as in theme.rs
    auto s0 = hsl_rgb(0.60, sat * 0.85);
    auto s1 = hsl_rgb(0.475, sat);
    auto s2 = hsl_rgb(0.37, sat);
    auto s3 = hsl_rgb(0.42, sat);

    auto face = cairo_pattern_create_linear(0, 0, 0, h);
    if (button == BUTTON_CLOSE && state.hover_progress > 0.02)
    {
        // Cohesive theme glass at rest; smoothly glows ruby-crimson on hover
        double hv = std::clamp(state.hover_progress, 0.0, 1.0);
        add_stops(face, {
            {0.00, mix_c(s0[0], 1.00, hv), mix_c(s0[1], 0.81, hv), mix_c(s0[2], 0.78, hv), 1},
            {0.46, mix_c(s1[0], 0.94, hv), mix_c(s1[1], 0.41, hv), mix_c(s1[2], 0.36, hv), 1},
            {0.50, mix_c(s2[0], 0.75, hv), mix_c(s2[1], 0.10, hv), mix_c(s2[2], 0.08, hv), 1},
            {1.00, mix_c(s3[0], 0.90, hv), mix_c(s3[1], 0.24, hv), mix_c(s3[2], 0.18, hv), 1},
        });
    } else
    {
        add_stops(face, {
            {0.00, s0[0], s0[1], s0[2], 1},
            {0.46, s1[0], s1[1], s1[2], 1},
            {0.50, s2[0], s2[1], s2[2], 1},
            {1.00, s3[0], s3[1], s3[2], 1},
        });
    }

    fill_and_free(cr, face);
    if (!active)
    {
        cairo_set_source_rgba(cr, 0.42, 0.46, 0.51, 0.55);
        cairo_paint(cr);
    }

    // Brighter under the pointer, darker while pressed
    const double glow = state.hover_progress;
    cairo_set_source_rgba(cr, glow > 0, glow > 0, glow > 0, 0.28 * std::fabs(glow));
    cairo_paint(cr);

    cairo_set_source_rgba(cr, 0.04, 0.11, 0.19, 0.55);
    cairo_rectangle(cr, 0, 0, unit, h);
    cairo_fill(cr);
    cairo_set_source_rgba(cr, 0.78, 0.92, 1, 0.28);
    cairo_rectangle(cr, unit, 0, unit, h);
    cairo_fill(cr);
    cairo_set_source_rgba(cr, 1, 1, 1, 0.44);
    cairo_rectangle(cr, 0, 0, w, unit);
    cairo_fill(cr);

    // A bold white symbol with a dark outline, half the button wide
    const double size = std::round(h * 0.52);
    cairo_translate(cr, std::round((w - size) / 2), std::round((h - size) / 2));
    cairo_scale(cr, size / 16, size / 16);
    cairo_set_fill_rule(cr, CAIRO_FILL_RULE_EVEN_ODD);
    trace_symbol(cr, button, maximized);
    cairo_set_line_join(cr, CAIRO_LINE_JOIN_ROUND);
    cairo_set_line_width(cr, 1.6);
    cairo_set_source_rgba(cr, 0.02, 0.09, 0.17, 0.80);
    cairo_stroke_preserve(cr);
    cairo_set_source_rgba(cr, 1, 1, 1, 1);
    cairo_fill(cr);

    cairo_destroy(cr);
    return button_surface;
}
}
}
