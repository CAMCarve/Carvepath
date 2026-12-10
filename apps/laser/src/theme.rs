//! The Mac look: the system font, the system colours in light and dark, and the few controls
//! egui doesn't draw the Mac way (switches, segmented controls, push buttons, toolbar items,
//! grouped forms, alerts).

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, Pos2, Rect, Response, RichText, Role,
    Sense, Shadow, Stroke, StrokeKind, TextStyle, Theme, Ui, Vec2, WidgetInfo, WidgetText, pos2, vec2,
};
use eframe::epaint::text::{FontTweak, VariationCoords};

/// The family of the semibold weight, for headings, titles and default buttons.
pub const SEMIBOLD: &str = "semibold";

/// The system colours of one appearance.
#[derive(Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    pub accent: Color32,
    pub red: Color32,
    pub green: Color32,
    pub orange: Color32,
    pub label: Color32,
    pub secondary: Color32,
    pub tertiary: Color32,
    pub separator: Color32,
    /// Title bar and toolbar.
    pub chrome: Color32,
    pub sidebar: Color32,
    /// Behind the drawing of the job.
    pub canvas: Color32,
    /// The rounded boxes of a grouped form.
    pub group: Color32,
    pub control: Color32,
    pub control_pressed: Color32,
    pub control_border: Color32,
    /// The background of a switch that is off, and of a segmented control.
    pub track: Color32,
    pub field: Color32,
}

pub fn pal_for(dark: bool) -> Pal {
    if dark {
        Pal {
            dark,
            accent: Color32::from_rgb(10, 132, 255),
            red: Color32::from_rgb(255, 69, 58),
            green: Color32::from_rgb(50, 215, 75),
            orange: Color32::from_rgb(255, 159, 10),
            label: Color32::from_gray(232),
            secondary: Color32::from_gray(152),
            tertiary: Color32::from_gray(98),
            separator: Color32::from_white_alpha(26),
            chrome: Color32::from_rgb(56, 56, 58),
            sidebar: Color32::from_rgb(44, 44, 46),
            canvas: Color32::from_rgb(30, 30, 30),
            group: Color32::from_rgb(54, 54, 56),
            control: Color32::from_rgb(98, 98, 100),
            control_pressed: Color32::from_rgb(124, 124, 126),
            control_border: Color32::TRANSPARENT,
            track: Color32::from_rgb(72, 72, 74),
            field: Color32::from_rgb(30, 30, 30),
        }
    } else {
        Pal {
            dark,
            accent: Color32::from_rgb(0, 122, 255),
            red: Color32::from_rgb(255, 59, 48),
            green: Color32::from_rgb(40, 205, 65),
            orange: Color32::from_rgb(255, 149, 0),
            label: Color32::from_gray(30),
            secondary: Color32::from_gray(128),
            tertiary: Color32::from_gray(185),
            separator: Color32::from_black_alpha(26),
            chrome: Color32::from_rgb(236, 236, 236),
            sidebar: Color32::from_rgb(228, 228, 230),
            canvas: Color32::from_rgb(246, 246, 246),
            group: Color32::from_rgb(242, 242, 244),
            control: Color32::WHITE,
            control_pressed: Color32::from_rgb(216, 216, 216),
            control_border: Color32::from_black_alpha(40),
            track: Color32::from_rgb(214, 214, 216),
            field: Color32::WHITE,
        }
    }
}

pub fn pal(ui: &Ui) -> Pal {
    pal_for(ui.visuals().dark_mode)
}

// ------------------------------------------------------------------- install ----

