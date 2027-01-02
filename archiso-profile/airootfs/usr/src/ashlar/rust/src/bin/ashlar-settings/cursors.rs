//! The Cursor page in Settings: live preview stage, cursor styles & system themes, sizes,
//! theme-matching & custom colors, and matching Wayfire GPU animations.

use crate::app::{self, Pick, button, group, line, line_above, line_with, note, on_click, switch, text, title};
use crate::gtk::{self, Fit, Object, Style, app as window};
use crate::pages::{page as settings_page, when_moved};
use ashlar_native::cursor::{
    self, ANIMATIONS, COLOR_MODES, COLOR_PRESETS, CursorConfig, MAX_SIZE, MIN_SIZE, SIZE_PRESETS, SPEEDS, STYLES, Shape,
};
use ashlar_native::json::object;
use ashlar_native::settings;
use ashlar_native::wayfire::Wayfire;
use std::cell::{Cell, RefCell};
use std::f64::consts::{PI, TAU};
use std::process::Command;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Coalesces rapid changes (e.g. dragging size/intensity sliders) so only the newest builds & applies.
static CURSOR_SEQ: AtomicU64 = AtomicU64::new(0);
static CURSOR_APPLY: Mutex<()> = Mutex::new(());

fn apply_cursor_async(status: &Object) {
    let seq = CURSOR_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let status = status.clone();
    gtk::in_background(
        move || {
            let _guard = CURSOR_APPLY.lock();
            if CURSOR_SEQ.load(Ordering::SeqCst) != seq {
                return None;
            }
            let ok = Command::new("/usr/local/bin/ashlar-theme")
                .arg("cursor")
                .status()
                .is_ok_and(|s| s.success());
            Some(ok)
        },
        move |done| {
            if CURSOR_SEQ.load(Ordering::SeqCst) == seq
                && let Some(ok) = done
            {
                status.set_text(if ok { "" } else { "Could not apply cursor changes." });
                status.show(!ok);
            }
        },
    );
}

fn ping_compositor(kind: &'static str) {
    std::thread::spawn(move || {
        let mut wf = Wayfire::default();
        let _ = wf.call("ashlar/cursor-ping", object([("kind", kind.into())]));
    });
}

fn cursor_texture(shape: Shape, style: &str, pal: &cursor::Palette, size: u32, phase: f64) -> Option<Object> {
    let render_style = if style.starts_with("system:") { "classic" } else { style };
    let (w, h, rgba) = cursor::render_preview_rgba(shape, render_style, pal, size, phase);
    gtk::texture_from_pixels(w, h, &rgba)
}

/// Interactive preview shapes shown in the live cursor showcase
const PREVIEW_SHAPES: [(&str, &str, Shape); 6] = [
    ("Arrow", "default", Shape::Default),
    ("Link", "pointer", Shape::Pointer),
    ("Text", "text", Shape::Text),
    ("Busy", "wait", Shape::Wait),
    ("Resize", "ew-resize", Shape::EwResize),
    ("Cross", "crosshair", Shape::Crosshair),
];

