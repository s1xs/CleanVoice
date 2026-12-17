//! Painted widgets: faders, sliders, meters, switches and the EQ curve.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use super::theme;
use crate::dsp::{
    RATE,
    biquad::Coeffs,
    eq::{BASS_HZ, MIDDLE_HZ, MIDDLE_Q, TREBLE_HZ, slider_to_db},
};

fn font(size: f32) -> FontId {
    FontId::monospace(size)
}

fn vertex(mesh: &mut egui::Mesh, pos: egui::Pos2, color: Color32) -> u32 {
    let i = mesh.vertices.len() as u32;
    mesh.colored_vertex(pos, color);
    i
}

/// Vertical gradient behind every panel.
pub fn background(ctx: &egui::Context) {
    let rect = ctx.content_rect();
    let mut mesh = egui::Mesh::default();
    let top = vertex(&mut mesh, rect.left_top(), theme::BG_TOP);
    let top_r = vertex(&mut mesh, rect.right_top(), theme::BG_TOP);
    let bot_r = vertex(&mut mesh, rect.right_bottom(), theme::BG_BOTTOM);
    let bot = vertex(&mut mesh, rect.left_bottom(), theme::BG_BOTTOM);
    mesh.add_triangle(top, top_r, bot_r);
    mesh.add_triangle(top, bot_r, bot);
    ctx.layer_painter(egui::LayerId::background())
        .add(egui::Shape::mesh(mesh));
}

pub fn card<R>(ui: &mut Ui, title: &str, hint: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    theme::card_frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (mark, _) = ui.allocate_exact_size(vec2(3.0, 11.0), Sense::hover());
                ui.painter().rect_filled(mark, CornerRadius::same(2), theme::ACCENT);
                ui.label(
                    egui::RichText::new(title)
                        .font(font(theme::SIZE_SMALL))
                        .color(theme::DIM),
                );
                if !hint.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(hint)
                                .font(font(theme::SIZE_TINY))
                                .color(theme::FAINT),
                        );
                    });
                }
            });
            ui.add_space(8.0);
            add(ui)
        })
        .inner
}

pub fn fader(ui: &mut Ui, value: &mut f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, height), Sense::click_and_drag());
    if let Some(p) = response.interact_pointer_pos() {
        let t = ((rect.bottom() - 4.0 - p.y) / (rect.height() - 8.0)).clamp(0.0, 1.0);
        *value = (t * 100.0).round();
    }

    let painter = ui.painter();
    let cx = rect.center().x;
    let track = Rect::from_min_max(
        pos2(cx - 2.5, rect.top() + 4.0),
        pos2(cx + 2.5, rect.bottom() - 4.0),
    );
    painter.rect_filled(track, CornerRadius::same(3), theme::BG_BOTTOM);
    painter.rect_stroke(
        track,
        CornerRadius::same(3),
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );

    let frac = (*value / 100.0).clamp(0.0, 1.0);
    let top = track.bottom() - frac * track.height();
    if frac > 0.0 {
        let filled = Rect::from_min_max(pos2(track.left(), top), track.max);
        painter.rect_filled(filled, CornerRadius::same(3), theme::ACCENT.gamma_multiply(0.55));
    }

    let hot = response.hovered() || response.dragged();
    let handle = Rect::from_center_size(pos2(cx, top), vec2(24.0, 8.0));
    painter.rect_filled(
        handle,
        CornerRadius::same(4),
        if hot { theme::TEXT } else { theme::SURFACE_HI },
    );
    painter.rect_stroke(
        handle,
        CornerRadius::same(4),
        Stroke::new(1.0, if hot { theme::TEXT } else { theme::LINE_HI }),
        StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_center_size(handle.center(), vec2(12.0, 2.0)),
        CornerRadius::same(1),
        if hot { theme::BG_BOTTOM } else { theme::DIM },
    );
    response
}

pub fn slider_w(ui: &mut Ui, value: &mut f32, min: f32, max: f32, width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 22.0), Sense::click_and_drag());
    if let Some(p) = response.interact_pointer_pos() {
        let t = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        *value = (min + t * (max - min)).round();
    }

    let painter = ui.painter();
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 5.0));
    painter.rect_filled(track, CornerRadius::same(3), theme::BG_BOTTOM);
    painter.rect_stroke(
        track,
        CornerRadius::same(3),
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );

    let frac = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let x = track.left() + frac * track.width();
    if frac > 0.0 {
        let filled = Rect::from_min_max(track.left_top(), pos2(x, track.bottom()));
        painter.rect_filled(filled, CornerRadius::same(3), theme::ACCENT.gamma_multiply(0.6));
    }

    let hot = response.hovered() || response.dragged();
    let center = pos2(x, rect.center().y);
    painter.circle_filled(center, 8.0, theme::ACCENT.gamma_multiply(if hot { 0.28 } else { 0.16 }));
    painter.circle_filled(center, 4.5, if hot { theme::TEXT } else { theme::ACCENT });
    response
}

