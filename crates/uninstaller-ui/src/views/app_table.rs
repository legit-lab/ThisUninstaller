use crate::theme::Palette;
use crate::language::text as tr;
use crate::views::{SortColumn, UiAction};
use egui::{
    Align2, CornerRadius, FontId, Pos2, Rect, ScrollArea, Sense, Stroke, TextureHandle, Ui, Vec2,
};
use std::collections::{HashMap, HashSet};
use uninstaller_core::{format_bytes, AppEntry, AppId, AppSource};

const HEADER_HEIGHT: f32 = 28.0;
const ROW_HEIGHT: f32 = 29.0;

pub struct AppTableProps<'a> {
    pub apps: &'a [&'a AppEntry],
    pub selected_ids: &'a HashSet<AppId>,
    pub sort_col: SortColumn,
    pub sort_asc: bool,
    pub column_offsets: &'a [f32; 5],
    pub recent_ids: &'a HashSet<AppId>,
    pub icons: &'a HashMap<AppId, TextureHandle>,
}

struct ColumnLayout {
    name: (f32, f32),
    publisher: (f32, f32),
    version: (f32, f32),
    source: (f32, f32),
    size: (f32, f32),
    installed: (f32, f32),
}

impl ColumnLayout {
    fn compute(left: f32, total_width: f32, offsets: &[f32; 5]) -> Self {
        let installed_w = 86.0;
        let size_w = 84.0;
        let source_w = 64.0;
        let version_w = 78.0;
        let publisher_w = if total_width >= 760.0 { 164.0 } else { 118.0 };
        let fixed = publisher_w + version_w + source_w + size_w + installed_w;
        let name_w = (total_width - fixed).max(170.0);

        let mut widths = [name_w, publisher_w, version_w, source_w, size_w, installed_w];
        let minimums = [135.0, 72.0, 58.0, 54.0, 58.0, 70.0];
        for (index, offset) in offsets.iter().enumerate() {
            let shift = offset.clamp(minimums[index] - widths[index], widths[index + 1] - minimums[index + 1]);
            widths[index] += shift;
            widths[index + 1] -= shift;
        }
        let mut edges = [left; 7];
        for (index, width) in widths.into_iter().enumerate() {
            edges[index + 1] = edges[index] + width;
        }
        let [x0, x1, x2, x3, x4, x5, x6] = edges;

        Self {
            name: (x0, x1),
            publisher: (x1, x2),
            version: (x2, x3),
            source: (x3, x4),
            size: (x4, x5),
            installed: (x5, x6),
        }
    }
}