/// Puts in the system font (San Francisco, read from the system, never shipped) and the
/// colours and sizes of both appearances. egui follows the system's appearance by itself.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |s| {
            let p = pal_for(theme == Theme::Dark);
            s.text_styles = [
                (TextStyle::Small, FontId::proportional(11.0)),
                (TextStyle::Body, FontId::proportional(13.0)),
                (TextStyle::Button, FontId::proportional(13.0)),
                (TextStyle::Heading, FontId::new(15.0, FontFamily::Name(SEMIBOLD.into()))),
                (TextStyle::Monospace, FontId::monospace(11.5)),
            ]
            .into();
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.button_padding = vec2(10.0, 3.0);
            s.spacing.interact_size = vec2(40.0, 22.0);
            s.spacing.combo_width = 120.0;
            s.spacing.window_margin = Margin::same(12);
            s.spacing.menu_margin = Margin::same(5);
            s.interaction.tooltip_delay = 0.6;
            visuals(&mut s.visuals, &p);
        });
    }
}

fn visuals(v: &mut egui::Visuals, p: &Pal) {
    v.dark_mode = p.dark;
    v.override_text_color = None;
    v.panel_fill = p.chrome;
    v.window_fill = if p.dark { Color32::from_rgb(40, 40, 42) } else { Color32::from_rgb(248, 248, 248) };
    v.window_stroke = Stroke::new(0.5, if p.dark { Color32::from_white_alpha(40) } else { Color32::from_black_alpha(46) });
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(7);
    let shadow = Shadow { offset: [0, 6], blur: 22, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 50 }) };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.group;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.orange;
    v.error_fg_color = p.red;
    v.selection.bg_fill = if p.dark { Color32::from_rgb(38, 86, 150) } else { Color32::from_rgb(179, 215, 255) };
    v.selection.stroke = Stroke::new(1.0, p.label);
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;

    let r = CornerRadius::same(6);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.group;
    w.noninteractive.weak_bg_fill = p.group;
    w.noninteractive.bg_stroke = Stroke::new(0.5, p.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.label);
    w.noninteractive.corner_radius = r;
    for (wv, fill) in
        [(&mut w.inactive, p.control), (&mut w.hovered, p.control), (&mut w.active, p.control_pressed), (&mut w.open, p.control_pressed)]
    {
        wv.bg_fill = if p.dark { p.track } else { p.field };
        wv.weak_bg_fill = fill;
        wv.bg_stroke = Stroke::new(0.5, if p.dark { Color32::from_white_alpha(20) } else { p.control_border });
        wv.fg_stroke = Stroke::new(1.0, p.label);
        wv.corner_radius = r;
        wv.expansion = 0.0;
    }
    // Hover shows only on the things that show it on the Mac: menu rows and fields.
    w.hovered.bg_stroke = Stroke::new(0.5, if p.dark { Color32::from_white_alpha(40) } else { Color32::from_black_alpha(60) });
    w.inactive.bg_fill = p.track;
    w.hovered.bg_fill = p.track;
    w.active.bg_fill = p.accent;
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let fallback_prop = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fallback_mono = f.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let mut semibold = fallback_prop.clone();
    let weight = |w: f32| FontTweak { coords: VariationCoords::new([(b"wght", w)]), ..FontTweak::default() };

    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        f.font_data.insert("sf".into(), FontData::from_owned(bytes.clone()).tweak(weight(400.0)).into());
        f.font_data.insert("sf-semibold".into(), FontData::from_owned(bytes).tweak(weight(590.0)).into());
        if let Some(prop) = f.families.get_mut(&FontFamily::Proportional) {
            prop.insert(0, "sf".into());
        }
        semibold.insert(0, "sf-semibold".into());
    }
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNSMono.ttf") {
        f.font_data.insert("sf-mono".into(), FontData::from_owned(bytes).into());
        if let Some(mono) = f.families.get_mut(&FontFamily::Monospace) {
            mono.insert(0, "sf-mono".into());
        }
    }
    // The monospace family stands in for symbols the system font lacks.
    semibold.extend(fallback_mono);
    f.families.insert(FontFamily::Name(SEMIBOLD.into()), semibold);
    f
}

pub fn semibold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).family(FontFamily::Name(SEMIBOLD.into())).size(size)
}

