use crate::icons;
use crate::theme::{Palette, ThemeMode};
use crate::language::text as tr;
use crate::views::{ActiveTab, UiAction};
use egui::{Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, TextEdit, Ui, Vec2};

pub struct ToolbarProps<'a> {
    pub brand_wordmark: Option<(&'a egui::TextureHandle, f32)>,
    pub active_tab: ActiveTab,
    pub desktop_count: usize,
    pub store_count: usize,
    pub search_query: &'a mut String,
    pub focus_search: bool,
    pub is_loading: bool,
    pub is_elevated: bool,
    pub jev_active: bool,
    pub update_available: bool,
    pub theme_mode: ThemeMode,
}

pub fn render_toolbar(ui: &mut Ui, props: ToolbarProps<'_>, palette: &Palette) -> Vec<UiAction> {
    let mut actions = Vec::new();

    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);

        // 1. Integrated Trash-Bin U Brand Wordmark (auto-adapts to Dark / Light theme)
        if ui.available_width() < 750.0 {
            ui.label(RichText::new("TU").strong().color(palette.text_primary));
        } else if let Some((tex, aspect)) = props.brand_wordmark {
            let h = 24.0_f32;
            let w = (h * aspect).round();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
            // Nudge slightly up (-2.0pt) so the letter baseline aligns dead-center with
            // the segmented tabs and search bar while the coral lid breathes above.
            let paint_rect = rect.translate(Vec2::new(0.0, -2.0));
            ui.painter().image(
                tex.id(),
                paint_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            ui.label(
                RichText::new("ThisUninstaller")
                    .size(13.0)
                    .strong()
                    .color(palette.text_primary),
            );
        }

        // Subtle vertical divider
        let (div_rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
        ui.painter()
            .rect_filled(div_rect, CornerRadius::ZERO, palette.border_hairline);

        // 2. Crisp Segmented Switcher: Desktop | Store
        egui::Frame::new()
            .fill(palette.bg_elevated)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if segment_tab(
                        ui,
                        tr("Desktop", "Masaüstü"),
                        props.desktop_count,
                        props.active_tab == ActiveTab::Desktop,
                        palette,
                    ) {
                        actions.push(UiAction::SwitchTab(ActiveTab::Desktop));
                    }
                    if segment_tab(
                        ui,
                        tr("Store", "Mağaza"),
                        props.store_count,
                        props.active_tab == ActiveTab::Store,
                        palette,
                    ) {
                        actions.push(UiAction::SwitchTab(ActiveTab::Store));
                    }
                });
            });

        // 3. Modern Search Box with vector icon + Ctrl+F keycap
        let right_controls_w = if props.is_elevated { 204.0 } else { 258.0 };
        let search_w = (ui.available_width() - right_controls_w).clamp(120.0, 260.0);
        egui::Frame::new()
            .fill(palette.bg_canvas)
            .stroke(Stroke::new(1.0_f32, palette.border_hairline))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_width(search_w - 16.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint_search_icon(ui.painter(), icon_rect.center(), palette.text_muted);

                    let keycap_reserve = if props.search_query.is_empty() {
                        44.0
                    } else {
                        20.0
                    };
                    let edit_w = (ui.available_width() - keycap_reserve).max(40.0);
                    let resp = ui.add_sized(
                        [edit_w, 18.0],
                        TextEdit::singleline(props.search_query)
                            .frame(false)
                            .hint_text(RichText::new(tr("Search...", "Ara...")).color(palette.text_muted)),
                    );
                    if props.focus_search {
                        resp.request_focus();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if props.search_query.is_empty() {
                            egui::Frame::new()
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                                .corner_radius(CornerRadius::same(3))
                                .inner_margin(egui::Margin::symmetric(4, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Ctrl+F")
                                            .size(9.5)
                                            .color(palette.text_muted),
                                    );
                                });
                        } else if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("×").size(13.0).color(palette.text_muted),
                                )
                                .frame(false),
                            )
                            .on_hover_text(tr("Clear search (Esc)", "Aramayı temizle (Esc)"))
                            .clicked()
                        {
                            props.search_query.clear();
                        }
                    });
                });
            });

        // 4. Right-aligned, evenly spaced 28x28 vector icon controls
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;

            let settings_tip = if props.update_available {
                tr("Settings  (Update available · Ctrl+,)", "Ayarlar (Güncelleme var · Ctrl+,)")
            } else if props.jev_active {
                tr("Settings  (TypeSafe Jev: Active · Ctrl+,)", "Ayarlar (TypeSafe Jev etkin · Ctrl+,)")
            } else {
                tr("Settings, Updates & About  (Ctrl+,)", "Ayarlar, güncellemeler ve hakkında (Ctrl+,)")
            };
            if icon_button(ui, "btn_settings", settings_tip, true, palette, |p, c, col| {
                let dot = if props.update_available {
                    Some(palette.accent)
                } else if props.jev_active {
                    Some(palette.success)
                } else {
                    None
                };
                icons::paint_settings_icon(p, c, col, dot);
            }) {
                actions.push(UiAction::OpenSettings);
            }

            let theme_tip = match props.theme_mode {
                ThemeMode::Dark => tr("Switch to Light theme", "Açık temaya geç"),
                ThemeMode::Light => tr("Switch to True Black theme", "Tam siyah temaya geç"),
            };
            if icon_button(ui, "btn_theme", theme_tip, true, palette, |p, c, col| {
                icons::paint_theme_icon(p, c, props.theme_mode, col);
            }) {
                actions.push(UiAction::ToggleTheme);
            }

            if icon_button(
                ui,
                "btn_export",
                tr("Export program list to HTML", "Program listesini HTML olarak dışa aktar"),
                true,
                palette,
                icons::paint_export_icon,
            ) {
                actions.push(UiAction::ExportHtml);
            }

            if icon_button(
                ui,
                "btn_monitor",
                tr("Install & Monitor setup (.exe / .msi)", "Kurulumu başlat ve izle (.exe / .msi)"),
                true,
                palette,
                icons::paint_monitor_icon,
            ) {
                actions.push(UiAction::MonitorInstall);
            }

            // Target picker
            {
                let popup_id = ui.make_persistent_id("target_picker_popup");
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                let is_open = ui.memory(|m| m.is_popup_open(popup_id));
                let hovered = resp.hovered() || is_open;
                if hovered {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(5), palette.bg_elevated);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(5),
                        Stroke::new(1.0_f32, palette.border_hairline),
                        egui::StrokeKind::Inside,
                    );
                }
                let color = if hovered {
                    palette.text_primary
                } else {
                    palette.text_secondary
                };
                icons::paint_target_icon(ui.painter(), rect.center(), color);
                let resp = resp.on_hover_text(tr(
                    "Select or drop an application, shortcut or folder",
                    "Hedef seçerek kaldır · Uygulama, kısayol veya klasör bırakın",
                ));
                if resp.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(popup_id));
                }
                egui::popup_below_widget(
                    ui,
                    popup_id,
                    &resp,
                    egui::PopupCloseBehavior::CloseOnClickOutside,
                    |ui| {
                        ui.set_min_width(228.0);
                        if ui
                            .button(tr(
                                "Select App / Shortcut (.exe, .lnk)...",
                                "Uygulama / Kısayol seç (.exe, .lnk)...",
                            ))
                            .clicked()
                        {
                            actions.push(UiAction::PickTargetFile);
                            ui.memory_mut(|m| m.close_popup());
                        }
                        if ui
                            .button(tr(
                                "Select Application Folder...",
                                "Uygulama klasörü seç...",
                            ))
                            .clicked()
                        {
                            actions.push(UiAction::PickTargetFolder);
                            ui.memory_mut(|m| m.close_popup());
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(tr(
                                "You can also drop a target on the window.",
                                "Hedefi pencereye de bırakabilirsiniz.",
                            ))
                            .size(10.5)
                            .color(palette.text_muted),
                        );
                    },
                );
            }

            if icon_button(
                ui,
                "btn_refresh",
                tr("Refresh inventory (F5)", "Listeyi yenile (F5)"),
                !props.is_loading,
                palette,
                icons::paint_refresh_icon,
            ) {
                actions.push(UiAction::Refresh);
            }

            if !props.is_elevated {
                let admin_btn = egui::Button::new(
                    RichText::new(tr("Admin", "Yönetici")).size(11.0).color(palette.warning),
                )
                .fill(palette.warning_soft)
                .stroke(Stroke::new(1.0_f32, palette.warning))
                .corner_radius(CornerRadius::same(5))
                .min_size(Vec2::new(48.0, 26.0));
                if ui
                    .add(admin_btn)
                    .on_hover_text(tr("Relaunch elevated as Administrator", "Yönetici olarak yeniden aç"))
                    .clicked()
                {
                    actions.push(UiAction::RelaunchAdmin);
                }
            }
        });
    });

    actions
}

