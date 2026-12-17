//! Every colour, size and font the window uses.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontFamily, FontId, Margin, Stroke, TextStyle, Vec2,
    epaint::text::{FontInsert, FontPriority, InsertFontFamily},
};

pub const BG_TOP: Color32 = Color32::from_rgb(0x0C, 0x11, 0x19);
pub const BG_BOTTOM: Color32 = Color32::from_rgb(0x07, 0x09, 0x0D);
pub const SURFACE: Color32 = Color32::from_rgb(0x10, 0x15, 0x1D);
pub const SURFACE_HI: Color32 = Color32::from_rgb(0x18, 0x1F, 0x2A);
pub const LINE: Color32 = Color32::from_rgb(0x1E, 0x26, 0x32);
pub const LINE_HI: Color32 = Color32::from_rgb(0x2C, 0x38, 0x48);
pub const TEXT: Color32 = Color32::from_rgb(0xE3, 0xEA, 0xF4);
pub const DIM: Color32 = Color32::from_rgb(0x64, 0x71, 0x83);
pub const FAINT: Color32 = Color32::from_rgb(0x3A, 0x45, 0x55);
pub const ACCENT: Color32 = Color32::from_rgb(0x5E, 0xC8, 0xFF);
pub const ACCENT_DEEP: Color32 = Color32::from_rgb(0x1D, 0x4E, 0x6B);
pub const OK: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x9B);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xC8, 0x57);
pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x5F, 0x6D);

// Settings tab
pub const CYAN: Color32 = Color32::from_rgb(0x00, 0xE5, 0xFF);
pub const SWITCH_OFF: Color32 = Color32::from_rgb(0x3A, 0x3F, 0x47);
pub const WHITE: Color32 = Color32::from_rgb(0xF5, 0xF7, 0xFA);
pub const DESC: Color32 = Color32::from_rgb(0x8A, 0x94, 0xA3);

pub const FONT_NAME: &str = "jetbrains-mono";
const FONT_BYTES: &[u8] = include_bytes!("../../assets/JetBrainsMono-Regular.ttf");

pub const SIZE_TINY: f32 = 10.0;
pub const SIZE_SMALL: f32 = 11.0;
pub const SIZE_BODY: f32 = 12.5;
pub const SIZE_TITLE: f32 = 18.0;

pub const WINDOW_SIZE: [f32; 2] = [600.0, 840.0];
pub const MIN_WINDOW_SIZE: [f32; 2] = [520.0, 660.0];

pub const CARD_PAD: i8 = 10;
pub const CARD_RADIUS: u8 = 10;
pub const SECTION_GAP: f32 = 6.0;

pub fn apply(ctx: &egui::Context) {
    ctx.add_font(FontInsert::new(
        FONT_NAME,
        FontData::from_static(FONT_BYTES),
        vec![
            InsertFontFamily {
                family: FontFamily::Monospace,
                priority: FontPriority::Highest,
            },
            InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Highest,
            },
        ],
    ));

    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::monospace(SIZE_SMALL)),
            (TextStyle::Body, FontId::monospace(SIZE_BODY)),
            (TextStyle::Button, FontId::monospace(SIZE_BODY)),
            (TextStyle::Monospace, FontId::monospace(SIZE_BODY)),
            (TextStyle::Heading, FontId::monospace(SIZE_TITLE)),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.slider_width = 160.0;

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(TEXT);
        v.panel_fill = Color32::TRANSPARENT;
        v.window_fill = SURFACE;
        v.extreme_bg_color = BG_BOTTOM;
        v.faint_bg_color = SURFACE_HI;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.3);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
        v.menu_corner_radius = CornerRadius::same(8);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(6);
            w.bg_fill = SURFACE_HI;
            w.weak_bg_fill = SURFACE_HI;
            w.fg_stroke = Stroke::new(1.0, TEXT);
            w.bg_stroke = Stroke::new(1.0, LINE);
        }
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, DIM);
        v.widgets.hovered.bg_fill = LINE;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, LINE_HI);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.active.bg_fill = ACCENT_DEEP;
        v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        v.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT);
    });
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(CARD_PAD))
}