pub fn secondary(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).color(pal(ui).secondary)
}

// ----------------------------------------------------------------- controls ----

/// A Mac switch (a toggle), regular size.
pub fn switch(ui: &mut Ui, on: &mut bool, enabled: bool, label: &str) -> Response {
    let size = vec2(32.0, 18.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let (on_now, label_s) = (*on, label.to_string());
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, on_now, &label_s));
    let p = pal(ui);
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let alpha = if enabled { 1.0 } else { 0.45 };
    let track = lerp_colour(p.track, p.accent, t).gamma_multiply(alpha);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(9), track);
    let r = rect.height() / 2.0 - 1.5;
    let x = egui::lerp((rect.left() + r + 1.5)..=(rect.right() - r - 1.5), t);
    let c = pos2(x, rect.center().y);
    painter.circle_filled(c + vec2(0.0, 0.5), r + 0.3, Color32::from_black_alpha(40));
    painter.circle_filled(c, r, Color32::WHITE.gamma_multiply(if enabled { 1.0 } else { 0.8 }));
    resp
}

/// A Mac segmented control: one choice of a few.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], enabled: bool) -> Response {
    let p = pal(ui);
    let font = FontId::proportional(12.0);
    let galleys: Vec<_> = options.iter().map(|(_, s)| ui.painter().layout_no_wrap(s.to_string(), font.clone(), p.label)).collect();
    let seg_w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 18.0;
    let size = vec2(seg_w * options.len() as f32 + 4.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter().clone();
    let alpha = if enabled { 1.0 } else { 0.45 };
    painter.rect_filled(rect, CornerRadius::same(6), if p.dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(14) });
    for (i, ((v, _), g)) in options.iter().zip(galleys).enumerate() {
        let seg = Rect::from_min_size(pos2(rect.left() + 2.0 + seg_w * i as f32, rect.top() + 2.0), vec2(seg_w, rect.height() - 4.0));
        let id = resp.id.with(i);
        let r = ui.interact(seg, id, if enabled { Sense::click() } else { Sense::hover() });
        let selected = *value == *v;
        if r.clicked() && !selected {
            *value = *v;
            resp.mark_changed();
        }
        if selected {
            let fill = if p.dark { Color32::from_rgb(100, 100, 102) } else { Color32::WHITE };
            painter.rect_filled(seg.translate(vec2(0.0, 0.5)), CornerRadius::same(5), Color32::from_black_alpha(if p.dark { 60 } else { 22 }));
            painter.rect_filled(seg, CornerRadius::same(5), fill.gamma_multiply(alpha));
        } else if i > 0 && options.get(i - 1).is_none_or(|(pv, _)| *pv != *value) {
            painter.vline(seg.left(), seg.y_range().shrink(4.0), Stroke::new(0.5, p.separator));
        }
        if r.is_pointer_button_down_on() && !selected {
            painter.rect_filled(seg, CornerRadius::same(5), p.separator);
        }
        painter.galley(seg.center() - g.size() / 2.0, g, p.label.gamma_multiply(alpha));
    }
    resp
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// An ordinary push button.
    Push,
    /// The default button: accent filled, answers Return.
    Default,
    /// Does something that can't be undone: red text, never the default.
    Destructive,
}

/// A Mac push button.
pub fn button(ui: &mut Ui, text: &str, kind: Kind, enabled: bool) -> Response {
    button_sized(ui, text, kind, enabled, 0.0)
}

