use eframe::egui;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Pos2, Rect, Stroke, Vec2};
use std::sync::Arc;

/// VS Code / Antigravity Modern Dark palette (matching RenoviceStudio).
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(24, 24, 24);
pub const BG_EDITOR: Color32 = Color32::from_rgb(31, 31, 31);
pub const BG_PANEL: Color32 = Color32::from_rgb(24, 24, 24);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(37, 37, 38);
pub const BG_HOVER: Color32 = Color32::from_rgb(42, 45, 46);
pub const BG_ACTIVE_ROW: Color32 = Color32::from_rgb(55, 55, 61);

pub const BORDER: Color32 = Color32::from_rgb(43, 43, 43);
pub const INDENT_GUIDE: Color32 = Color32::from_rgb(50, 50, 54);
pub const ACCENT_BLUE: Color32 = Color32::from_rgb(0, 122, 204);
pub const ACCENT_BLUE_DIM: Color32 = Color32::from_rgb(14, 99, 156);
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(78, 201, 176);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(229, 170, 82);
pub const ACCENT_RED: Color32 = Color32::from_rgb(241, 76, 76);

pub const ICON_FOLDER: Color32 = Color32::from_rgb(156, 163, 175);
pub const ICON_FOLDER_OPEN: Color32 = Color32::from_rgb(196, 202, 212);
pub const ICON_SCRIPT: Color32 = Color32::from_rgb(86, 156, 214);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(204, 204, 204);
pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(240, 240, 240);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(138, 138, 144);

pub fn font_ui(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from("semibold")))
}

fn load_system_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let try_load = |path: &str| -> Option<Arc<FontData>> {
        std::fs::read(path).ok().map(|b| Arc::new(FontData::from_owned(b)))
    };

    if let Some(segoe) = try_load(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert("segoe_ui".into(), segoe);
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".into());
    }

    if let Some(sb) = try_load(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts.font_data.insert("segoe_sb".into(), sb);
        fonts.families.insert(
            FontFamily::Name(Arc::from("semibold")),
            vec!["segoe_sb".into(), "segoe_ui".into()],
        );
    } else {
        fonts.families.insert(
            FontFamily::Name(Arc::from("semibold")),
            fonts
                .families
                .get(&FontFamily::Proportional)
                .cloned()
                .unwrap_or_default(),
        );
    }

    if let Some(mono) = try_load(r"C:\Windows\Fonts\CascadiaMono.ttf")
        .or_else(|| try_load(r"C:\Windows\Fonts\consola.ttf"))
    {
        fonts.font_data.insert("code_mono".into(), mono);
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "code_mono".into());
    }

    ctx.set_fonts(fonts);
}

pub fn apply_ide_theme(ctx: &egui::Context) {
    load_system_fonts(ctx);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 3.5);
    style.spacing.window_margin = Margin::same(6);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.menu_spacing = 2.0;

    let mut scroll = egui::style::ScrollStyle::solid();
    scroll.bar_width = 7.0;
    scroll.handle_min_length = 28.0;
    scroll.bar_inner_margin = 2.0;
    scroll.bar_outer_margin = 1.0;
    scroll.foreground_color = false;
    style.spacing.scroll = scroll;

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_EDITOR;
    v.window_fill = Color32::from_rgb(30, 30, 32);
    v.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(54, 54, 58));
    v.extreme_bg_color = Color32::from_rgb(20, 20, 22);
    v.faint_bg_color = BG_SIDEBAR;
    v.selection.bg_fill = Color32::from_rgb(54, 54, 60);
    v.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(112, 112, 122));

    v.widgets.noninteractive.bg_fill = Color32::from_rgb(54, 54, 60);
    v.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(3);

    v.widgets.inactive.bg_fill = Color32::from_rgb(60, 60, 66);
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(50, 50, 54));
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = CornerRadius::same(3);

    v.widgets.hovered.bg_fill = Color32::from_rgb(84, 84, 92);
    v.widgets.hovered.weak_bg_fill = BG_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(76, 76, 84));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    v.widgets.hovered.corner_radius = CornerRadius::same(3);

    v.widgets.active.bg_fill = Color32::from_rgb(104, 104, 114);
    v.widgets.active.weak_bg_fill = BG_ACTIVE_ROW;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(96, 96, 106));
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    v.widgets.active.corner_radius = CornerRadius::same(3);

    v.widgets.open.bg_fill = BG_HOVER;
    v.widgets.open.weak_bg_fill = BG_HOVER;
    v.widgets.open.bg_stroke = Stroke::NONE;
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    v.widgets.open.corner_radius = CornerRadius::same(3);

    style.visuals = v;
    ctx.set_style(style);
}