/// Draws the animated live cursor effect demonstration inside the preview stage
fn draw_stage(
    pen: &window::Pen,
    width: f64,
    height: f64,
    config: &CursorConfig,
    pal: &cursor::Palette,
    phase: f64,
    pulse_phase: f64,
    locate_phase: f64,
) {
    let half = width * 0.5;
    // Dual light & dark preview backdrop so legibility is obvious in both Day & Night environments
    pen.color([0.92, 0.95, 0.99, 0.82]);
    pen.rectangle(0.0, 0.0, half, height);
    pen.color([0.09, 0.13, 0.19, 0.88]);
    pen.rectangle(half, 0.0, width - half, height);

    // Subtle crisp center divider
    pen.color([0.5, 0.6, 0.75, 0.25]);
    pen.rectangle(half - 0.5, 0.0, 1.0, height);

    // Subtle light/dark captions
    pen.letters(10.5);
    pen.color([0.16, 0.22, 0.30, 0.55]);
    pen.text("Light surface", 12.0, 18.0, 0.0);
    pen.color([0.85, 0.91, 0.98, 0.55]);
    pen.text("Dark surface", width - 12.0, 18.0, 1.0);

    let anim = config.effective_animation();
    let intens = (f64::from(config.intensity) / 100.0).clamp(0.2, 1.0);
    let [gr, gg, gb] = pal.glow;
    let [hr, hg, hb] = pal.highlight;
    let scale = (f64::from(config.size) / 24.0).clamp(0.75, 1.9);

    // Draw the matching animation demo centered on both halves
    for &cx in &[half * 0.5, half + half * 0.5] {
        let cy = height * 0.54;
        if anim != "none" {
            // 1. Ambient motion trail / halo preview
            if config.trail_effect {
                match anim {
                    "aurora" => {
                        for step in 0..8 {
                            let back = f64::from(step) / 8.0;
                            let ang = (phase - back * 0.22) * TAU;
                            let tx = cx + ang.cos() * 24.0 * scale.min(1.4);
                            let ty = cy + (ang * 2.0).sin() * 9.0;
                            let fade = (1.0 - back) * (1.0 - back) * 0.42 * intens;
                            pen.color([gr, gg, gb, fade]);
                            pen.dot(tx, ty, (8.0 - back * 5.0) * scale.min(1.4));
                        }
                    }
                    "halo_pulse" => {
                        let breathe = 1.0 + 0.12 * (phase * TAU).sin();
                        pen.color([gr, gg, gb, 0.22 * intens]);
                        pen.dot(cx, cy, 22.0 * scale.min(1.45) * breathe);
                        pen.color([hr, hg, hb, 0.35 * intens]);
                        draw_ring(pen, cx, cy, 18.0 * scale.min(1.45) * breathe, 1.8);
                    }
                    "crystal_spark" => {
                        for k in 0..4 {
                            let ang = phase * TAU + f64::from(k) * (PI * 0.5);
                            let dist = 16.0 + 6.0 * (phase * TAU + f64::from(k)).sin().abs();
                            let sx = cx + ang.cos() * dist;
                            let sy = cy + ang.sin() * dist;
                            pen.color([hr, hg, hb, 0.58 * intens]);
                            draw_diamond(pen, sx, sy, 3.8, ang);
                        }
                    }
                    "soft_bloom" => {
                        for step in 0..4 {
                            let t = (phase + f64::from(step) * 0.25).fract();
                            let ang = t * TAU;
                            let sx = cx + ang.cos() * 18.0;
                            let sy = cy + ang.sin() * 10.0;
                            pen.color([gr, gg, gb, (1.0 - t) * 0.30 * intens]);
                            pen.dot(sx, sy, 4.0 + t * 5.0);
                        }
                    }
                    "glass_ripple" => {
                        let ang = phase * TAU;
                        for step in 0..4 {
                            let back = f64::from(step) * 0.12;
                            let a = ang - back;
                            let sx = cx + a.cos() * 20.0;
                            let sy = cy + a.sin() * 9.0;
                            pen.color([gr, gg, gb, (0.28 - back * 0.5).max(0.0) * intens]);
                            pen.dot(sx, sy, 4.5 - f64::from(step) * 0.8);
                        }
                    }
                    _ => {}
                }
            }

            // 2. Click ripple / crystal burst preview
            if config.click_effect {
                let t = pulse_phase;
                let e = 1.0 - (1.0 - t).powi(3);
                let fade = (1.0 - t).powf(1.35) * intens;
                let max_r = (26.0 * scale).clamp(22.0, 44.0);
                match anim {
                    "crystal_spark" => {
                        let r = 8.0 + max_r * e;
                        pen.color([gr, gg, gb, fade * 0.65]);
                        draw_ring(pen, cx, cy, r * 0.82, 1.8);
                        for k in 0..4 {
                            let a = PI * 0.25 + f64::from(k) * PI * 0.5 + t * 0.4;
                            pen.color([hr, hg, hb, fade * 0.92]);
                            draw_diamond(pen, cx + a.cos() * r, cy + a.sin() * r, 5.2 - t * 2.0, a);
                        }
                    }
                    "soft_bloom" => {
                        let r = 10.0 + max_r * e;
                        pen.color([gr, gg, gb, fade * 0.26]);
                        pen.dot(cx, cy, r);
                        pen.color([hr, hg, hb, fade * 0.55]);
                        draw_ring(pen, cx, cy, r, 2.4);
                    }
                    "crisp_ring" => {
                        let r = 8.0 + max_r * 0.85 * e;
                        pen.color([gr, gg, gb, fade * 0.85]);
                        draw_ring(pen, cx, cy, r, 1.6);
                    }
                    "aurora" => {
                        let r = 10.0 + max_r * e;
                        pen.color([gr, gg, gb, fade * 0.34]);
                        pen.dot(cx, cy, r * 0.72);
                        pen.color([hr, hg, hb, fade * 0.78]);
                        draw_ring(pen, cx, cy, r, 2.2);
                    }
                    _ => {
                        let r = 9.0 + max_r * e;
                        pen.color([gr, gg, gb, fade * 0.82]);
                        draw_ring(pen, cx, cy, r, 2.4);
                        pen.color([hr, hg, hb, fade * 0.55]);
                        draw_ring(pen, cx, cy, r - 2.0, 1.1);
                    }
                }
            }
        }

        // 3. Shake-to-Locate ring preview when triggered
        if locate_phase > 0.01 && config.shake_locate {
            let env = (locate_phase * PI).sin();
            let r = 24.0 + 18.0 * env;
            pen.color([gr, gg, gb, env * 0.25]);
            pen.dot(cx, cy, r);
            pen.color([hr, hg, hb, env * 0.88]);
            draw_ring(pen, cx, cy, r, 2.6);
            for k in 0..4 {
                let a = f64::from(k) * PI * 0.5;
                let p0 = (cx + a.cos() * (r - 5.0), cy + a.sin() * (r - 5.0));
                let p1 = (cx + a.cos() * (r + 5.0), cy + a.sin() * (r + 5.0));
                pen.line(&[p0, p1], 2.0);
            }
        }
    }
}

