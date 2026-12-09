use crate::theme::Palette;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, ResizeDirection, Sense, Stroke,
    TextureHandle, Ui, Vec2, ViewportCommand,
};

pub const TITLEBAR_HEIGHT: f32 = 30.0;
const CONTROL_BTN_W: f32 = 42.0;
const RESIZE_BORDER: f32 = 5.0;

/// Renders the custom theme-matched Windows 11-style titlebar (`#111114` Dark / `#ECEEF2` Light)
/// with the Trash-Bin `U` app icon, drag-to-move, double-click maximize, and crisp vector window controls.
pub fn render_titlebar(
    ui: &mut Ui,
    app_icon: Option<&TextureHandle>,
    minimize_to_tray: bool,
    palette: &Palette,
) {
    let rect = ui.max_rect();
    let is_maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));

    // Background fill + subtle bottom separation
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, palette.bg_titlebar);

    let controls_w = CONTROL_BTN_W * 3.0;
    let drag_rect = Rect::from_min_max(
        rect.left_top(),
        Pos2::new((rect.right() - controls_w).max(rect.left()), rect.bottom()),
    );

    let drag_resp = ui.interact(
        drag_rect,
        ui.id().with("custom_titlebar_drag"),
        Sense::click_and_drag(),
    );
    if drag_resp.double_clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
    } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }

    // Left: standalone Trash-Bin U icon (15x15) + title text
    let cy = rect.center().y;
    let mut text_x = rect.left() + 10.0;
    if let Some(tex) = app_icon {
        let icon_rect = Rect::from_center_size(Pos2::new(rect.left() + 18.0, cy), Vec2::splat(15.0));
        ui.painter().image(
            tex.id(),
            icon_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        text_x = icon_rect.right() + 8.0;
    }

    ui.painter().text(
        Pos2::new(text_x, cy),
        Align2::LEFT_CENTER,
        "ThisUninstaller",
        FontId::proportional(11.5),
        palette.text_titlebar,
    );

    // Right: Minimize, Maximize/Restore, Close buttons
    let min_rect = Rect::from_min_max(
        Pos2::new(rect.right() - controls_w, rect.top()),
        Pos2::new(rect.right() - CONTROL_BTN_W * 2.0, rect.bottom()),
    );
    let max_rect = Rect::from_min_max(
        Pos2::new(rect.right() - CONTROL_BTN_W * 2.0, rect.top()),
        Pos2::new(rect.right() - CONTROL_BTN_W, rect.bottom()),
    );
    let close_rect = Rect::from_min_max(
        Pos2::new(rect.right() - CONTROL_BTN_W, rect.top()),
        rect.right_bottom(),
    );

    // Minimize
    let min_resp = ui.interact(min_rect, ui.id().with("tb_min"), Sense::click());
    if min_resp.hovered() {
        ui.painter()
            .rect_filled(min_rect, CornerRadius::ZERO, palette.bg_row_hover);
    }
    let min_col = if min_resp.hovered() {
        palette.text_primary
    } else {
        palette.text_titlebar
    };
    let mc = min_rect.center();
    ui.painter().line_segment(
        [Pos2::new(mc.x - 4.5, mc.y + 0.5), Pos2::new(mc.x + 4.5, mc.y + 0.5)],
        Stroke::new(1.1_f32, min_col),
    );
    if min_resp.clicked() {
        let command = if minimize_to_tray { ViewportCommand::Visible(false) }
        else { ViewportCommand::Minimized(true) };
        ui.ctx().send_viewport_cmd(command);
    }

    // Maximize / Restore
    let max_resp = ui.interact(max_rect, ui.id().with("tb_max"), Sense::click());
    if max_resp.hovered() {
        ui.painter()
            .rect_filled(max_rect, CornerRadius::ZERO, palette.bg_row_hover);
    }
    let max_col = if max_resp.hovered() {
        palette.text_primary
    } else {
        palette.text_titlebar
    };
    let xc = max_rect.center();
    if is_maximized {
        let back = Rect::from_center_size(Pos2::new(xc.x + 1.5, xc.y - 1.5), Vec2::splat(6.5));
        let front = Rect::from_center_size(Pos2::new(xc.x - 1.0, xc.y + 1.0), Vec2::splat(6.5));
        ui.painter()
            .rect_stroke(back, CornerRadius::ZERO, Stroke::new(1.0_f32, max_col), egui::StrokeKind::Inside);
        ui.painter().rect_filled(front, CornerRadius::ZERO, palette.bg_titlebar);
        ui.painter()
            .rect_stroke(front, CornerRadius::ZERO, Stroke::new(1.0_f32, max_col), egui::StrokeKind::Inside);
    } else {
        let sq = Rect::from_center_size(xc, Vec2::splat(8.0));
        ui.painter()
            .rect_stroke(sq, CornerRadius::ZERO, Stroke::new(1.0_f32, max_col), egui::StrokeKind::Inside);
    }
    if max_resp.clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
    }

    // Close (Windows 11 crimson hover)
    let close_resp = ui.interact(close_rect, ui.id().with("tb_close"), Sense::click());
    if close_resp.hovered() {
        ui.painter().rect_filled(
            close_rect,
            CornerRadius::ZERO,
            Color32::from_rgb(196, 43, 28),
        );
    }
    let close_col = if close_resp.hovered() {
        Color32::WHITE
    } else {
        palette.text_titlebar
    };
    let cc = close_rect.center();
    let d = 4.0_f32;
    let close_stroke = Stroke::new(1.15_f32, close_col);
    ui.painter()
        .line_segment([Pos2::new(cc.x - d, cc.y - d), Pos2::new(cc.x + d, cc.y + d)], close_stroke);
    ui.painter()
        .line_segment([Pos2::new(cc.x + d, cc.y - d), Pos2::new(cc.x - d, cc.y + d)], close_stroke);
    if close_resp.clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