fn icon_button(
    ui: &mut Ui,
    id: &str,
    tooltip: &str,
    enabled: bool,
    palette: &Palette,
    draw: impl FnOnce(&egui::Painter, Pos2, Color32),
) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), sense);
    let hovered = enabled && resp.hovered();

    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), palette.bg_elevated);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.0_f32, palette.border_hairline),
            egui::StrokeKind::Inside,
        );
    }

    let color = if !enabled {
        palette.text_muted
    } else if hovered {
        palette.text_primary
    } else {
        palette.text_secondary
    };

    draw(ui.painter(), rect.center(), color);
    let _ = id;
    let resp = resp.on_hover_text(tooltip);
    enabled && resp.clicked()
}

fn segment_tab(
    ui: &mut Ui,
    label: &str,
    count: usize,
    active: bool,
    palette: &Palette,
) -> bool {
    let text = format!("{label}  {count}");
    let font = egui::FontId::proportional(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text, font.clone(), palette.text_primary);
    let desired = Vec2::new(galley.size().x + 18.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    let fill = if active {
        palette.bg_canvas
    } else if resp.hovered() {
        palette.bg_row_hover
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), fill);
    }
    if active {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, palette.border_hairline),
            egui::StrokeKind::Inside,
        );
    }

    // Paint label in primary/secondary + count in muted tone for crisp hierarchy.
    let label_color = if active {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let label_galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), label_color);
    let count_galley = ui
        .painter()
        .layout_no_wrap(count.to_string(), egui::FontId::proportional(10.5), palette.text_muted);

    let total_w = label_galley.size().x + 5.0 + count_galley.size().x;
    let start_x = rect.center().x - total_w * 0.5;
    let y_label = rect.center().y - label_galley.size().y * 0.5;
    let y_count = rect.center().y - count_galley.size().y * 0.5 + 0.5;

    let clip = Rect::from_min_max(rect.min, rect.max);
    ui.painter()
        .with_clip_rect(clip)
        .galley(Pos2::new(start_x, y_label), label_galley, label_color);
    ui.painter().with_clip_rect(clip).galley(
        Pos2::new(start_x + total_w - count_galley.size().x, y_count),
        count_galley,
        palette.text_muted,
    );

    resp.clicked()
}