pub fn button_sized(ui: &mut Ui, text: &str, kind: Kind, enabled: bool, min_width: f32) -> Response {
    let p = pal(ui);
    let font = if kind == Kind::Default { FontId::new(13.0, FontFamily::Name(SEMIBOLD.into())) } else { FontId::proportional(13.0) };
    let (fill, pressed, fg) = match kind {
        Kind::Push => (p.control, p.control_pressed, p.label),
        Kind::Default => (p.accent, p.accent.linear_multiply(0.8), Color32::WHITE),
        Kind::Destructive => (p.control, p.control_pressed, p.red),
    };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let size = vec2((galley.size().x + 24.0).max(min_width).max(64.0), 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let label = text.to_string();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &label));
    let alpha = if enabled { 1.0 } else { 0.4 };
    let painter = ui.painter();
    let fill = if resp.is_pointer_button_down_on() { pressed } else { fill };
    let bordered = kind != Kind::Default;
    if bordered && !p.dark {
        painter.rect_filled(rect.translate(vec2(0.0, 0.5)), CornerRadius::same(6), Color32::from_black_alpha(18));
    }
    painter.rect(
        rect,
        CornerRadius::same(6),
        fill.gamma_multiply(if bordered { 1.0 } else { alpha }),
        Stroke::new(0.5, if bordered { p.control_border } else { Color32::TRANSPARENT }),
        StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, fg.gamma_multiply(alpha));
    resp
}

/// The pictures of the toolbar and the jog pad, drawn so they follow the text's colour.
#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Sidebar,
    Frame,
    Play,
    Pause,
    Stop,
    Log,
    Home,
    Up,
    Down,
    Left,
    Right,
    Caution,
}

pub fn paint_icon(painter: &egui::Painter, icon: Icon, rect: Rect, colour: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) / 2.0;
    let st = Stroke::new(1.5, colour);
    let at = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    match icon {
        Icon::Sidebar => {
            let r = Rect::from_min_max(at(-0.95, -0.72), at(0.95, 0.72));
            painter.rect_stroke(r, CornerRadius::same(3), st, StrokeKind::Middle);
            painter.vline(at(-0.3, 0.0).x, r.y_range(), st);
        }
        Icon::Frame => {
            let k = 0.38;
            for (x, y) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = at(0.85 * x, 0.85 * y);
                painter.line_segment([corner, at(0.85 * x - k * x, 0.85 * y)], st);
                painter.line_segment([corner, at(0.85 * x, 0.85 * y - k * y)], st);
            }
            painter.circle_filled(c, s * 0.16, colour);
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(vec![at(-0.55, -0.85), at(0.85, 0.0), at(-0.55, 0.85)], colour, Stroke::NONE));
        }
        Icon::Pause => {
            painter.rect_filled(Rect::from_min_max(at(-0.6, -0.8), at(-0.15, 0.8)), CornerRadius::same(1), colour);
            painter.rect_filled(Rect::from_min_max(at(0.15, -0.8), at(0.6, 0.8)), CornerRadius::same(1), colour);
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_min_max(at(-0.7, -0.7), at(0.7, 0.7)), CornerRadius::same(3), colour);
        }
        Icon::Log => {
            let r = Rect::from_min_max(at(-0.95, -0.75), at(0.95, 0.75));
            painter.rect_stroke(r, CornerRadius::same(3), st, StrokeKind::Middle);
            painter.line_segment([at(-0.6, -0.3), at(-0.25, 0.0)], st);
            painter.line_segment([at(-0.25, 0.0), at(-0.6, 0.3)], st);
            painter.hline(at(-0.05, 0.0).x..=at(0.55, 0.0).x, at(0.0, 0.32).y, st);
        }
        Icon::Home => {
            let pts = vec![at(-0.9, -0.05), at(0.0, -0.85), at(0.9, -0.05)];
            painter.add(egui::Shape::line(pts, st));
            let body = vec![at(-0.65, -0.25), at(-0.65, 0.8), at(0.65, 0.8), at(0.65, -0.25)];
            painter.add(egui::Shape::line(body, st));
        }
        Icon::Up | Icon::Down | Icon::Left | Icon::Right => {
            let (a, b, d) = match icon {
                Icon::Up => (at(-0.55, 0.25), at(0.55, 0.25), at(0.0, -0.3)),
                Icon::Down => (at(-0.55, -0.25), at(0.55, -0.25), at(0.0, 0.3)),
                Icon::Left => (at(0.25, -0.55), at(0.25, 0.55), at(-0.3, 0.0)),
                _ => (at(-0.25, -0.55), at(-0.25, 0.55), at(0.3, 0.0)),
            };
            painter.add(egui::Shape::line(vec![a, d, b], Stroke::new(2.0, colour)));
        }
        Icon::Caution => {
            let tri = vec![at(0.0, -0.95), at(1.0, 0.85), at(-1.0, 0.85)];
            painter.add(egui::Shape::convex_polygon(tri, Color32::from_rgb(255, 204, 0), Stroke::NONE));
            painter.line_segment([at(0.0, -0.4), at(0.0, 0.3)], Stroke::new(s * 0.16, Color32::BLACK));
            painter.circle_filled(at(0.0, 0.58), s * 0.09, Color32::BLACK);
        }
    }
}

