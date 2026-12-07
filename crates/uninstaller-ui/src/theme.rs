use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, Style,
    TextStyle, Visuals,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uninstaller_core::RiskLevel;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// True-Black OLED dark palette and refined neutral light palette.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg_canvas: Color32,
    pub bg_titlebar: Color32,
    pub bg_chrome: Color32,
    pub bg_header: Color32,
    pub bg_elevated: Color32,
    pub bg_row_alt: Color32,
    pub bg_row_hover: Color32,
    pub bg_row_selected: Color32,
    pub bg_backdrop: Color32,
    pub window_border: Color32,
    pub border_hairline: Color32,
    pub border_subtle: Color32,
    pub border_focus: Color32,
    pub text_titlebar: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub selection_bar: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub success: Color32,
    pub success_soft: Color32,
    pub warning: Color32,
    pub warning_soft: Color32,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            // Pure true-black (#000000) OLED dark mode.
            ThemeMode::Dark => Self {
                bg_canvas: Color32::BLACK,
                bg_titlebar: Color32::from_rgb(17, 17, 20),
                bg_chrome: Color32::from_rgb(10, 10, 12),
                bg_header: Color32::from_rgb(13, 13, 16),
                bg_elevated: Color32::from_rgb(20, 20, 24),
                bg_row_alt: Color32::from_rgb(6, 6, 8),
                bg_row_hover: Color32::from_rgb(19, 19, 23),
                bg_row_selected: Color32::from_rgb(26, 26, 32),
                bg_backdrop: Color32::from_black_alpha(184),
                window_border: Color32::from_rgb(35, 35, 42),
                border_hairline: Color32::from_rgb(28, 28, 33),
                border_subtle: Color32::from_rgb(16, 16, 20),
                border_focus: Color32::from_rgb(76, 76, 86),
                text_titlebar: Color32::from_rgb(139, 139, 150),
                text_primary: Color32::from_rgb(242, 242, 245),
                text_secondary: Color32::from_rgb(160, 160, 170),
                text_muted: Color32::from_rgb(98, 98, 108),
                accent: Color32::from_rgb(96, 165, 250),
                accent_soft: Color32::from_rgba_unmultiplied(96, 165, 250, 26),
                selection_bar: Color32::from_rgb(242, 242, 245),
                danger: Color32::from_rgb(248, 113, 113),
                danger_soft: Color32::from_rgba_unmultiplied(248, 113, 113, 24),
                success: Color32::from_rgb(52, 211, 153),
                success_soft: Color32::from_rgba_unmultiplied(52, 211, 153, 22),
                warning: Color32::from_rgb(251, 191, 36),
                warning_soft: Color32::from_rgba_unmultiplied(251, 191, 36, 22),
            },
            // Calm, layered Windows 11 / Linear-style light mode.
            ThemeMode::Light => Self {
                bg_canvas: Color32::WHITE,
                bg_titlebar: Color32::from_rgb(236, 238, 242),
                bg_chrome: Color32::from_rgb(243, 244, 246),
                bg_header: Color32::from_rgb(248, 249, 251),
                bg_elevated: Color32::from_rgb(235, 237, 240),
                bg_row_alt: Color32::from_rgb(251, 252, 253),
                bg_row_hover: Color32::from_rgb(242, 245, 249),
                bg_row_selected: Color32::from_rgb(232, 240, 254),
                bg_backdrop: Color32::from_rgba_unmultiplied(15, 23, 42, 98),
                window_border: Color32::from_rgb(213, 217, 226),
                border_hairline: Color32::from_rgb(224, 227, 232),
                border_subtle: Color32::from_rgb(240, 242, 245),
                border_focus: Color32::from_rgb(156, 163, 175),
                text_titlebar: Color32::from_rgb(75, 85, 99),
                text_primary: Color32::from_rgb(17, 24, 39),
                text_secondary: Color32::from_rgb(75, 85, 99),
                text_muted: Color32::from_rgb(138, 146, 158),
                accent: Color32::from_rgb(37, 99, 235),
                accent_soft: Color32::from_rgba_unmultiplied(37, 99, 235, 20),
                selection_bar: Color32::from_rgb(37, 99, 235),
                danger: Color32::from_rgb(220, 38, 38),
                danger_soft: Color32::from_rgba_unmultiplied(220, 38, 38, 18),
                success: Color32::from_rgb(21, 128, 61),
                success_soft: Color32::from_rgba_unmultiplied(21, 128, 61, 18),
                warning: Color32::from_rgb(180, 83, 9),
                warning_soft: Color32::from_rgba_unmultiplied(180, 83, 9, 18),
            },
        }
    }

    pub fn risk_colors(&self, risk: RiskLevel) -> (Color32, Color32) {
        match risk {
            RiskLevel::Safe => (self.success, self.success_soft),
            RiskLevel::SharedComponent => (self.warning, self.warning_soft),
            RiskLevel::Uncertain => (self.accent, self.accent_soft),
            RiskLevel::SystemCritical => (self.danger, self.danger_soft),
        }
    }
}

/// Loads native Windows Segoe UI & Consolas fonts so the UI looks genuinely native.
pub fn install_system_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".into(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".into());
    }

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("consolas".into(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".into());
    }

    ctx.set_fonts(fonts);
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode) -> Palette {
    let p = Palette::for_mode(mode);
    let mut visuals = match mode {
        ThemeMode::Dark => Visuals::dark(),
        ThemeMode::Light => Visuals::light(),
    };

    visuals.panel_fill = p.bg_canvas;
    visuals.window_fill = p.bg_chrome;
    visuals.extreme_bg_color = p.bg_canvas;
    visuals.faint_bg_color = p.bg_row_alt;
    visuals.window_stroke = Stroke::new(1.0_f32, p.border_hairline);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: match mode {
            ThemeMode::Dark => Color32::from_black_alpha(180),
            ThemeMode::Light => Color32::from_rgba_unmultiplied(15, 23, 42, 32),
        },
    };
    visuals.window_shadow = visuals.popup_shadow;
    visuals.selection.bg_fill = p.bg_row_selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.border_focus);
    visuals.override_text_color = Some(p.text_primary);

    visuals.widgets.noninteractive.bg_fill = p.bg_chrome;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_hairline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_secondary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

    visuals.widgets.inactive.bg_fill = p.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border_hairline);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = p.bg_row_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_elevated;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_focus);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = p.bg_row_selected;
    visuals.widgets.active.weak_bg_fill = p.bg_row_selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.border_focus);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    let mut style = Style {
        visuals,
        ..Default::default()
    };

    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.window_margin = Margin::same(0);
    style.spacing.indent = 14.0;
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = true;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(12.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(12.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(11.5, FontFamily::Monospace),
    );

    ctx.set_style(style);
    p
}