fn draw_ring(pen: &window::Pen, cx: f64, cy: f64, radius: f64, width: f64) {
    const SEGMENTS: usize = 32;
    let mut pts = Vec::with_capacity(SEGMENTS + 1);
    for i in 0..=SEGMENTS {
        let a = (i as f64 / SEGMENTS as f64) * TAU;
        pts.push((cx + a.cos() * radius, cy + a.sin() * radius));
    }
    pen.line(&pts, width);
}

fn draw_diamond(pen: &window::Pen, cx: f64, cy: f64, r: f64, angle: f64) {
    let (ca, sa) = (angle.cos(), angle.sin());
    let rot = |x: f64, y: f64| (cx + x * ca - y * sa, cy + x * sa + y * ca);
    let pts = [rot(0.0, -r), rot(r * 0.65, 0.0), rot(0.0, r), rot(-r * 0.65, 0.0), rot(0.0, -r)];
    pen.line(&pts, 1.8);
}

struct State {
    config: RefCell<CursorConfig>,
    status: Object,
    // Preview stage widgets
    stage_canvas: Object,
    light_cursor: Object,
    dark_cursor: Object,
    shape_pictures: Vec<(Shape, Object)>,
    // Style grid cards & controls
    style_cards: Vec<(&'static str, Object, Object)>, // (id, button, preview picture)
    system_pick: Option<Rc<Pick>>,
    size_slider: Object,
    size_label: Object,
    size_buttons: Vec<(u32, Object)>,
    color_mode_pick: Option<Rc<Pick>>,
    color_mode_note: Object,
    custom_fold: Object,
    fill_picker: Object,
    border_picker: Object,
    glow_picker: Object,
    anim_pick: Option<Rc<Pick>>,
    anim_note: Object,
    click_switch: Object,
    trail_switch: Object,
    shake_switch: Object,
    intensity_slider: Object,
    intensity_label: Object,
    speed_pick: Option<Rc<Pick>>,
    // Animation preview state
    phase: Cell<f64>,
    pulse: Cell<f64>,
    locate: Cell<f64>,
    active_shape: Cell<Shape>,
    mapped: Cell<bool>,
    quiet: Cell<bool>,
}

impl State {
    fn save_all(&self) {
        let cfg = self.config.borrow().clone();
        settings::save("cursor_style", cfg.style.as_str());
        settings::save("cursor_size", f64::from(cfg.size));
        settings::save("cursor_color_mode", cfg.color_mode.as_str());
        settings::save("cursor_fill", cfg.fill.as_str());
        settings::save("cursor_border", cfg.border.as_str());
        settings::save("cursor_glow", cfg.glow.as_str());
        settings::save("cursor_anim", cfg.animation.as_str());
        settings::save("cursor_anim_click", cfg.click_effect);
        settings::save("cursor_anim_trail", cfg.trail_effect);
        settings::save("cursor_anim_shake", cfg.shake_locate);
        settings::save("cursor_anim_intensity", f64::from(cfg.intensity));
        settings::save("cursor_anim_speed", cfg.speed.as_str());
    }

    fn palette(&self) -> cursor::Palette {
        let saved = settings::load();
        let (theme, day) = cursor::active_theme(&saved);
        self.config.borrow().palette(&theme, day)
    }