/// Enables 8-direction border resizing and paints a crisp 1px outer border around the frameless window.
pub fn paint_frame_and_handle_resize(ctx: &egui::Context, palette: &Palette) {
    let screen = ctx.screen_rect();
    let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

    // 1px outer hairline border on top of all panels so the window edges stay sharp.
    if !is_maximized {
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("window_outer_border"),
        ))
        .rect_stroke(
            screen,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, palette.window_border),
            egui::StrokeKind::Inside,
        );
    }

    if is_maximized {
        return;
    }

    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };

    let left = pos.x <= screen.left() + RESIZE_BORDER;
    let right = pos.x >= screen.right() - RESIZE_BORDER;
    let top = pos.y <= screen.top() + RESIZE_BORDER;
    let bottom = pos.y >= screen.bottom() - RESIZE_BORDER;

    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };

    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
        }
    }
}

/// Applies native Windows 11 rounded corners + drop shadow to the frameless window via DWM
/// (best-effort dynamic lookup; cleanly ignored on Windows 10).
pub fn apply_win11_rounded_corners() {
    #[cfg(target_os = "windows")]
    {
        use windows::core::{s, w, PCSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

        type DwmSetWindowAttributeFn = unsafe extern "system" fn(
            hwnd: HWND,
            dw_attribute: u32,
            pv_attribute: *const core::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;

        unsafe {
            let Ok(hwnd) = FindWindowW(None, w!("ThisUninstaller")) else {
                return;
            };
            if hwnd.0.is_null() {
                return;
            }
            let Ok(dwm) = LoadLibraryW(w!("dwmapi.dll")) else {
                return;
            };
            let Some(proc) = GetProcAddress(dwm, PCSTR(s!("DwmSetWindowAttribute").as_ptr())) else {
                return;
            };
            let set_attr: DwmSetWindowAttributeFn = core::mem::transmute(proc);
            // DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_ROUND = 2
            let pref: u32 = 2;
            let _ = set_attr(
                hwnd,
                33,
                (&raw const pref).cast(),
                core::mem::size_of::<u32>() as u32,
            );
        }
    }
}