pub fn meter_row(ui: &mut Ui, label: &str, db: f32, hold: &mut f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let painter = ui.painter();
    painter.text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font(theme::SIZE_TINY),
        theme::DIM,
    );

    let bar = Rect::from_min_max(
        pos2(rect.left() + 34.0, rect.center().y - 5.0),
        pos2(rect.right() - 62.0, rect.center().y + 5.0),
    );
    painter.rect_filled(bar, CornerRadius::same(3), theme::BG_BOTTOM);
    painter.rect_stroke(
        bar,
        CornerRadius::same(3),
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );

    let frac = |v: f32| ((v + 60.0) / 60.0).clamp(0.0, 1.0);
    let f = frac(db);
    let color = if db > -1.0 {
        theme::DANGER
    } else if db > -6.0 {
        theme::WARN
    } else {
        theme::ACCENT
    };
    if f > 0.0 {
        let filled = Rect::from_min_max(bar.min, pos2(bar.left() + f * bar.width(), bar.bottom()));
        painter.rect_filled(filled, CornerRadius::same(3), color);
        painter.rect_filled(
            Rect::from_min_max(
                pos2(filled.left(), filled.top() - 2.0),
                pos2(filled.right(), filled.bottom() + 2.0),
            ),
            CornerRadius::same(4),
            color.gamma_multiply(0.16),
        );
    }

    *hold = (*hold - 0.35).max(db).clamp(-60.0, 0.0);
    if *hold > -59.5 {
        let hx = bar.left() + frac(*hold) * bar.width();
        painter.rect_filled(
            Rect::from_min_max(pos2(hx - 1.0, bar.top() - 2.0), pos2(hx + 1.0, bar.bottom() + 2.0)),
            CornerRadius::ZERO,
            theme::TEXT.gamma_multiply(0.85),
        );
    }

    let text = if db <= -59.5 {
        "-inf".to_owned()
    } else {
        format!("{db:+.1}")
    };
    painter.text(
        pos2(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        text,
        font(theme::SIZE_SMALL),
        if db > -1.0 { theme::DANGER } else { theme::TEXT },
    );
    painter.text(
        pos2(rect.right() - 42.0, rect.center().y),
        Align2::RIGHT_CENTER,
        "dB",
        font(theme::SIZE_TINY),
        theme::FAINT,
    );
}

pub fn toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(34.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let painter = ui.painter();
    let pill = Rect::from_center_size(rect.center(), vec2(34.0, 18.0));
    let accent = if response.hovered() {
        theme::ACCENT
    } else {
        theme::ACCENT.gamma_multiply(0.82)
    };
    painter.rect_filled(pill, CornerRadius::same(9), if *on { accent } else { theme::BG_BOTTOM });
    if !*on {
        painter.rect_stroke(
            pill,
            CornerRadius::same(9),
            Stroke::new(1.0, theme::LINE_HI),
            StrokeKind::Inside,
        );
    }
    let knob_x = if *on { pill.right() - 9.0 } else { pill.left() + 9.0 };
    painter.circle_filled(
        pos2(knob_x, pill.center().y),
        6.0,
        if *on { theme::BG_BOTTOM } else { theme::DIM },
    );
    response
}

/// Settings-page switch: cyan when on, dark grey when off.
pub fn cyan_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool(response.id, *on);
    let painter = ui.painter();
    let off = if response.hovered() {
        theme::SWITCH_OFF.gamma_multiply(1.25)
    } else {
        theme::SWITCH_OFF
    };
    let lerp = |a: Color32, b: Color32| {
        let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
        Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
    };
    painter.rect_filled(rect, CornerRadius::same(11), lerp(off, theme::CYAN));
    let x = rect.left() + 11.0 + (rect.width() - 22.0) * t;
    painter.circle_filled(pos2(x, rect.center().y), 8.0, theme::WHITE);
    response
}

/// Tab heading with an underline when selected.
pub fn tab(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font(theme::SIZE_BODY), theme::TEXT);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 24.0, 30.0), Sense::click());
    let painter = ui.painter();
    let color = if selected {
        theme::WHITE
    } else if response.hovered() {
        theme::TEXT
    } else {
        theme::DIM
    };
    painter.text(
        rect.center() - vec2(0.0, 2.0),
        Align2::CENTER_CENTER,
        text,
        font(theme::SIZE_BODY),
        color,
    );
    if selected {
        let line = Rect::from_min_max(
            pos2(rect.left() + 8.0, rect.bottom() - 3.0),
            pos2(rect.right() - 8.0, rect.bottom() - 1.0),
        );
        painter.rect_filled(line, CornerRadius::same(1), theme::CYAN);
    }
    response
}

