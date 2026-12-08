//! The drawing of the job: the work area, travel, cuts (darker once sent and answered), the
//! frame box and the head.

use carvepath_sender::gcode::{Bounds, Program};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

pub struct View<'a> {
    pub program: Option<&'a Program>,
    /// Lines answered so far, while the program runs.
    pub done_lines: Option<usize>,
    pub area: [f64; 2],
    /// The head, machine X and Y.
    pub head: Option<[f64; 2]>,
}

pub fn show(ui: &mut Ui, v: &View) {
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::hover());
    let rect = resp.rect.shrink(16.0);
    painter.rect_filled(resp.rect, 0.0, Color32::from_gray(250));

    // What to fit: the work area, the program, the head.
    let mut b = Bounds { min: [0.0, 0.0], max: v.area };
    let mut add = |p: [f64; 2]| {
        b.min = [b.min[0].min(p[0]), b.min[1].min(p[1])];
        b.max = [b.max[0].max(p[0]), b.max[1].max(p[1])];
    };
    if let Some(pb) = v.program.and_then(|p| p.bounds) {
        add(pb.min);
        add(pb.max);
    }
    if let Some(h) = v.head {
        add(h);
    }
    let w = b.width().max(1.0) as f32;
    let h = b.height().max(1.0) as f32;
    let scale = (rect.width() / w).min(rect.height() / h);
    let origin = Pos2::new(rect.center().x - w * scale / 2.0, rect.center().y + h * scale / 2.0);
    // Y up, as the machine has it.
    let at = |p: [f64; 2]| Pos2::new(origin.x + (p[0] - b.min[0]) as f32 * scale, origin.y - (p[1] - b.min[1]) as f32 * scale);

    // Work area and its origin.
    let bed = Rect::from_two_pos(at([0.0, 0.0]), at(v.area));
    painter.rect_filled(bed, 2.0, Color32::WHITE);
    painter.rect_stroke(bed, 2.0, Stroke::new(1.0, Color32::from_gray(190)), StrokeKind::Inside);
    let o = at([0.0, 0.0]);
    painter.line_segment([o, o + Vec2::new(18.0, 0.0)], Stroke::new(1.5, Color32::from_rgb(200, 60, 60)));
    painter.line_segment([o, o - Vec2::new(0.0, 18.0)], Stroke::new(1.5, Color32::from_rgb(60, 150, 60)));

    if let Some(p) = v.program {
        let travel = Stroke::new(0.6, Color32::from_gray(200));
        let cut = Stroke::new(1.2, Color32::from_rgb(70, 120, 220));
        let cut_done = Stroke::new(1.6, Color32::from_rgb(20, 40, 90));
        for s in &p.segments {
            let stroke = match (s.cut, v.done_lines) {
                (false, _) => travel,
                (true, Some(d)) if s.line < d => cut_done,
                (true, _) => cut,
            };
            painter.line_segment([at(s.from), at(s.to)], stroke);
        }
        if let Some(fb) = p.frame_bounds() {
            let r = Rect::from_two_pos(at(fb.min), at(fb.max));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_rgb(230, 150, 40)), StrokeKind::Outside);
        }
    }

    if let Some(hp) = v.head {
        let c = at(hp);
        let red = Stroke::new(2.0, Color32::from_rgb(220, 40, 40));
        painter.line_segment([c - Vec2::new(7.0, 0.0), c + Vec2::new(7.0, 0.0)], red);
        painter.line_segment([c - Vec2::new(0.0, 7.0), c + Vec2::new(0.0, 7.0)], red);
    }

    if v.program.is_none() {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Open a G-code file to see it here", egui::FontId::proportional(15.0), Color32::from_gray(140));
    }
}
