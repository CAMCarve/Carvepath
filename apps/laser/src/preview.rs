//! The drawing of the job: the work area, travel, cuts (darker once sent and answered), the
//! frame box and the head, in the system's light or dark appearance.

use carvepath_sender::gcode::{Bounds, Program};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shadow, Stroke, StrokeKind, Ui, Vec2};

use crate::theme;

pub struct View<'a> {
    pub program: Option<&'a Program>,
    /// Lines answered so far, while the program runs.
    pub done_lines: Option<usize>,
    pub area: [f64; 2],
    /// The head, machine X and Y.
    pub head: Option<[f64; 2]>,
}

pub fn show(ui: &mut Ui, v: &View) {
    let p = theme::pal(ui);
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::hover());
    let painter = painter.with_clip_rect(resp.rect);
    let rect = resp.rect.shrink(20.0);

    // What fills the view: the material the file names, else what it cuts, else the work area.
    let material = v.program.and_then(|p| p.material);
    let whole = Bounds { min: [0.0, 0.0], max: v.area };
    let focus = material.or_else(|| v.program.and_then(|p| p.frame_bounds())).unwrap_or(whole);
    let pad = 0.04 * focus.width().max(focus.height()).max(1.0);
    let b = Bounds { min: [focus.min[0] - pad, focus.min[1] - pad], max: [focus.max[0] + pad, focus.max[1] + pad] };
    let w = b.width().max(1.0) as f32;
    let h = b.height().max(1.0) as f32;
    let scale = (rect.width() / w).min(rect.height() / h);
    let origin = Pos2::new(rect.center().x - w * scale / 2.0, rect.center().y + h * scale / 2.0);
    // Y up, as the machine has it.
    let at = |q: [f64; 2]| Pos2::new(origin.x + (q[0] - b.min[0]) as f32 * scale, origin.y - (q[1] - b.min[1]) as f32 * scale);
    let rect_of = |r: &Bounds| Rect::from_two_pos(at(r.min), at(r.max));

    // The work area, and on it the material as a sheet with a 10 mm grid. Without a material
    // the work area is the sheet.
    let bed = rect_of(&whole);
    let sheet_fill = if p.dark { Color32::from_rgb(46, 46, 48) } else { Color32::WHITE };
    let sheet = match material {
        Some(m) => {
            let bed_fill = if p.dark { Color32::from_rgb(38, 38, 40) } else { Color32::from_rgb(236, 236, 238) };
            painter.rect_filled(bed, CornerRadius::same(4), bed_fill);
            painter.rect_stroke(bed, CornerRadius::same(4), Stroke::new(0.5, p.separator), StrokeKind::Inside);
            m
        }
        None => whole,
    };
    let sr = rect_of(&sheet);
    painter.add(
        Shadow { offset: [0, 2], blur: 12, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 26 }) }
            .as_shape(sr, CornerRadius::same(3)),
    );
    painter.rect_filled(sr, CornerRadius::same(3), sheet_fill);
    let grid = Stroke::new(0.5, if p.dark { Color32::from_white_alpha(10) } else { Color32::from_black_alpha(10) });
    let step = if scale * 10.0 > 6.0 { 10.0 } else { 50.0 };
    let mut x = (sheet.min[0] / step).floor() * step + step;
    while x < sheet.max[0] {
        painter.vline(at([x, 0.0]).x, sr.y_range(), grid);
        x += step;
    }
    let mut y = (sheet.min[1] / step).floor() * step + step;
    while y < sheet.max[1] {
        painter.hline(sr.x_range(), at([0.0, y]).y, grid);
        y += step;
    }
    painter.rect_stroke(sr, CornerRadius::same(3), Stroke::new(0.5, p.separator), StrokeKind::Inside);
    if material.is_some() {
        let label = format!("{:.0} × {:.0} mm", sheet.width(), sheet.height());
        theme::text_at(&painter, sr.center_bottom() + Vec2::new(0.0, 4.0), egui::Align2::CENTER_TOP, &label, 11.0, p.secondary);
    }
    // X0 Y0.
    let o = at([0.0, 0.0]);
    painter.line_segment([o, o + Vec2::new(18.0, 0.0)], Stroke::new(1.5, p.red));
    painter.line_segment([o, o - Vec2::new(0.0, 18.0)], Stroke::new(1.5, p.green));

    if let Some(prog) = v.program {
        let travel = Stroke::new(0.6, if p.dark { Color32::from_white_alpha(40) } else { Color32::from_black_alpha(40) });
        let cut = Stroke::new(1.2, p.accent);
        let cut_done = Stroke::new(1.6, if p.dark { Color32::from_rgb(255, 214, 10) } else { Color32::from_rgb(20, 40, 90) });
        for s in &prog.segments {
            let stroke = match (s.cut, v.done_lines) {
                (false, _) => travel,
                (true, Some(d)) if s.line < d => cut_done,
                (true, _) => cut,
            };
            painter.line_segment([at(s.from), at(s.to)], stroke);
        }
        if let Some(fb) = prog.frame_bounds() {
            let r = Rect::from_two_pos(at(fb.min), at(fb.max)).expand(2.0);
            painter.add(egui::Shape::dashed_line(
                &[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
                Stroke::new(1.0, p.orange),
                5.0,
                3.0,
            ));
        }
    }

    if let Some(hp) = v.head {
        let c = at(hp);
        let red = Stroke::new(1.5, p.red);
        painter.circle_stroke(c, 6.0, red);
        painter.line_segment([c - Vec2::new(10.0, 0.0), c + Vec2::new(10.0, 0.0)], red);
        painter.line_segment([c - Vec2::new(0.0, 10.0), c + Vec2::new(0.0, 10.0)], red);
    }

    if v.program.is_none() {
        let c = sr.center();
        theme::text_at(&painter, c - Vec2::new(0.0, 10.0), egui::Align2::CENTER_CENTER, "No File Open", 17.0, p.secondary);
        theme::text_at(
            &painter,
            c + Vec2::new(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            "Choose File › Open, or drop a G-code file here.",
            12.0,
            p.tertiary,
        );
    }
}