/// Compact, pixel-aligned virtualized program table with strict viewport clipping
/// below the pinned header bar and unified Segoe UI typography.
pub fn render_app_table(ui: &mut Ui, props: AppTableProps<'_>, palette: &Palette) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.spacing_mut().item_spacing.y = 0.0;

    let total_width = ui.available_width().max(600.0);

    // 1. Pinned Header Bar
    let (header_rect, _) =
        ui.allocate_exact_size(Vec2::new(total_width, HEADER_HEIGHT), Sense::hover());
    let layout = ColumnLayout::compute(header_rect.left(), header_rect.width(), props.column_offsets);

    let painter = ui.painter();
    painter.rect_filled(header_rect, CornerRadius::ZERO, palette.bg_header);
    painter.line_segment(
        [header_rect.left_bottom(), header_rect.right_bottom()],
        Stroke::new(1.0_f32, palette.border_hairline),
    );

    #[derive(Clone, Copy)]
    enum HeaderAlign {
        Left,
        Center,
        Right,
    }

    let header_specs = [
        (tr("Program Name", "Program adı"), layout.name, SortColumn::Name, HeaderAlign::Left),
        (tr("Publisher", "Yayıncı"), layout.publisher, SortColumn::Publisher, HeaderAlign::Left),
        (tr("Version", "Sürüm"), layout.version, SortColumn::Version, HeaderAlign::Left),
        (tr("Type", "Tür"), layout.source, SortColumn::Source, HeaderAlign::Center),
        (tr("Size", "Boyut"), layout.size, SortColumn::Size, HeaderAlign::Right),
        (tr("Installed", "Kurulum tarihi"), layout.installed, SortColumn::InstallDate, HeaderAlign::Right),
    ];

    for (index, (title, (x0, x1), col, align_mode)) in header_specs.into_iter().enumerate() {
        let cell_rect = Rect::from_min_max(
            Pos2::new(x0, header_rect.top()),
            Pos2::new(x1, header_rect.bottom()),
        );
        let resp = ui.interact(cell_rect, ui.id().with(("hdr", index)), Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(cell_rect, CornerRadius::ZERO, palette.bg_row_hover);
        }
        if resp.clicked() {
            actions.push(UiAction::ToggleSort(col));
        }
        resp.context_menu(|ui| {
            if ui.button(tr("Reset columns", "Sütunları sıfırla")).clicked() {
                actions.push(UiAction::ResetColumns);
                ui.close_menu();
            }
        });
        if index < props.column_offsets.len() {
            let grip = Rect::from_center_size(Pos2::new(x1, header_rect.center().y), Vec2::new(8.0, HEADER_HEIGHT));
            let drag = ui.interact(grip, ui.id().with(("resize-col", index)), Sense::drag())
                .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
            if drag.dragged() {
                actions.push(UiAction::ResizeColumn { index, delta: drag.drag_delta().x });
            }
        }

        let active = props.sort_col == col;
        let text = if active {
            format!("{title} {}", if props.sort_asc { "▲" } else { "▼" })
        } else {
            title.to_string()
        };
        let color = if active {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        let (pos, align) = match align_mode {
            HeaderAlign::Left => (Pos2::new(x0 + 12.0, cell_rect.center().y), Align2::LEFT_CENTER),
            HeaderAlign::Center => (Pos2::new((x0 + x1) * 0.5, cell_rect.center().y), Align2::CENTER_CENTER),
            HeaderAlign::Right => (Pos2::new(x1 - 12.0, cell_rect.center().y), Align2::RIGHT_CENTER),
        };
        ui.painter()
            .with_clip_rect(cell_rect.shrink2(Vec2::new(4.0, 0.0)))
            .text(pos, align, text, FontId::proportional(11.0), color);
    }

    // 2. Empty state
    if props.apps.is_empty() {
        ui.add_space(44.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(tr("No matching programs found", "Eşleşen program bulunamadı"))
                    .size(12.5)
                    .color(palette.text_muted),
            );
        });
        return actions;
    }

    // 3. Strictly Clipped Virtualized Body
    let body_rect = ui.available_rect_before_wrap();
    ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
        ui.set_clip_rect(body_rect);
        ScrollArea::vertical()
            .id_salt("app_table_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, props.apps.len(), |ui, row_range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let row_w = ui.available_width().max(600.0);

                for idx in row_range {
                    let app = props.apps[idx];
                    let is_selected = props.selected_ids.contains(&app.id);

                    let (row_rect, resp) =
                        ui.allocate_exact_size(Vec2::new(row_w, ROW_HEIGHT), Sense::click());
                    if resp.hovered() && app.package_apps.iter().any(|name| name != &app.display_name) {
                        let mut names = app.package_apps.clone();
                        names.sort();
                        names.dedup();
                        resp.clone().on_hover_text(format!("{}\n{}", tr(
                            "Removing this package also removes these apps",
                            "Bu paketle birlikte kaldırılacak uygulamalar",
                        ), names.join("\n")));
                    }
                    let cols = ColumnLayout::compute(row_rect.left(), row_rect.width(), props.column_offsets);

                    let row_bg = if is_selected {
                        palette.bg_row_selected
                    } else if resp.hovered() {
                        palette.bg_row_hover
                    } else if idx % 2 == 1 {
                        palette.bg_row_alt
                    } else {
                        palette.bg_canvas
                    };

                    let p = ui.painter();
                    p.rect_filled(row_rect, CornerRadius::ZERO, row_bg);
                    p.line_segment(
                        [row_rect.left_bottom(), row_rect.right_bottom()],
                        Stroke::new(1.0_f32, palette.border_subtle),
                    );

                    if is_selected {
                        let bar = Rect::from_min_max(
                            Pos2::new(row_rect.left(), row_rect.top() + 4.0),
                            Pos2::new(row_rect.left() + 2.5, row_rect.bottom() - 4.0),
                        );
                        p.rect_filled(bar, CornerRadius::same(2), palette.selection_bar);
                    }

                    let cy = row_rect.center().y;

                    // Col 0: Icon + Name
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(cols.name.0 + 20.0, cy),
                        Vec2::splat(16.0),
                    );
                    if let Some(tex) = props.icons.get(&app.id) {
                        p.image(
                            tex.id(),
                            icon_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    } else {
                        p.rect_filled(icon_rect, CornerRadius::same(3), palette.bg_elevated);
                        let initial = app
                            .display_name
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_ascii_uppercase();
                        p.text(
                            icon_rect.center(),
                            Align2::CENTER_CENTER,
                            initial,
                            FontId::proportional(9.5),
                            palette.text_muted,
                        );
                    }

                    let name_clip = Rect::from_min_max(
                        Pos2::new(cols.name.0 + 36.0, row_rect.top()),
                        Pos2::new(cols.name.1 - 8.0, row_rect.bottom()),
                    );
                    let name_color = if app.is_system_component {
                        palette.text_muted
                    } else if props.recent_ids.contains(&app.id) {
                        palette.warning
                    } else {
                        palette.text_primary
                    };
                    paint_truncated_text(
                        p,
                        name_clip,
                        &app.display_name,
                        FontId::proportional(12.0),
                        name_color,
                        false,
                    );

                    // Col 1: Publisher
                    if let Some(pub_name) = app.publisher.as_deref() {
                        let clip = Rect::from_min_max(
                            Pos2::new(cols.publisher.0 + 10.0, row_rect.top()),
                            Pos2::new(cols.publisher.1 - 8.0, row_rect.bottom()),
                        );
                        paint_truncated_text(
                            p,
                            clip,
                            pub_name,
                            FontId::proportional(12.0),
                            palette.text_secondary,
                            false,
                        );
                    }

                    // Col 2: Version
                    if let Some(ver) = app.version.as_deref() {
                        let clip = Rect::from_min_max(
                            Pos2::new(cols.version.0 + 10.0, row_rect.top()),
                            Pos2::new(cols.version.1 - 6.0, row_rect.bottom()),
                        );
                        paint_truncated_text(
                            p,
                            clip,
                            ver,
                            FontId::proportional(11.5),
                            palette.text_muted,
                            false,
                        );
                    }

                    // Col 3: Type pill (shows Traced / Winget / Scoop / Choco / Web / Portable / MSI / Store / Win32)
                    let (tag_label, tag_fg, tag_bg) = if app.is_traced {
                        ("Traced", palette.success, palette.success_soft)
                    } else if let Some(pm) = &app.pkg_manager {
                        (pm.label(), palette.accent, palette.accent_soft)
                    } else if app.is_browser_pwa() {
                        ("Web", palette.warning, palette.warning_soft)
                    } else {
                        match app.source {
                            AppSource::DesktopMsi => ("MSI", palette.accent, palette.accent_soft),
                            AppSource::StoreUwp => ("Store", palette.success, palette.success_soft),
                            AppSource::Portable => ("Portable", palette.warning, palette.warning_soft),
                            AppSource::DesktopWin32 => {
                                ("Win32", palette.text_muted, palette.bg_elevated)
                            }
                        }
                    };
                    let pill_rect = Rect::from_center_size(
                        Pos2::new((cols.source.0 + cols.source.1) * 0.5, cy),
                        Vec2::new(48.0, 16.0),
                    );
                    p.rect_filled(pill_rect, CornerRadius::same(3), tag_bg);
                    p.text(
                        pill_rect.center(),
                        Align2::CENTER_CENTER,
                        tag_label,
                        FontId::proportional(10.0),
                        tag_fg,
                    );

                    // Col 4: Size (right-aligned, clean Segoe UI)
                    if let Some(bytes) = app.size_bytes {
                        let clip = Rect::from_min_max(
                            Pos2::new(cols.size.0 + 4.0, row_rect.top()),
                            Pos2::new(cols.size.1 - 10.0, row_rect.bottom()),
                        );
                        let color = if app.size_verified {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        };
                        paint_truncated_text(
                            p,
                            clip,
                            &format_bytes(bytes),
                            FontId::proportional(11.5),
                            color,
                            true,
                        );
                    }

                    // Col 5: Installed date
                    if let Some(date) = app.install_date.as_deref() {
                        let clip = Rect::from_min_max(
                            Pos2::new(cols.installed.0 + 4.0, row_rect.top()),
                            Pos2::new(cols.installed.1 - 10.0, row_rect.bottom()),
                        );
                        paint_truncated_text(
                            p,
                            clip,
                            date,
                            FontId::proportional(11.5),
                            palette.text_muted,
                            true,
                        );
                    }

                    if resp.clicked() {
                        let mods = ui.input(|i| i.modifiers);
                        if mods.command {
                            actions.push(UiAction::ToggleMultiSelect(app.id.clone()));
                        } else if mods.shift {
                            actions.push(UiAction::RangeSelect(app.id.clone()));
                        } else {
                            actions.push(UiAction::SelectApp(app.id.clone()));
                        }
                    } else if resp.secondary_clicked() && !is_selected {
                        actions.push(UiAction::SelectApp(app.id.clone()));
                    }
                    if resp.double_clicked() {
                        actions.push(UiAction::Uninstall {
                            id: app.id.clone(),
                            quiet: false,
                        });
                    }

                    resp.context_menu(|ui| {
                        ui.set_min_width(215.0);
                        if props.selected_ids.len() >= 2 && is_selected {
                            if ui
                                .button(format!(
                                    "{} ({})…",
                                    tr("Batch Uninstall", "Toplu kaldır"),
                                    props.selected_ids.len()
                                ))
                                .clicked()
                            {
                                actions.push(UiAction::BatchUninstall { quiet: true });
                                ui.close_menu();
                            }
                            if ui.button(tr("Batch Force Removal", "Toplu zorla kaldır")).clicked() {
                                actions.push(UiAction::BatchForceRemove);
                                ui.close_menu();
                            }
                            if props.apps.iter().filter(|app| props.selected_ids.contains(&app.id) && app.registry_key_path.is_some()).count() > 1
                                && ui.button(tr("Batch Remove Entries", "Liste kayıtlarını topluca kaldır")).clicked() {
                                actions.push(UiAction::BatchRemoveEntries);
                                ui.close_menu();
                            }
                            ui.separator();
                        }
                        if app.has_native_uninstaller() {
                            if ui.button(tr("Uninstall...", "Kaldır...")).clicked() {
                                actions.push(UiAction::Uninstall {
                                    id: app.id.clone(),
                                    quiet: false,
                                });
                                ui.close_menu();
                            }
                            if app.quiet_uninstall_string.is_some()
                                && ui.button(tr("Quiet Uninstall", "Sessiz kaldır")).clicked()
                            {
                                actions.push(UiAction::Uninstall {
                                    id: app.id.clone(),
                                    quiet: true,
                                });
                                ui.close_menu();
                            }
                            if let Some(pm) = &app.pkg_manager {
                                if ui
                                    .button(format!("Uninstall via {} ({})", pm.label(), pm.package_id()))
                                    .clicked()
                                {
                                    actions.push(UiAction::UninstallViaPkgMgr { id: app.id.clone() });
                                    ui.close_menu();
                                }
                            }
                            if app.modify_path.is_some() && ui.button(tr("Modify / Repair...", "Değiştir / Onar...")).clicked() {
                                actions.push(UiAction::Modify { id: app.id.clone() });
                                ui.close_menu();
                            }
                            if ui.button(tr("Force Removal (Scan & Clean)", "Zorla kaldır (Tara ve temizle)")).clicked() {
                                actions.push(UiAction::ForceRemove { id: app.id.clone() });
                                ui.close_menu();
                            }
                        } else {
                            if ui.button(tr("Uninstall (Scan & Clean)...", "Kaldır (Tara ve temizle)...")).clicked() {
                                actions.push(UiAction::ForceRemove { id: app.id.clone() });
                                ui.close_menu();
                            }
                        }
                        if app.registry_hive.is_some()
                            && app.registry_key_path.is_some()
                            && ui.button(tr("Remove Entry Only", "Yalnızca liste kaydını kaldır")).clicked()
                        {
                            actions.push(UiAction::RemoveEntryOnly { id: app.id.clone() });
                            ui.close_menu();
                        }
                        if ui.button(tr("Preview Leftovers (Dry Scan)", "Kalıntıları önizle (Deneme taraması)")).clicked() {
                            actions.push(UiAction::ScanLeftoversOnly { id: app.id.clone() });
                            ui.close_menu();
                        }
                        ui.separator();
                        if app.registry_hive.is_some()
                            && app.registry_key_path.is_some()
                            && ui.button(tr("Registry Entry (RegEdit)", "Kayıt defteri girdisi (RegEdit)")).clicked()
                        {
                            actions.push(UiAction::JumpToRegistry { id: app.id.clone() });
                            ui.close_menu();
                        }
                        if app.install_location.is_some()
                            && ui.button(tr("Installation Folder", "Kurulum klasörü")).clicked()
                        {
                            actions.push(UiAction::OpenInstallFolder { id: app.id.clone() });
                            ui.close_menu();
                        }
                        if app.url_info_about.is_some() && ui.button(tr("Program Website", "Programın web sitesi")).clicked() {
                            actions.push(UiAction::OpenWebsite { id: app.id.clone() });
                            ui.close_menu();
                        }
                        if !app.is_browser_pwa() && (app.uninstall_string.is_some() || app.quiet_uninstall_string.is_some() || app.msi_product_code.is_some())
                            && ui.button(tr("Browse uninstall source", "Kaldırma kaynağını aç")).clicked() {
                            actions.push(UiAction::OpenUninstallSource { id: app.id.clone() });
                            ui.close_menu();
                        }
                        if app.package_family_name.as_ref().is_some_and(|family| !family.is_empty())
                            && ui.button(tr("Open in Microsoft Store", "Microsoft Store’da aç")).clicked() {
                            actions.push(UiAction::OpenStoreListing { id: app.id.clone() });
                            ui.close_menu();
                        }
                        if ui
                            .button(format!(
                                "{} \"{}\"",
                                tr("Google for", "Google’da ara"),
                                truncate_label(&app.display_name, 18)
                            ))
                            .clicked()
                        {
                            actions.push(UiAction::GoogleSearch { id: app.id.clone() });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(tr("Copy Details", "Ayrıntıları kopyala")).clicked() {
                            actions.push(UiAction::CopyDetails { id: app.id.clone() });
                            ui.close_menu();
                        }
                    });
                }
            });
    });

    actions
}

fn paint_truncated_text(
    painter: &egui::Painter,
    clip: Rect,
    text: &str,
    font: FontId,
    color: egui::Color32,
    right_align: bool,
) {
    if clip.width() <= 4.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: clip.width(),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    let y = clip.center().y - galley.size().y * 0.5;
    let x = if right_align {
        clip.right() - galley.size().x
    } else {
        clip.left()
    };
    painter
        .with_clip_rect(clip)
        .galley(Pos2::new(x, y), galley, color);
}

fn truncate_label(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        format!("{}…", chars[..max].iter().collect::<String>())
    }
}