pub fn paint_chevron(painter: &egui::Painter, center: Pos2, open: bool, color: Color32) {
    let s = Stroke::new(1.4_f32, color);
    if open {
        let pts = vec![
            Pos2::new(center.x - 3.5, center.y - 1.8),
            Pos2::new(center.x, center.y + 2.2),
            Pos2::new(center.x + 3.5, center.y - 1.8),
        ];
        painter.add(egui::Shape::line(pts, s));
    } else {
        let pts = vec![
            Pos2::new(center.x - 1.8, center.y - 3.5),
            Pos2::new(center.x + 2.2, center.y),
            Pos2::new(center.x - 1.8, center.y + 3.5),
        ];
        painter.add(egui::Shape::line(pts, s));
    }
}

pub fn paint_folder_icon(painter: &egui::Painter, left_center: Pos2, open: bool, color: Color32) {
    let s = Stroke::new(1.15_f32, color);
    let x = left_center.x;
    let y = left_center.y - 5.0;
    let body = Rect::from_min_size(Pos2::new(x, y + 2.0), Vec2::new(12.0, 8.0));
    let tab = Rect::from_min_size(Pos2::new(x, y), Vec2::new(5.5, 2.5));
    painter.rect_stroke(tab, 1.0, s, egui::StrokeKind::Inside);
    if open {
        painter.rect_filled(body, 1.0, color.linear_multiply(0.18));
        painter.rect_stroke(body, 1.0, s, egui::StrokeKind::Inside);
        painter.line_segment(
            [Pos2::new(x + 1.0, y + 4.8), Pos2::new(x + 11.0, y + 4.8)],
            Stroke::new(1.0_f32, color),
        );
    } else {
        painter.rect_stroke(body, 1.0, s, egui::StrokeKind::Inside);
    }
}

pub fn paint_script_icon(painter: &egui::Painter, left_center: Pos2, color: Color32) {
    let x = left_center.x + 1.0;
    let y = left_center.y - 5.5;
    let s = Stroke::new(1.1_f32, color);
    let outline = vec![
        Pos2::new(x, y),
        Pos2::new(x + 6.5, y),
        Pos2::new(x + 9.5, y + 3.0),
        Pos2::new(x + 9.5, y + 11.0),
        Pos2::new(x, y + 11.0),
        Pos2::new(x, y),
    ];
    painter.add(egui::Shape::line(outline, s));
    painter.add(egui::Shape::line(
        vec![
            Pos2::new(x + 6.5, y),
            Pos2::new(x + 6.5, y + 3.0),
            Pos2::new(x + 9.5, y + 3.0),
        ],
        Stroke::new(1.0_f32, color),
    ));
    painter.line_segment(
        [Pos2::new(x + 2.2, y + 5.8), Pos2::new(x + 7.2, y + 5.8)],
        Stroke::new(1.0_f32, color.linear_multiply(0.85)),
    );
    painter.line_segment(
        [Pos2::new(x + 2.2, y + 8.2), Pos2::new(x + 6.0, y + 8.2)],
        Stroke::new(1.0_f32, color.linear_multiply(0.65)),
    );
}

pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).font(font_semibold(12.0)).color(Color32::WHITE))
            .fill(ACCENT_BLUE_DIM)
            .stroke(Stroke::new(1.0_f32, ACCENT_BLUE))
            .min_size(egui::vec2(0.0, 24.0))
            .corner_radius(CornerRadius::same(4)),
    )
}

pub fn subtle_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).font(font_ui(12.0)).color(TEXT_PRIMARY))
            .fill(BG_ELEVATED)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 56, 60)))
            .min_size(egui::vec2(0.0, 24.0))
            .corner_radius(CornerRadius::same(4)),
    )
}

pub fn segmented_tab(ui: &mut egui::Ui, active: bool, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .font(if active { font_semibold(11.5) } else { font_ui(11.5) })
                .color(if active { TEXT_BRIGHT } else { TEXT_MUTED }),
        )
        .fill(if active { BG_ACTIVE_ROW } else { Color32::TRANSPARENT })
        .stroke(if active {
            Stroke::new(1.0_f32, Color32::from_rgb(72, 72, 78))
        } else {
            Stroke::NONE
        })
        .min_size(egui::vec2(0.0, 22.0))
        .corner_radius(CornerRadius::same(4)),
    )
}
