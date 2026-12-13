use crate::theme::ThemeMode;
use egui::{Color32, ColorImage, IconData, Painter, Pos2, Stroke, TextureHandle, TextureOptions, Vec2};
use std::f32::consts::TAU;

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/logo.png");
const BRAND_DARK_PNG: &[u8] = include_bytes!("../assets/brand_dark.png");
const BRAND_LIGHT_PNG: &[u8] = include_bytes!("../assets/brand_light.png");

/// Theme-aware pre-scaled high-DPI wordmark + titlebar icon textures (`ThisUninstaller` Trash-Bin U).
pub struct BrandTextures {
    pub dark: TextureHandle,
    pub light: TextureHandle,
    pub app_icon: TextureHandle,
    pub aspect_ratio: f32,
}

impl BrandTextures {
    pub fn for_theme(&self, mode: ThemeMode) -> &TextureHandle {
        match mode {
            ThemeMode::Dark => &self.dark,
            ThemeMode::Light => &self.light,
        }
    }
}

/// Decodes the embedded standalone Trash-Bin `U` PNG into `egui::IconData` for the window/taskbar icon.
pub fn generate_window_icon() -> IconData {
    if let Ok(img) = image::load_from_memory(APP_ICON_PNG) {
        let rgba = img.to_rgba8();
        return IconData {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
        };
    }
    IconData {
        rgba: vec![0; 16 * 16 * 4],
        width: 16,
        height: 16,
    }
}

/// Uploads the embedded theme-aware Trash-Bin `U` brand wordmarks and icon as crisp `egui` textures.
pub fn load_brand_textures(ctx: &egui::Context) -> Option<BrandTextures> {
    let dark_img = image::load_from_memory(BRAND_DARK_PNG).ok()?.to_rgba8();
    let light_img = image::load_from_memory(BRAND_LIGHT_PNG).ok()?.to_rgba8();
    let icon_img = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let aspect_ratio = dark_img.width() as f32 / dark_img.height().max(1) as f32;

    let dark_ci = ColorImage::from_rgba_unmultiplied(
        [dark_img.width() as usize, dark_img.height() as usize],
        dark_img.as_raw(),
    );
    let light_ci = ColorImage::from_rgba_unmultiplied(
        [light_img.width() as usize, light_img.height() as usize],
        light_img.as_raw(),
    );
    let icon_ci = ColorImage::from_rgba_unmultiplied(
        [icon_img.width() as usize, icon_img.height() as usize],
        icon_img.as_raw(),
    );

    let opts = TextureOptions {
        magnification: egui::TextureFilter::Linear,
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::ClampToEdge,
        mipmap_mode: Some(egui::TextureFilter::Linear),
    };

    Some(BrandTextures {
        dark: ctx.load_texture("brand_wordmark_dark", dark_ci, opts),
        light: ctx.load_texture("brand_wordmark_light", light_ci, opts),
        app_icon: ctx.load_texture("brand_app_icon", icon_ci, opts),
        aspect_ratio,
    })
}

/// Magnifying glass icon for the search field.
pub fn paint_search_icon(painter: &Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    let lens = Pos2::new(center.x - 1.2, center.y - 1.2);
    painter.circle_stroke(lens, 4.0, s);
    painter.line_segment(
        [
            Pos2::new(lens.x + 2.9, lens.y + 2.9),
            Pos2::new(lens.x + 6.0, lens.y + 6.0),
        ],
        s,
    );
}

/// Circular refresh arrow icon.
pub fn paint_refresh_icon(painter: &Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.35_f32, color);
    let r = 5.2;
    let segs = 14;
    let start = -0.35_f32;
    let span = TAU * 0.78;
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let a = start + span * (i as f32 / segs as f32);
        pts.push(Pos2::new(center.x + r * a.cos(), center.y + r * a.sin()));
    }
    painter.add(egui::Shape::line(pts, s));

    let tip = Pos2::new(center.x + r * start.cos(), center.y + r * start.sin());
    painter.line_segment([tip, Pos2::new(tip.x - 3.0, tip.y - 0.8)], s);
    painter.line_segment([tip, Pos2::new(tip.x - 0.2, tip.y - 3.3)], s);
}