/// A toolbar item: its picture with its name under it; a bezel shows on hover.
pub fn toolbar_item(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, tint: Option<Color32>, on: bool) -> Response {
    let p = pal(ui);
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(11.0), p.secondary);
    let width = galley.size().x.max(34.0) + 10.0;
    let height = if label.is_empty() { 30.0 } else { 44.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), if enabled { Sense::click() } else { Sense::hover() });
    let label_s = label.to_string();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &label_s));
    let alpha = if enabled { 1.0 } else { 0.35 };
    let bezel_y = if label.is_empty() { rect.center().y } else { rect.top() + 13.0 };
    let bezel = Rect::from_center_size(pos2(rect.center().x, bezel_y), vec2(36.0, 26.0));
    let painter = ui.painter();
    if on {
        painter.rect_filled(bezel, CornerRadius::same(6), if p.dark { Color32::from_white_alpha(30) } else { Color32::from_black_alpha(22) });
    } else if enabled && resp.is_pointer_button_down_on() {
        painter.rect_filled(bezel, CornerRadius::same(6), if p.dark { Color32::from_white_alpha(36) } else { Color32::from_black_alpha(30) });
    } else if enabled && resp.hovered() {
        painter.rect_filled(bezel, CornerRadius::same(6), if p.dark { Color32::from_white_alpha(16) } else { Color32::from_black_alpha(12) });
    }
    let colour = tint.unwrap_or(if p.dark { Color32::from_gray(210) } else { Color32::from_gray(80) }).gamma_multiply(alpha);
    paint_icon(painter, icon, Rect::from_center_size(bezel.center(), vec2(17.0, 17.0)), colour);
    painter.galley(pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - galley.size().y - 1.0), galley, p.secondary.gamma_multiply(alpha));
    resp
}

/// A square bordered button with a picture: the jog pad's.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, enabled: bool, name: &str) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), if enabled { Sense::click() } else { Sense::hover() });
    let name_s = name.to_string();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name_s));
    let painter = ui.painter();
    let fill = if resp.is_pointer_button_down_on() { p.control_pressed } else { p.control };
    let dim = if enabled { 1.0 } else { 0.5 };
    if !p.dark && enabled {
        painter.rect_filled(rect.translate(vec2(0.0, 0.5)), CornerRadius::same(7), Color32::from_black_alpha(18));
    }
    painter.rect(rect, CornerRadius::same(7), fill.gamma_multiply(dim), Stroke::new(0.5, p.control_border.gamma_multiply(dim)), StrokeKind::Inside);
    let colour = p.label.gamma_multiply(if enabled { 1.0 } else { 0.35 });
    paint_icon(painter, icon, rect.shrink(size * 0.3), colour);
    resp
}

// --------------------------------------------------------------------- forms ----

/// A sidebar section's title.
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(semibold(title, 11.0).color(pal(ui).secondary));
    ui.add_space(1.0);
}