/// Collapsible section header with an arrow (▶ closed, ▼ open).
pub fn section_toggle(ui: &mut Ui, title: &str, open: &mut bool) -> Response {
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if response.clicked() {
        *open = !*open;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool(response.id, *open);
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), theme::SURFACE_HI);
    }
    // Arrow: rotate a right-pointing triangle by up to 90 degrees.
    let c = pos2(rect.left() + 12.0, rect.center().y);
    let angle = t * std::f32::consts::FRAC_PI_2;
    let rot = |x: f32, y: f32| {
        let (s, co) = angle.sin_cos();
        pos2(c.x + x * co - y * s, c.y + x * s + y * co)
    };
    painter.add(egui::Shape::convex_polygon(
        vec![rot(-3.5, -5.0), rot(4.5, 0.0), rot(-3.5, 5.0)],
        theme::WHITE,
        Stroke::NONE,
    ));
    painter.text(
        pos2(rect.left() + 26.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        font(theme::SIZE_BODY),
        theme::WHITE,
    );
    response
}

fn mouse_glyph(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let body = Rect::from_center_size(center, vec2(10.0, 15.0));
    let stroke = Stroke::new(1.4, color);
    painter.rect_stroke(body, CornerRadius::same(5), stroke, StrokeKind::Inside);
    painter.line_segment(
        [pos2(center.x, body.top() + 1.5), pos2(center.x, body.top() + 5.5)],
        stroke,
    );
    painter.line_segment(
        [pos2(body.left() + 1.0, body.top() + 6.0), pos2(body.right() - 1.0, body.top() + 6.0)],
        Stroke::new(1.0, color.gamma_multiply(0.6)),
    );
}

/// Keybind button: shows the bound key, a mouse icon for mouse buttons, or a
/// waiting prompt while capturing.
pub fn keybind_button(ui: &mut Ui, text: &str, mouse: bool, waiting: bool, width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let painter = ui.painter();
    let hover = response.hovered();
    let border = if waiting {
        theme::CYAN
    } else if hover {
        theme::LINE_HI
    } else {
        theme::LINE
    };
    painter.rect_filled(
        rect,
        CornerRadius::same(6),
        if waiting { theme::CYAN.gamma_multiply(0.12) } else { theme::BG_BOTTOM },
    );
    painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, border), StrokeKind::Inside);
    let color = if waiting { theme::CYAN } else { theme::WHITE };
    if waiting {
        painter.text(rect.center(), Align2::CENTER_CENTER, text, font(theme::SIZE_SMALL), color);
    } else if mouse {
        let galley = painter.layout_no_wrap(text.to_owned(), font(theme::SIZE_SMALL), color);
        let total = 10.0 + 8.0 + galley.size().x;
        let left = rect.center().x - total / 2.0;
        mouse_glyph(painter, pos2(left + 5.0, rect.center().y), color);
        painter.text(
            pos2(left + 18.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            font(theme::SIZE_SMALL),
            color,
        );
    } else {
        painter.text(rect.center(), Align2::CENTER_CENTER, text, font(theme::SIZE_SMALL), color);
    }
    response
}

pub fn chip(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font(theme::SIZE_SMALL), theme::TEXT);
    let size = vec2(galley.size().x + 22.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    let hover = response.hovered();
    let fill = if selected {
        theme::ACCENT.gamma_multiply(0.16)
    } else if hover {
        theme::SURFACE_HI
    } else {
        theme::BG_BOTTOM
    };
    painter.rect_filled(rect, CornerRadius::same(12), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(
            1.0,
            if selected {
                theme::ACCENT
            } else if hover {
                theme::LINE_HI
            } else {
                theme::LINE
            },
        ),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font(theme::SIZE_SMALL),
        if selected { theme::ACCENT } else { theme::DIM },
    );
    response
}

pub fn big_button(ui: &mut Ui, text: &str, active: bool, danger: bool, width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 38.0), Sense::click());
    let base = if danger { theme::DANGER } else { theme::ACCENT };
    let hover = response.hovered();
    let painter = ui.painter();
    let fill = if active {
        base.gamma_multiply(if hover { 0.34 } else { 0.22 })
    } else if hover {
        theme::SURFACE_HI
    } else {
        theme::BG_BOTTOM
    };
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, if active || hover { base } else { theme::LINE_HI }),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font(theme::SIZE_BODY),
        if active { base } else { theme::DIM },
    );
    response
}

pub fn status_pill(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font(theme::SIZE_SMALL), color);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 34.0, 26.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(13), color.gamma_multiply(0.12));
    painter.rect_stroke(
        rect,
        CornerRadius::same(13),
        Stroke::new(1.0, color.gamma_multiply(0.55)),
        StrokeKind::Inside,
    );
    painter.circle_filled(pos2(rect.left() + 12.0, rect.center().y), 3.5, color);
    painter.text(
        pos2(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font(theme::SIZE_SMALL),
        color,
    );
}