/// Install Monitor target / pulse icon.
pub fn paint_monitor_icon(painter: &Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    painter.circle_stroke(center, 5.4, s);
    painter.circle_filled(center, 2.0, color);
}

/// Crosshair / target picker icon for uninstalling any `.exe`, `.lnk`, or folder.
pub fn paint_target_icon(painter: &Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    painter.circle_stroke(center, 4.1, s);
    // Four short crosshair ticks
    painter.line_segment([Pos2::new(center.x, center.y - 6.4), Pos2::new(center.x, center.y - 2.6)], s);
    painter.line_segment([Pos2::new(center.x, center.y + 2.6), Pos2::new(center.x, center.y + 6.4)], s);
    painter.line_segment([Pos2::new(center.x - 6.4, center.y), Pos2::new(center.x - 2.6, center.y)], s);
    painter.line_segment([Pos2::new(center.x + 2.6, center.y), Pos2::new(center.x + 6.4, center.y)], s);
}

/// Export tray + upward arrow icon.
pub fn paint_export_icon(painter: &Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    painter.line_segment(
        [
            Pos2::new(center.x, center.y - 5.2),
            Pos2::new(center.x, center.y + 1.8),
        ],
        s,
    );
    painter.line_segment(
        [
            Pos2::new(center.x - 3.0, center.y - 2.3),
            Pos2::new(center.x, center.y - 5.3),
        ],
        s,
    );
    painter.line_segment(
        [
            Pos2::new(center.x + 3.0, center.y - 2.3),
            Pos2::new(center.x, center.y - 5.3),
        ],
        s,
    );
    let pts = vec![
        Pos2::new(center.x - 5.0, center.y + 1.8),
        Pos2::new(center.x - 5.0, center.y + 4.8),
        Pos2::new(center.x + 5.0, center.y + 4.8),
        Pos2::new(center.x + 5.0, center.y + 1.8),
    ];
    painter.add(egui::Shape::line(pts, s));
}

/// Sun (in dark mode -> switch to light) or crescent moon (in light mode -> switch to dark).
pub fn paint_theme_icon(painter: &Painter, center: Pos2, mode: ThemeMode, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    match mode {
        ThemeMode::Dark => {
            painter.circle_stroke(center, 2.7, s);
            for i in 0..8 {
                let a = (i as f32) * (TAU / 8.0);
                let p0 = Pos2::new(center.x + 4.3 * a.cos(), center.y + 4.3 * a.sin());
                let p1 = Pos2::new(center.x + 5.8 * a.cos(), center.y + 5.8 * a.sin());
                painter.line_segment([p0, p1], s);
            }
        }
        ThemeMode::Light => {
            let segs = 12;
            let mut pts = Vec::with_capacity(segs + 1);
            for i in 0..=segs {
                let a = 0.55 + (TAU * 0.62) * (i as f32 / segs as f32);
                pts.push(Pos2::new(center.x + 5.0 * a.cos(), center.y + 5.0 * a.sin()));
            }
            let first = pts.first().copied();
            let last = pts.last().copied();
            painter.add(egui::Shape::line(pts, s));
            if let (Some(first), Some(last)) = (first, last) {
                let mid = Pos2::new(center.x + 1.2, center.y - 1.2);
                painter.add(egui::Shape::line(vec![last, mid, first], s));
            }
        }
    }
}

/// Sliders / Settings icon with optional tiny emerald dot when Jev is active.
pub fn paint_settings_icon(
    painter: &Painter,
    center: Pos2,
    color: Color32,
    active_dot: Option<Color32>,
) {
    let s = Stroke::new(1.3_f32, color);
    let rows = [(-3.6_f32, -1.8_f32), (0.0_f32, 2.2_f32), (3.6_f32, -0.8_f32)];
    for (dy, knob_x) in rows {
        let y = center.y + dy;
        painter.line_segment([Pos2::new(center.x - 5.5, y), Pos2::new(center.x + 5.5, y)], s);
        painter.circle_filled(Pos2::new(center.x + knob_x, y), 1.7, color);
    }
    if let Some(dot) = active_dot {
        painter.circle_filled(center + Vec2::new(6.2, -6.2), 2.3, dot);
    }
}