    fn refresh_previews(&self) {
        let cfg = self.config.borrow().clone();
        let pal = self.palette();
        let show_size = (cfg.size * 135 / 100).clamp(22, 82);
        let shape = self.active_shape.get();
        let phase = self.phase.get();

        // Main dual-surface preview cursors scaled proportionally to chosen size
        if let Some(tex) = cursor_texture(shape, &cfg.style, &pal, show_size, phase) {
            self.light_cursor.set_picture(&tex);
            self.dark_cursor.set_picture(&tex);
        }
        let s = show_size as i32;
        let _ = self.light_cursor.clone().size(s, s);
        let _ = self.dark_cursor.clone().size(s, s);

        // Shape showcase strip
        for (sh, pic) in &self.shape_pictures {
            if let Some(tex) = cursor_texture(*sh, &cfg.style, &pal, 48, phase) {
                pic.set_picture(&tex);
            }
        }

        // Style cards: each rendered in the user's current color palette
        for (id, btn, pic) in &self.style_cards {
            btn.set_class("chosen", cfg.style == *id);
            let card_cfg = CursorConfig { style: (*id).into(), ..cfg.clone() };
            let saved = settings::load();
            let (theme, day) = cursor::active_theme(&saved);
            let card_pal = card_cfg.palette(&theme, day);
            if let Some(tex) = cursor_texture(Shape::Default, id, &card_pal, 64, 0.0) {
                pic.set_picture(&tex);
            }
        }

        // Size buttons & readout
        self.size_label.set_text(&format!("{} px", cfg.size));
        for (sz, btn) in &self.size_buttons {
            btn.set_class("suggested-action", cfg.size == *sz);
        }

        // Color mode description & custom pickers fold
        let color_desc = COLOR_MODES
            .iter()
            .find(|(id, ..)| *id == cfg.color_mode)
            .map_or("", |(_, _, d)| *d);
        self.color_mode_note.set_text(color_desc);
        self.custom_fold.unfold(cfg.color_mode == "custom");

        // Animation description (shows paired effect when set to "Match Cursor Style")
        let anim_desc = if cfg.animation == "theme" {
            format!("Paired with your cursor look → {}", cfg.effective_animation_name())
        } else {
            ANIMATIONS
                .iter()
                .find(|(id, ..)| *id == cfg.animation)
                .map_or("", |(_, _, d)| *d)
                .to_string()
        };
        self.anim_note.set_text(&anim_desc);
        self.intensity_label.set_text(&format!("{} %", cfg.intensity));
        self.stage_canvas.redraw();
    }

    fn commit(&self) {
        self.save_all();
        self.refresh_previews();
        apply_cursor_async(&self.status);
    }