/// The rounded box of a grouped form, as System Settings draws them.
pub fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.group)
        .stroke(Stroke::new(0.5, p.separator))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui)
        })
        .inner
}

/// A row of a grouped form: the name on the left, the value or control on the right.
pub fn row(ui: &mut Ui, label: impl Into<WidgetText>, value: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), value);
    });
}

/// A row with a plain value in the secondary colour.
pub fn value_row(ui: &mut Ui, label: &str, value: impl Into<String>) {
    let v = secondary(ui, value);
    row(ui, label, |ui| {
        ui.label(v);
    });
}

/// The hairline between rows.
pub fn divider(ui: &mut Ui) {
    let p = pal(ui);
    let r = ui.available_rect_before_wrap();
    let y = ui.cursor().top();
    ui.painter().hline(r.x_range(), y, Stroke::new(0.5, p.separator));
    ui.add_space(1.0);
}

// -------------------------------------------------------------------- alerts ----

/// What an alert can answer.
pub struct AlertButton<'a> {
    pub text: &'a str,
    pub kind: Kind,
}

/// A Mac alert, in the middle of the window with the rest dimmed: the caution sign, a bold
/// title, the message, and the buttons. Return presses the default button and Escape the
/// first (Cancel); a destructive button is never the default. Gives the index pressed.
pub fn alert(ctx: &egui::Context, id: &str, title: &str, message: &str, buttons: &[AlertButton]) -> Option<usize> {
    let p = pal_for(ctx.global_style().visuals.dark_mode);
    let frame = egui::Frame::new()
        .fill(if p.dark { Color32::from_rgb(46, 46, 48) } else { Color32::from_rgb(244, 244, 244) })
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(0.5, p.separator))
        .shadow(Shadow { offset: [0, 10], blur: 34, spread: 0, color: Color32::from_black_alpha(80) })
        .inner_margin(Margin::same(16));
    let mut chosen = None;
    egui::Modal::new(egui::Id::unique(id)).frame(frame).backdrop_color(Color32::from_black_alpha(if p.dark { 90 } else { 50 })).show(ctx, |ui| {
        ui.set_width(268.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(52.0, 46.0), Sense::hover());
            paint_icon(ui.painter(), Icon::Caution, r, p.label);
            ui.add_space(6.0);
            ui.label(semibold(title, 13.0).color(p.label));
            ui.add_space(2.0);
            ui.label(RichText::new(message).size(11.0).color(p.label));
            ui.add_space(12.0);
        });
        let n = buttons.len().max(1) as f32;
        let w = (ui.available_width() - 8.0 * (n - 1.0)) / n;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (i, b) in buttons.iter().enumerate() {
                if button_sized(ui, b.text, b.kind, true, w).clicked() {
                    chosen = Some(i);
                }
            }
        });
    });
    if chosen.is_none() {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            chosen = Some(0);
        } else if ctx.input(|i| i.key_pressed(egui::Key::Enter))
            && let Some(d) = buttons.iter().position(|b| b.kind == Kind::Default)
        {
            chosen = Some(d);
        }
    }
    chosen
}

/// A small inline notice, for an alarm or a refused line, with its own buttons.
pub fn banner(ui: &mut Ui, colour: Color32, text: &str, add: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    egui::Frame::new()
        .fill(colour.gamma_multiply(if p.dark { 0.25 } else { 0.14 }))
        .stroke(Stroke::new(0.5, colour.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 16.0), Sense::hover());
                paint_icon(ui.painter(), Icon::Caution, r, p.label);
                ui.add(egui::Label::new(RichText::new(text).color(p.label)).wrap());
                ui.with_layout(Layout::right_to_left(Align::Center), add);
            });
        });
}

pub fn lerp_colour(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Where text goes on a rect: a convenience for the drawing.
pub fn text_at(painter: &egui::Painter, pos: Pos2, align: Align2, text: &str, size: f32, colour: Color32) {
    painter.text(pos, align, text, FontId::proportional(size), colour);
}