pub fn eq_curve(ui: &mut Ui, bass: f32, middle: f32, treble: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();

    painter.rect_filled(rect, CornerRadius::same(6), theme::BG_BOTTOM);
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );

    let rate = RATE as f32;
    let db = [
        slider_to_db(bass),
        slider_to_db(middle),
        slider_to_db(treble),
    ];
    let bands = [
        Coeffs::low_shelf(rate, BASS_HZ, db[0]),
        Coeffs::peaking(rate, MIDDLE_HZ, MIDDLE_Q, db[1]),
        Coeffs::high_shelf(rate, TREBLE_HZ, db[2]),
    ];

    const F_LO: f32 = 30.0;
    const F_HI: f32 = 16_000.0;
    let x_of = |f: f32| {
        let t = (f.log10() - F_LO.log10()) / (F_HI.log10() - F_LO.log10());
        rect.left() + 8.0 + t * (rect.width() - 16.0)
    };
    let y_of = |g: f32| rect.center().y - (g / 12.0) * (rect.height() * 0.5 - 10.0);

    for g in [-12.0f32, -6.0, 0.0, 6.0, 12.0] {
        let y = y_of(g);
        let c = if g == 0.0 { theme::LINE_HI } else { theme::LINE };
        painter.line_segment(
            [pos2(rect.left() + 1.0, y), pos2(rect.right() - 1.0, y)],
            Stroke::new(1.0, c),
        );
    }
    for (f, label) in [(BASS_HZ, "150"), (MIDDLE_HZ, "1k"), (TREBLE_HZ, "4k")] {
        let x = x_of(f);
        painter.line_segment(
            [pos2(x, rect.top() + 3.0), pos2(x, rect.bottom() - 3.0)],
            Stroke::new(1.0, theme::LINE.gamma_multiply(0.7)),
        );
        painter.text(
            pos2(x, rect.bottom() - 3.0),
            Align2::CENTER_BOTTOM,
            label,
            font(theme::SIZE_TINY),
            theme::FAINT,
        );
    }

    let columns = (rect.width() as usize).clamp(32, 512);
    let mut points = Vec::with_capacity(columns);
    for i in 0..columns {
        let t = i as f32 / (columns - 1) as f32;
        let f = 10f32.powf(F_LO.log10() + t * (F_HI.log10() - F_LO.log10()));
        let g: f32 = bands.iter().map(|b| b.magnitude_db(f, rate)).sum();
        points.push(pos2(x_of(f), y_of(g.clamp(-12.0, 12.0))));
    }

    let base = y_of(0.0);
    let mut mesh = egui::Mesh::default();
    let fill = theme::ACCENT.gamma_multiply(0.16);
    for w in points.windows(2) {
        let i0 = vertex(&mut mesh, w[0], fill);
        let i1 = vertex(&mut mesh, w[1], fill);
        let i2 = vertex(&mut mesh, pos2(w[1].x, base), fill);
        let i3 = vertex(&mut mesh, pos2(w[0].x, base), fill);
        mesh.add_triangle(i0, i1, i2);
        mesh.add_triangle(i0, i2, i3);
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.add(egui::Shape::line(points, Stroke::new(1.6, theme::ACCENT)));

    painter.text(
        pos2(rect.right() - 6.0, rect.top() + 4.0),
        Align2::RIGHT_TOP,
        "+12 dB",
        font(theme::SIZE_TINY),
        theme::FAINT,
    );
    painter.text(
        pos2(rect.right() - 6.0, rect.bottom() - 4.0),
        Align2::RIGHT_BOTTOM,
        "-12 dB",
        font(theme::SIZE_TINY),
        theme::FAINT,
    );
}

pub fn window_icon() -> egui::IconData {
    if let Some((rgba, width, height)) = crate::appicon::rgba(64) {
        return egui::IconData { rgba, width, height };
    }
    const W: u32 = 32;
    let mut rgba = vec![0u8; (W * W * 4) as usize];
    let mut put = |x: u32, y: u32, a: u8| {
        if x < W && y < W {
            let i = ((y * W + x) * 4) as usize;
            rgba[i] = 0x5E;
            rgba[i + 1] = 0xC8;
            rgba[i + 2] = 0xFF;
            rgba[i + 3] = a;
        }
    };
    for y in 5..=17 {
        for x in 12..=19 {
            let edge = x == 12 || x == 19 || y == 5 || y == 17;
            put(x, y, if edge { 255 } else { 90 });
        }
    }
    for y in 18..=22 {
        for x in 15..=16 {
            put(x, y, 255);
        }
    }
    for x in 9..=22 {
        put(x, 23, 255);
        put(x, 24, 255);
    }
    egui::IconData {
        rgba,
        width: W,
        height: W,
    }
}