    fn sync_controls_from_config(&self) {
        self.quiet.set(true);
        let cfg = self.config.borrow().clone();
        self.size_slider.set_slider(f64::from(cfg.size));
        if let Some(pick) = &self.color_mode_pick {
            pick.mark(&cfg.color_mode);
        }
        if let Some(pick) = &self.anim_pick {
            pick.mark(&cfg.animation);
        }
        if let Some(pick) = &self.speed_pick {
            pick.mark(&cfg.speed);
        }
        if let Some(pick) = &self.system_pick {
            pick.mark(cfg.system_theme().unwrap_or(""));
        }
        self.fill_picker.set_color(&cfg.fill);
        self.border_picker.set_color(&cfg.border);
        self.glow_picker.set_color(&cfg.glow);
        self.click_switch.switch_to(cfg.click_effect);
        self.trail_switch.switch_to(cfg.trail_effect);
        self.shake_switch.switch_to(cfg.shake_locate);
        self.intensity_slider.set_slider(f64::from(cfg.intensity));
        self.quiet.set(false);
    }
}

pub fn page() -> Object {
    let saved = settings::load();
    let initial = CursorConfig::from_settings(&saved);
    let status = note("");
    status.show(false);

    // Custom swatch styles for quick custom color presets
    let swatch_style = Style::new(602);
    let mut swatch_css = String::new();
    for (i, (_, fill, border, glow)) in COLOR_PRESETS.iter().enumerate() {
        swatch_css.push_str(&format!(
            ".cursor-swatch-{i} {{ background: linear-gradient(135deg, {fill} 0%, {fill} 52%, {glow} 100%); border-color: {border}; }}\n"
        ));
    }
    swatch_style.load(&swatch_css);
    std::mem::forget(swatch_style);

    // ---- 1. Interactive Live Preview Stage
    let state_slot: Rc<RefCell<Option<Rc<State>>>> = Rc::default();
    let slot_draw = state_slot.clone();
    let stage_canvas = window::drawing(move |pen, w, h| {
        if let Some(st) = slot_draw.borrow().as_ref() {
            let cfg = st.config.borrow().clone();
            let pal = st.palette();
            draw_stage(pen, w, h, &cfg, &pal, st.phase.get(), st.pulse.get(), st.locate.get());
        }
    })
    .size(-1, 134)
    .hexpand();

    let light_cursor = gtk::picture_empty(Fit::Contain).centered().size(32, 32);
    let dark_cursor = gtk::picture_empty(Fit::Contain).centered().size(32, 32);
    let cursor_row = gtk::row(0)
        .even()
        .hexpand()
        .vexpand()
        .with(&gtk::column(0).centered().hexpand().vexpand().with(&light_cursor))
        .with(&gtk::column(0).centered().hexpand().vexpand().with(&dark_cursor));

    let stage_overlay = gtk::overlay(&stage_canvas).class("cursor-stage").clipped();
    stage_overlay.add_overlay(&cursor_row);
    // Clicking anywhere on the preview stage triggers a live pulse + real compositor ripple
    let stage_tap = gtk::click_gesture();
    let slot_tap = state_slot.clone();
    stage_tap.on("pressed", move |_| {
        if let Some(st) = slot_tap.borrow().as_ref() {
            st.pulse.set(0.0);
            st.stage_canvas.redraw();
        }
        true
    });
    stage_overlay.add_controller(stage_tap);

    // Interactive shape strip: hover with real mouse to feel each actual OS cursor shape, tap to preview it big!
    let shape_strip = window::grid(3, 6, 6);
    let mut shape_pictures = Vec::with_capacity(PREVIEW_SHAPES.len());
    let shape_buttons: Rc<RefCell<Vec<(Shape, Object)>>> = Rc::default();
    for (label_text, css_cursor, shape) in PREVIEW_SHAPES {
        let pic = gtk::picture_empty(Fit::Contain).size(26, 26).centered();
        let inner = gtk::column(4)
            .centered()
            .with(&pic)
            .with(&gtk::label(label_text).class("dim-label").class("eq-text"));
        let btn = gtk::button_with(&inner)
            .class("flat")
            .class("cursor-pad")
            .tooltip(&format!("Hover to try {label_text} cursor; click to preview"));
        btn.set_cursor_name(css_cursor);
        let (slot_s, btns_s) = (state_slot.clone(), shape_buttons.clone());
        let btn = on_click(btn, move || {
            for (sh, b) in btns_s.borrow().iter() {
                b.set_class("chosen", *sh == shape);
            }
            if let Some(st) = slot_s.borrow().as_ref() {
                st.active_shape.set(shape);
                st.pulse.set(0.0);
                st.refresh_previews();
            }
        });
        btn.set_class("chosen", shape == Shape::Default);
        shape_strip.clone().cell(&btn);
        shape_pictures.push((shape, pic));
        shape_buttons.borrow_mut().push((shape, btn));
    }

    // ---- 2. Cursor Style Grid (8 Ashlar looks) + System Themes
    let style_grid = window::grid(2, 4, 8);
    let mut style_cards = Vec::with_capacity(STYLES.len());
    for (id, name, desc) in STYLES {
        let pic = gtk::picture_empty(Fit::Contain).size(36, 36).centered();
        let inner = gtk::column(6)
            .centered()
            .margins(8, 6, 8)
            .with(&pic)
            .with(&gtk::label(name).class("line-name"));
        let card = gtk::button_with(&inner).class("flat").class("cursor-card").tooltip(desc);
        let slot_c = state_slot.clone();
        let card = on_click(card, move || {
            if let Some(st) = slot_c.borrow().as_ref() {
                st.config.borrow_mut().style = id.into();
                if let Some(pick) = &st.system_pick {
                    pick.mark("");
                }
                st.pulse.set(0.0);
                st.commit();
            }
        });
        style_grid.clone().cell(&card);
        style_cards.push((id, card, pic));
    }

    // System Xcursor theme picker (Adwaita and any user-installed themes)
    let installed_sys = cursor::system_themes();
    let mut sys_options: Vec<(&'static str, String)> = vec![("", "Ashlar style (above)".into())];
    for name in installed_sys {
        let leaked: &'static str = name.clone().leak();
        sys_options.push((leaked, name));
    }
    let sys_refs: Vec<(&'static str, &str)> = sys_options.iter().map(|(id, s)| (*id, s.as_str())).collect();
    let slot_sys = state_slot.clone();
    let system_pick = Pick::new(&sys_refs, initial.system_theme().unwrap_or(""), move |chosen| {
        if let Some(st) = slot_sys.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().style = if chosen.is_empty() {
                "glass".into()
            } else {
                format!("system:{chosen}")
            };
            st.commit();
        }
    });

    // ---- 3. Size Controls (Slider + Preset Pills)
    let size_slider = gtk::slider(f64::from(MIN_SIZE), f64::from(MAX_SIZE), 2.0, f64::from(initial.size)).hexpand();
    let size_label = gtk::label(&format!("{} px", initial.size)).class("percent");
    let slot_sz = state_slot.clone();
    when_moved(&size_slider, move |val| {
        if let Some(st) = slot_sz.borrow().as_ref()
            && !st.quiet.get()
        {
            let snapped = ((val.clamp(i64::from(MIN_SIZE), i64::from(MAX_SIZE)) + 1) / 2 * 2) as u32;
            if st.config.borrow().size != snapped {
                st.config.borrow_mut().size = snapped;
                st.commit();
            }
        }
    });

    let preset_row = window::wrapping_row(6);
    let mut size_buttons = Vec::with_capacity(SIZE_PRESETS.len());
    for (sz, label_name) in SIZE_PRESETS {
        let slot_p = state_slot.clone();
        let btn = button(&format!("{label_name} · {sz}"), move || {
            if let Some(st) = slot_p.borrow().as_ref() {
                st.quiet.set(true);
                st.size_slider.set_slider(f64::from(sz));
                st.quiet.set(false);
                st.config.borrow_mut().size = sz;
                st.commit();
            }
        })
        .class("cursor-chip");
        preset_row.clone().wrap(&btn);
        size_buttons.push((sz, btn));
    }

    let size_row = gtk::row(8)
        .with(&gtk::label("Small").class("dim-label"))
        .with(&size_slider)
        .with(&gtk::label("Huge").class("dim-label"))
        .with(&size_label);

    // ---- 4. Color & Theme Matching
    let color_options: Vec<(&'static str, &str)> = COLOR_MODES.iter().map(|(id, name, _)| (*id, *name)).collect();
    let color_mode_note = note("");
    let slot_cm = state_slot.clone();
    let color_mode_pick = Pick::new(&color_options, &initial.color_mode, move |mode| {
        if let Some(st) = slot_cm.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().color_mode = mode.into();
            st.commit();
        }
    });

    // Custom color pickers (folded unless Custom Colors is active)
    let fill_picker = window::color_button();
    fill_picker.set_color(&initial.fill);
    let (fp, slot_f) = (fill_picker.clone(), state_slot.clone());
    fill_picker.on("notify::rgba", move |_| {
        if let Some(st) = slot_f.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().fill = fp.color();
            st.config.borrow_mut().color_mode = "custom".into();
            st.commit();
        }
        true
    });

    let border_picker = window::color_button();
    border_picker.set_color(&initial.border);
    let (bp, slot_b) = (border_picker.clone(), state_slot.clone());
    border_picker.on("notify::rgba", move |_| {
        if let Some(st) = slot_b.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().border = bp.color();
            st.config.borrow_mut().color_mode = "custom".into();
            st.commit();
        }
        true
    });

    let glow_picker = window::color_button();
    glow_picker.set_color(&initial.glow);
    let (gp, slot_g) = (glow_picker.clone(), state_slot.clone());
    glow_picker.on("notify::rgba", move |_| {
        if let Some(st) = slot_g.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().glow = gp.color();
            st.config.borrow_mut().color_mode = "custom".into();
            st.commit();
        }
        true
    });

    // Quick custom color preset swatches (clean 4x2 layout)
    let swatch_grid = window::grid(4, 4, 8);
    for (i, (name, fill, border, glow)) in COLOR_PRESETS.iter().enumerate() {
        let dot = gtk::button("")
            .class("flat")
            .class("theme-dot")
            .class(&format!("cursor-swatch-{i}"))
            .size(38, 38)
            .centered()
            .tooltip(name);
        let slot_sw = state_slot.clone();
        let dot = on_click(dot, move || {
            if let Some(st) = slot_sw.borrow().as_ref() {
                {
                    let mut cfg = st.config.borrow_mut();
                    cfg.color_mode = "custom".into();
                    cfg.fill = (*fill).into();
                    cfg.border = (*border).into();
                    cfg.glow = (*glow).into();
                }
                st.sync_controls_from_config();
                st.commit();
            }
        });
        swatch_grid.clone().cell(&gtk::column(3).with(&dot).with(&gtk::label(name).class("dim-label").class("eq-text")));
    }

    let custom_fold = gtk::folded();
    let custom_box = gtk::column(0)
        .with(&gtk::column(8).class("line").with(&text("Quick palettes").class("line-name")).with(&swatch_grid))
        .with(&line("Fill color", "Main body color of the cursor", &fill_picker))
        .with(&line("Outline color", "Border edge for crisp contrast on any background", &border_picker))
        .with(&line("Accent & glow", "Specular tint, click ripples, and motion trails", &glow_picker));
    custom_fold.set_folded(&custom_box);

    // ---- 5. Matching OS Animations
    let anim_options: Vec<(&'static str, &str)> = ANIMATIONS.iter().map(|(id, name, _)| (*id, *name)).collect();
    let anim_note = note("");
    let slot_an = state_slot.clone();
    let anim_pick = Pick::new(&anim_options, &initial.animation, move |style| {
        if let Some(st) = slot_an.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().animation = style.into();
            st.pulse.set(0.0);
            st.commit();
        }
    });

    let slot_cl = state_slot.clone();
    let click_switch = switch(initial.click_effect, move |on| {
        if let Some(st) = slot_cl.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().click_effect = on;
            st.pulse.set(0.0);
            st.commit();
        }
    });

    let slot_tr = state_slot.clone();
    let trail_switch = switch(initial.trail_effect, move |on| {
        if let Some(st) = slot_tr.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().trail_effect = on;
            st.commit();
        }
    });

    let slot_sh = state_slot.clone();
    let shake_switch = switch(initial.shake_locate, move |on| {
        if let Some(st) = slot_sh.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().shake_locate = on;
            if on {
                st.locate.set(0.02);
            }
            st.commit();
        }
    });

    let intensity_slider = gtk::slider(20.0, 100.0, 5.0, f64::from(initial.intensity)).hexpand();
    let intensity_label = gtk::label(&format!("{} %", initial.intensity)).class("percent");
    let slot_in = state_slot.clone();
    when_moved(&intensity_slider, move |val| {
        if let Some(st) = slot_in.borrow().as_ref()
            && !st.quiet.get()
        {
            let clamped = val.clamp(20, 100) as u32;
            if st.config.borrow().intensity != clamped {
                st.config.borrow_mut().intensity = clamped;
                st.commit();
            }
        }
    });
    let intensity_row = gtk::row(8)
        .with(&gtk::label("Subtle").class("dim-label"))
        .with(&intensity_slider)
        .with(&gtk::label("Vivid").class("dim-label"))
        .with(&intensity_label);

    let speed_options: Vec<(&'static str, &str)> = SPEEDS.iter().map(|(id, name, _)| (*id, *name)).collect();
    let slot_sp = state_slot.clone();
    let speed_pick = Pick::new(&speed_options, &initial.speed, move |speed| {
        if let Some(st) = slot_sp.borrow().as_ref()
            && !st.quiet.get()
        {
            st.config.borrow_mut().speed = speed.into();
            st.commit();
        }
    });

    let slot_demo_click = state_slot.clone();
    let demo_click = button("Click Pulse", move || {
        if let Some(st) = slot_demo_click.borrow().as_ref() {
            st.pulse.set(0.0);
            st.stage_canvas.redraw();
        }
        ping_compositor("click");
    });
    let slot_demo_locate = state_slot.clone();
    let demo_locate = button("Locate Ring", move || {
        if let Some(st) = slot_demo_locate.borrow().as_ref() {
            st.locate.set(0.02);
            st.stage_canvas.redraw();
        }
        ping_compositor("locate");
    });
    let demo_btns = gtk::row(8).even().with(&demo_click).with(&demo_locate);

    // ---- 6. Reset to Ashlar defaults
    let slot_reset = state_slot.clone();
    let reset_btn = button("Reset", move || {
        if let Some(st) = slot_reset.borrow().as_ref() {
            *st.config.borrow_mut() = CursorConfig::default();
            st.sync_controls_from_config();
            st.pulse.set(0.0);
            st.commit();
        }
    });

    // Build shared State
    let state = Rc::new(State {
        config: RefCell::new(initial),
        status: status.clone(),
        stage_canvas: stage_canvas.clone(),
        light_cursor,
        dark_cursor,
        shape_pictures,
        style_cards,
        system_pick: Some(system_pick.clone()),
        size_slider: size_slider.clone(),
        size_label: size_label.clone(),
        size_buttons,
        color_mode_pick: Some(color_mode_pick.clone()),
        color_mode_note: color_mode_note.clone(),
        custom_fold: custom_fold.clone(),
        fill_picker: fill_picker.clone(),
        border_picker: border_picker.clone(),
        glow_picker: glow_picker.clone(),
        anim_pick: Some(anim_pick.clone()),
        anim_note: anim_note.clone(),
        click_switch: click_switch.clone(),
        trail_switch: trail_switch.clone(),
        shake_switch: shake_switch.clone(),
        intensity_slider: intensity_slider.clone(),
        intensity_label: intensity_label.clone(),
        speed_pick: Some(speed_pick.clone()),
        phase: Cell::new(0.0),
        pulse: Cell::new(0.0),
        locate: Cell::new(0.0),
        active_shape: Cell::new(Shape::Default),
        mapped: Cell::new(false),
        quiet: Cell::new(false),
    });
    *state_slot.borrow_mut() = Some(state.clone());
    state.refresh_previews();

    // Refresh colors automatically when returning from Appearance or after a theme switch
    let st_back = Rc::downgrade(&state);
    app::when_back(move || {
        if let Some(st) = st_back.upgrade() {
            st.refresh_previews();
        }
    });

    // Assemble the page
    let whole = settings_page()
        .with(&title("Live Preview"))
        .with(&stage_overlay)
        .with(&shape_strip)
        .with(&status)
        .with(&title("Cursor Style"))
        .with(&style_grid)
        .with(&group(&[&line(
            "System cursor theme",
            "Use an installed Xcursor pack instead of Ashlar styles",
            &system_pick.list,
        )]))
        .with(&title("Size"))
        .with(&group(&[
            &line_above("Pointer size", &note("Sharp at every display scale (1x, 1.25x, 1.5x, 2x)"), &size_row),
            &gtk::column(6).class("line").with(&preset_row),
        ]))
        .with(&title("Color & Theme Matching"))
        .with(&group(&[
            &line_with("Color style", Some(&color_mode_note), &color_mode_pick.list),
            &custom_fold,
        ]))
        .with(&title("Animations"))
        .with(&group(&[
            &line_with("Animation style", Some(&anim_note), &anim_pick.list),
            &line("Click ripple", "Animated glass ring or spark burst when you click", &click_switch),
            &line("Motion trail", "Subtle theme-matched wake or halo while moving the pointer", &trail_switch),
            &line("Shake to locate", "Quickly shake the mouse or touchpad to spotlight your cursor", &shake_switch),
            &line_above("Strength", &note("How vivid ripples, sparks, and trails appear"), &intensity_row),
            &line("Pace", "How swiftly cursor animations play", &speed_pick.list),
            &line("Try it live", "Play the current click or locate animation on screen", &demo_btns),
        ]))
        .with(&group(&[&line(
            "Reset cursor",
            "Restore Ashlar Glass, 24 px, Theme Glass, and matched animations",
            &reset_btn,
        )]));

    // Drive smooth live preview animation ONLY while this page is visible (0 CPU on other pages!)
    let st_map = Rc::downgrade(&state);
    whole.on("map", move |_| {
        if let Some(st) = st_map.upgrade() {
            st.mapped.set(true);
            st.refresh_previews();
        }
        true
    });
    let st_unmap = Rc::downgrade(&state);
    whole.on("unmap", move |_| {
        if let Some(st) = st_unmap.upgrade() {
            st.mapped.set(false);
        }
        true
    });
    let st_tick = Rc::downgrade(&state);
    let busy_counter = Cell::new(0u8);
    gtk::every(33, move || {
        let Some(st) = st_tick.upgrade() else { return false };
        if !st.mapped.get() {
            return true;
        }
        let speed = st.config.borrow().speed_factor();
        let next_phase = (st.phase.get() + 0.014 * speed).fract();
        st.phase.set(next_phase);
        st.pulse.set((st.pulse.get() + 0.022 * speed).fract());
        let loc = st.locate.get();
        if loc > 0.0 {
            let next_loc = loc + 0.032;
            st.locate.set(if next_loc >= 1.0 { 0.0 } else { next_loc });
        }
        // Refresh the animated Wait/Busy preview every 2nd tick (~15 fps) so it glides effortlessly
        let count = busy_counter.get().wrapping_add(1);
        busy_counter.set(count);
        if count % 2 == 0 {
            let cfg = st.config.borrow().clone();
            let pal = st.palette();
            for (sh, pic) in &st.shape_pictures {
                if *sh == Shape::Wait
                    && let Some(tex) = cursor_texture(Shape::Wait, &cfg.style, &pal, 48, next_phase)
                {
                    pic.set_picture(&tex);
                }
            }
            if st.active_shape.get() == Shape::Wait {
                let show_size = (cfg.size * 135 / 100).clamp(22, 82);
                if let Some(tex) = cursor_texture(Shape::Wait, &cfg.style, &pal, show_size, next_phase) {
                    st.light_cursor.set_picture(&tex);
                    st.dark_cursor.set_picture(&tex);
                }
            }
        }
        st.stage_canvas.redraw();
        true
    });

    // Keep state alive for the lifetime of the Settings page
    std::mem::forget(state);
    whole
}
