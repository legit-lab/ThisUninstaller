use crate::theme::{Palette, ThemeMode};
use crate::language::{text as tr, Language};
use crate::views::titlebar::TITLEBAR_HEIGHT;
use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, TextureHandle, Ui, Vec2,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uninstaller_core::{
    format_bytes, BackupFileInfo, DistributionChannel, JevConfig, ReleaseInfo, CURRENT_VERSION,
    GITHUB_RELEASES_URL, GITHUB_REPO_URL, ISSUES_URL, LICENSE_URL, PRIVACY_URL, STORE_UPDATES_URI,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Backups,
    Updates,
    AiAssist,
    About,
}

#[derive(Debug, Default, Clone)]
pub enum UpdateUiState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Installing,
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: ThemeMode,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub follow_system_theme: bool,
    #[serde(default)]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub column_offsets: [f32; 5],
    #[serde(default)]
    pub sort_column: crate::views::SortColumn,
    #[serde(default = "default_true")]
    pub sort_ascending: bool,
    pub show_system_components: bool,
    #[serde(default = "default_true")]
    pub auto_backup_registry: bool,
    #[serde(default)]
    pub auto_check_updates: bool,
    pub jev: JevConfig,
}

fn default_true() -> bool {
    true
}

impl AppSettings {
    pub fn effective_theme(&self, ctx: &egui::Context) -> ThemeMode {
        if self.follow_system_theme {
            match ctx.system_theme() {
                Some(egui::Theme::Light) => return ThemeMode::Light,
                Some(egui::Theme::Dark) => return ThemeMode::Dark,
                None => {}
            }
        }
        self.theme
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            language: Language::default(),
            follow_system_theme: false,
            minimize_to_tray: false,
            column_offsets: [0.0; 5],
            sort_column: Default::default(),
            sort_ascending: true,
            show_system_components: false,
            auto_backup_registry: true,
            auto_check_updates: false,
            jev: JevConfig::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsAction {
    None,
    ReloadInventory,
    ClearCache,
    OpenBackupsFolder,
    RestoreBackup(PathBuf),
    CheckForUpdates,
    InstallUpdate(ReleaseInfo),
    OpenUrl(String),
    Close,
}

pub struct SettingsModalProps<'a> {
    pub active_tab: &'a mut SettingsTab,
    pub settings: &'a mut AppSettings,
    pub backups: &'a [BackupFileInfo],
    pub channel: DistributionChannel,
    pub update_state: &'a UpdateUiState,
    pub brand_wordmark: Option<(&'a TextureHandle, f32)>,
}

pub fn render_settings_modal(
    ctx: &egui::Context,
    props: SettingsModalProps<'_>,
    palette: &Palette,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    let screen = ctx.screen_rect();
    let backdrop_rect = Rect::from_min_max(
        Pos2::new(screen.left(), screen.top() + TITLEBAR_HEIGHT),
        screen.right_bottom(),
    );
    egui::Area::new(egui::Id::new("settings_modal_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(backdrop_rect.left_top())
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(backdrop_rect.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, palette.bg_backdrop);
            if resp.clicked() {
                action = SettingsAction::Close;
            }
        });

    let modal_w = 620.0_f32;
    let modal_h = 424.0_f32;
    let sidebar_w = 152.0_f32;
    let content_w = modal_w - sidebar_w - 1.0;

    let has_update = matches!(props.update_state, UpdateUiState::Available(_));
    let jev_ready = props.settings.jev.is_ready();

    egui::Area::new(egui::Id::new("settings_modal_card"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, TITLEBAR_HEIGHT * 0.4))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(palette.bg_chrome)
                .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                .corner_radius(CornerRadius::same(9))
                .shadow(ctx.style().visuals.window_shadow)
                .show(ui, |ui| {
                    ui.set_width(modal_w);
                    ui.set_height(modal_h);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;

                    ui.horizontal_top(|ui| {
                        // --- Left Navigation Sidebar (explicit vertical column!) ---
                        egui::Frame::new()
                            .fill(palette.bg_header)
                            .corner_radius(CornerRadius {
                                nw: 9,
                                ne: 0,
                                sw: 9,
                                se: 0,
                            })
                            .inner_margin(Margin::symmetric(10, 14))
                            .show(ui, |ui| {
                                let inner_w = sidebar_w - 20.0;
                                let inner_h = modal_h - 28.0;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(inner_w, inner_h),
                                    egui::Layout::top_down(egui::Align::LEFT),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 3.0;

                                        ui.horizontal(|ui| {
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new(tr("Settings", "Ayarlar"))
                                                    .size(13.0)
                                                    .strong()
                                                    .color(palette.text_primary),
                                            );
                                        });
                                        ui.add_space(10.0);

                                        let backups_badge = if props.backups.is_empty() {
                                            None
                                        } else {
                                            Some(props.backups.len().to_string())
                                        };

                                        nav_item(
                                            ui,
                                            inner_w,
                                            tr("General", "Genel"),
                                            *props.active_tab == SettingsTab::General,
                                            None,
                                            false,
                                            palette,
                                            || *props.active_tab = SettingsTab::General,
                                        );
                                        nav_item(
                                            ui,
                                            inner_w,
                                            tr("Backups", "Yedekler"),
                                            *props.active_tab == SettingsTab::Backups,
                                            backups_badge.as_deref(),
                                            false,
                                            palette,
                                            || *props.active_tab = SettingsTab::Backups,
                                        );
                                        nav_item(
                                            ui,
                                            inner_w,
                                            tr("Updates", "Güncellemeler"),
                                            *props.active_tab == SettingsTab::Updates,
                                            None,
                                            has_update,
                                            palette,
                                            || *props.active_tab = SettingsTab::Updates,
                                        );
                                        nav_item(
                                            ui,
                                            inner_w,
                                            "AI Assist",
                                            *props.active_tab == SettingsTab::AiAssist,
                                            None,
                                            jev_ready,
                                            palette,
                                            || *props.active_tab = SettingsTab::AiAssist,
                                        );
                                        nav_item(
                                            ui,
                                            inner_w,
                                            tr("About", "Hakkında"),
                                            *props.active_tab == SettingsTab::About,
                                            None,
                                            false,
                                            palette,
                                            || *props.active_tab = SettingsTab::About,
                                        );

                                        // Bottom version footnote pinned to sidebar bottom
                                        ui.with_layout(
                                            egui::Layout::bottom_up(egui::Align::LEFT),
                                            |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.add_space(8.0);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "v{CURRENT_VERSION} · GPLv3"
                                                        ))
                                                        .size(10.5)
                                                        .color(palette.text_muted),
                                                    );
                                                });
                                            },
                                        );
                                    },
                                );
                            });

                        // Vertical hairline divider
                        let (vdiv, _) = ui.allocate_exact_size(
                            Vec2::new(1.0, modal_h),
                            Sense::hover(),
                        );
                        ui.painter()
                            .rect_filled(vdiv, CornerRadius::ZERO, palette.border_hairline);

                        // --- Right Content Column ---
                        ui.allocate_ui_with_layout(
                            Vec2::new(content_w, modal_h),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.spacing_mut().item_spacing = Vec2::ZERO;

                                let tab_title = match *props.active_tab {
                                    SettingsTab::General => tr("General", "Genel"),
                                    SettingsTab::Backups => "Registry Backups",
                                    SettingsTab::Updates => "Software Updates",
                                    SettingsTab::AiAssist => "AI Leftover Assist",
                                    SettingsTab::About => tr("About ThisUninstaller", "ThisUninstaller hakkında"),
                                };

                                // Content Header (44px)
                                egui::Frame::new()
                                    .inner_margin(Margin::symmetric(18, 12))
                                    .show(ui, |ui| {
                                        ui.set_width(content_w - 36.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(tab_title)
                                                    .size(13.5)
                                                    .strong()
                                                    .color(palette.text_primary),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let close_resp = ui.add(
                                                        egui::Button::new(
                                                            RichText::new("×")
                                                                .size(15.0)
                                                                .color(palette.text_muted),
                                                        )
                                                        .frame(false),
                                                    );
                                                    if close_resp.clicked() {
                                                        action = SettingsAction::Close;
                                                    }
                                                },
                                            );
                                        });
                                    });

                                paint_hdiv(ui, content_w, palette);

                                // Scrollable Tab Body
                                let body_h = modal_h - 44.0 - 46.0 - 2.0;
                                egui::Frame::new()
                                    .inner_margin(Margin::symmetric(18, 14))
                                    .show(ui, |ui| {
                                        let inner_w = content_w - 36.0;
                                        ui.set_width(inner_w);
                                        ui.set_height(body_h - 28.0);
                                        ScrollArea::vertical()
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing.y = 10.0;
                                                let tab_act = match *props.active_tab {
                                                    SettingsTab::General => render_general_tab(
                                                        ui,
                                                        inner_w,
                                                        props.settings,
                                                        props.channel,
                                                        palette,
                                                    ),
                                                    SettingsTab::Backups => render_backups_tab(
                                                        ui,
                                                        inner_w,
                                                        props.settings,
                                                        props.backups,
                                                        palette,
                                                    ),
                                                    SettingsTab::Updates => render_updates_tab(
                                                        ui,
                                                        inner_w,
                                                        props.channel,
                                                        props.update_state,
                                                        palette,
                                                    ),
                                                    SettingsTab::AiAssist => render_ai_tab(
                                                        ui,
                                                        inner_w,
                                                        props.settings,
                                                        palette,
                                                    ),
                                                    SettingsTab::About => render_about_tab(
                                                        ui,
                                                        inner_w,
                                                        props.channel,
                                                        props.brand_wordmark,
                                                        palette,
                                                    ),
                                                };
                                                if !matches!(tab_act, SettingsAction::None) {
                                                    action = tab_act;
                                                }
                                            });
                                    });

                                paint_hdiv(ui, content_w, palette);

                                // Content Footer (46px)
                                egui::Frame::new()
                                    .fill(palette.bg_header)
                                    .corner_radius(CornerRadius {
                                        nw: 0,
                                        ne: 0,
                                        sw: 0,
                                        se: 9,
                                    })
                                    .inner_margin(Margin::symmetric(16, 9))
                                    .show(ui, |ui| {
                                        ui.set_width(content_w - 32.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Ctrl+, Settings · F1 About · Esc Close")
                                                    .size(10.5)
                                                    .color(palette.text_muted),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if secondary_btn(ui, "Done", 64.0, palette)
                                                        .clicked()
                                                    {
                                                        action = SettingsAction::Close;
                                                    }
                                                },
                                            );
                                        });
                                    });
                            },
                        );
                    });
                });
        });

    action
}

#[allow(clippy::too_many_arguments)]
fn nav_item(
    ui: &mut Ui,
    width: f32,
    label: &str,
    active: bool,
    badge: Option<&str>,
    dot: bool,
    palette: &Palette,
    on_click: impl FnOnce(),
) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    if active {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), palette.bg_row_selected);
        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 7.0),
            Pos2::new(rect.left() + 3.5, rect.bottom() - 7.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), palette.selection_bar);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), palette.bg_row_hover);
    }

    let col = if active || resp.hovered() {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    ui.painter().text(
        Pos2::new(rect.left() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        col,
    );

    if let Some(b) = badge {
        ui.painter().text(
            Pos2::new(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            b,
            FontId::proportional(10.0),
            palette.text_muted,
        );
    } else if dot {
        ui.painter().circle_filled(
            Pos2::new(rect.right() - 12.0, rect.center().y),
            3.2,
            palette.success,
        );
    }

    if resp.clicked() {
        on_click();
    }
}

fn section_card(ui: &mut Ui, width: f32, palette: &Palette, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(palette.bg_canvas)
        .stroke(Stroke::new(1.0_f32, palette.border_hairline))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(14, 11))
        .show(ui, |ui| {
            ui.set_width((width - 28.0).max(100.0));
            ui.spacing_mut().item_spacing.y = 8.0;
            body(ui);
        });
}

fn secondary_btn(ui: &mut Ui, label: &str, min_w: f32, palette: &Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(palette.text_primary))
            .fill(palette.bg_elevated)
            .stroke(Stroke::new(1.0_f32, palette.border_hairline))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(min_w, 27.0)),
    )
}

/// High-contrast monochrome primary CTA matching our True Black / Light identity (no stray blue!).
fn primary_btn(ui: &mut Ui, label: &str, enabled: bool, palette: &Palette) -> egui::Response {
    let (fill, fg) = if palette.bg_canvas == Color32::BLACK {
        (Color32::from_rgb(242, 242, 245), Color32::from_rgb(9, 9, 11))
    } else {
        (Color32::from_rgb(17, 24, 39), Color32::WHITE)
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(11.5).strong().color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, fill))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(0.0, 27.0)),
    )
}

/// Sleek monochrome pill toggle switch replacing stock egui checkboxes.
fn toggle_row(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    value: &mut bool,
    enabled: bool,
    palette: &Palette,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let title_col = if enabled {
                palette.text_primary
            } else {
                palette.text_muted
            };
            ui.label(RichText::new(title).size(12.0).color(title_col));
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).size(10.8).color(palette.text_muted));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let sense = if enabled { Sense::click() } else { Sense::hover() };
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(34.0, 18.0), sense);
            if enabled && resp.clicked() {
                *value = !*value;
                changed = true;
            }
            let track_fill = if !enabled {
                palette.bg_elevated
            } else if *value {
                if palette.bg_canvas == Color32::BLACK {
                    Color32::from_rgb(235, 235, 240)
                } else {
                    Color32::from_rgb(17, 24, 39)
                }
            } else {
                palette.bg_elevated
            };
            let track_stroke = if *value && enabled {
                track_fill
            } else {
                palette.border_focus
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(9), track_fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(9),
                Stroke::new(1.0_f32, track_stroke),
                egui::StrokeKind::Inside,
            );

            let knob_x = if *value {
                rect.right() - 9.0
            } else {
                rect.left() + 9.0
            };
            let knob_fill = if !enabled {
                palette.text_muted
            } else if *value {
                palette.bg_canvas
            } else {
                palette.text_secondary
            };
            ui.painter()
                .circle_filled(Pos2::new(knob_x, rect.center().y), 6.0, knob_fill);
        });
    });
    changed
}

fn render_general_tab(
    ui: &mut Ui,
    width: f32,
    settings: &mut AppSettings,
    channel: DistributionChannel,
    palette: &Palette,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    // Appearance card using exact toolbar segmented-control style (monochrome, zero blue!)
    section_card(ui, width, palette, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                     RichText::new(tr("Theme", "Tema"))
                        .size(12.0)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.label(
                    RichText::new(tr("Choose a light, dark, or system theme.", "Açık, koyu veya sistem temasını seçin."))
                        .size(10.8)
                        .color(palette.text_muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            theme_seg_pill(
                                ui,
                                tr("Light", "Açık"),
                                !settings.follow_system_theme && settings.theme == ThemeMode::Light,
                                palette,
                                || { settings.follow_system_theme = false; settings.theme = ThemeMode::Light; },
                            );
                            theme_seg_pill(
                                ui,
                                tr("True Black", "Tam Siyah"),
                                !settings.follow_system_theme && settings.theme == ThemeMode::Dark,
                                palette,
                                || { settings.follow_system_theme = false; settings.theme = ThemeMode::Dark; },
                            );
                            theme_seg_pill(ui, tr("System", "Sistem"), settings.follow_system_theme, palette,
                                || settings.follow_system_theme = true);
                        });
                    });
            });
        });
    });

    section_card(ui, width, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(tr("Interface language", "Arayüz dili"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut settings.language, Language::Turkish, "Türkçe");
                ui.selectable_value(&mut settings.language, Language::English, "English");
            });
        });
    });

    // Inventory & Startup toggles
    section_card(ui, width, palette, |ui| {
        if toggle_row(
            ui,
            tr("Show Windows system components", "Windows sistem bileşenlerini göster"),
            Some(tr("Include OS components and Windows updates in the Desktop list.", "Masaüstü listesine sistem bileşenlerini ve Windows güncellemelerini ekleyin.")),
            &mut settings.show_system_components,
            true,
            palette,
        ) {
            action = SettingsAction::ReloadInventory;
        }

        paint_hdiv(ui, width - 28.0, palette);

        toggle_row(ui, tr("Minimize to notification area", "Bildirim alanına küçült"), Some(tr("Click the tray icon to restore the window.", "Pencereyi açmak için bildirim alanındaki simgeye tıklayın.")),
            &mut settings.minimize_to_tray, true, palette);
        paint_hdiv(ui, width - 28.0, palette);

        let portable = channel == DistributionChannel::Portable;
        let sub = if portable {
            tr("Check official GitHub Releases when the app opens.", "Uygulama açıldığında GitHub sürümlerini kontrol edin.")
        } else {
            tr("Updates are automatically managed by Microsoft Store.", "Güncellemeleri Microsoft Store yönetir.")
        };
        toggle_row(
            ui,
            tr("Auto-check updates on startup", "Açılışta güncellemeleri kontrol et"),
            Some(sub),
            &mut settings.auto_check_updates,
            portable,
            palette,
        );
    });

    // Local Cache card
    section_card(ui, width, palette, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new("Local Inventory Cache")
                        .size(12.0)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.label(
                    RichText::new("Caches verified folder sizes locally for instant startup.")
                        .size(10.8)
                        .color(palette.text_muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_btn(ui, tr("Clear Cache", "Önbelleği temizle"), 0.0, palette).clicked() {
                    action = SettingsAction::ClearCache;
                }
            });
        });
    });

    action
}

fn theme_seg_pill(
    ui: &mut Ui,
    label: &str,
    active: bool,
    palette: &Palette,
    on_click: impl FnOnce(),
) {
    let font = FontId::proportional(11.3);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), palette.text_primary);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 18.0, 22.0), Sense::click());

    if active {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), palette.bg_canvas);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, palette.border_focus),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), palette.bg_row_hover);
    }

    let col = if active {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, label, font, col);

    if resp.clicked() {
        on_click();
    }
}

fn render_backups_tab(
    ui: &mut Ui,
    width: f32,
    settings: &mut AppSettings,
    backups: &[BackupFileInfo],
    palette: &Palette,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    section_card(ui, width, palette, |ui| {
        toggle_row(
            ui,
            "Auto-export .reg backup before cleanup",
            Some("Saves standard Windows Registry Editor v5 (UTF-16LE) files locally."),
            &mut settings.auto_backup_registry,
            true,
            palette,
        );
    });

    section_card(ui, width, palette, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Saved Backups ({})", backups.len()))
                    .size(12.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_btn(ui, tr("Open Folder", "Klasörü aç"), 0.0, palette).clicked() {
                    action = SettingsAction::OpenBackupsFolder;
                }
            });
        });

        if backups.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("No registry backups saved yet. Backups appear here automatically after cleanup.")
                    .size(11.2)
                    .color(palette.text_muted),
            );
            ui.add_space(4.0);
        } else {
            ScrollArea::vertical().max_height(175.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                for b in backups.iter().take(25) {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&b.file_name)
                                    .font(FontId::monospace(10.8))
                                    .color(palette.text_primary),
                            )
                            .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(tr("Restore", "Geri yükle")).clicked() {
                                action = SettingsAction::RestoreBackup(b.path.clone());
                            }
                            ui.label(
                                RichText::new(format_bytes(b.size_bytes))
                                    .size(10.5)
                                    .color(palette.text_muted),
                            );
                        });
                    });
                }
            });
        }
    });

    action
}

fn render_updates_tab(
    ui: &mut Ui,
    width: f32,
    channel: DistributionChannel,
    update_state: &UpdateUiState,
    palette: &Palette,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    section_card(ui, width, palette, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new(format!("ThisUninstaller v{CURRENT_VERSION}"))
                        .size(12.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.label(
                    RichText::new(format!("Channel: {}", channel.label()))
                        .size(11.0)
                        .color(palette.text_muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if channel == DistributionChannel::MicrosoftStore {
                    if secondary_btn(ui, "Open Store Updates", 0.0, palette).clicked() {
                        action = SettingsAction::OpenUrl(STORE_UPDATES_URI.to_string());
                    }
                } else {
                    let busy = matches!(
                        update_state,
                        UpdateUiState::Checking | UpdateUiState::Installing
                    );
                    if primary_btn(ui, tr("Check for Updates", "Güncellemeleri kontrol et"), !busy, palette).clicked() {
                        action = SettingsAction::CheckForUpdates;
                    }
                }
            });
        });
    });

    if channel == DistributionChannel::MicrosoftStore {
        section_card(ui, width, palette, |ui| {
            ui.label(
                RichText::new("✓ Managed by Microsoft Store")
                    .size(12.0)
                    .strong()
                    .color(palette.success),
            );
            ui.label(
                RichText::new(
                    "Your installation is signed and kept up to date automatically by Windows & Microsoft Store.",
                )
                .size(11.3)
                .color(palette.text_secondary),
            );
        });
        return action;
    }

    section_card(ui, width, palette, |ui| match update_state {
        UpdateUiState::Idle => {
            ui.label(
                RichText::new("SHA-256 Verified Updates")
                    .size(12.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new(
                    "Zero background network requests by default. Every downloaded release is verified byte-for-byte against official SHA256SUMS.txt over HTTPS before replacing the executable.",
                )
                .size(11.2)
                .color(palette.text_secondary),
            );
        }
        UpdateUiState::Checking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Checking official GitHub Releases...")
                        .size(12.0)
                        .color(palette.text_primary),
                );
            });
        }
        UpdateUiState::UpToDate => {
            ui.label(
                RichText::new(format!("✓ You're up to date (v{CURRENT_VERSION})"))
                    .size(12.0)
                    .strong()
                    .color(palette.success),
            );
            ui.label(
                RichText::new("No newer stable release was found on GitHub.")
                    .size(11.2)
                    .color(palette.text_secondary),
            );
        }
        UpdateUiState::Available(release) => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Update available: v{}", release.version))
                        .size(12.5)
                        .strong()
                        .color(palette.text_primary),
                );
                if release.sha256sums_url.is_some() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::Frame::new()
                            .fill(palette.success_soft)
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("✓ SHA-256 Verified")
                                        .size(10.0)
                                        .color(palette.success),
                                );
                            });
                    });
                }
            });

            if !release.notes.is_empty() {
                ScrollArea::vertical().max_height(84.0).show(ui, |ui| {
                    ui.label(
                        RichText::new(&release.notes)
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                });
            }

            ui.horizontal(|ui| {
                let can_install = release.sha256sums_url.is_some();
                if primary_btn(ui, "Download, Verify & Install", can_install, palette).clicked() {
                    action = SettingsAction::InstallUpdate(release.clone());
                }
                if secondary_btn(ui, "Release Notes", 0.0, palette).clicked() {
                    action = SettingsAction::OpenUrl(release.html_url.clone());
                }
            });
        }
        UpdateUiState::Installing => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Downloading, verifying SHA-256 & restarting...")
                        .size(12.0)
                        .color(palette.text_primary),
                );
            });
        }
        UpdateUiState::Error(err) => {
            ui.label(
                RichText::new("Update check failed")
                    .size(12.0)
                    .strong()
                    .color(palette.danger),
            );
            ui.label(
                RichText::new(err.as_str())
                    .size(11.2)
                    .color(palette.text_secondary),
            );
            if secondary_btn(ui, "Open GitHub Releases", 0.0, palette).clicked() {
                action = SettingsAction::OpenUrl(GITHUB_RELEASES_URL.to_string());
            }
        }
    });

    action
}

fn render_ai_tab(
    ui: &mut Ui,
    width: f32,
    settings: &mut AppSettings,
    palette: &Palette,
) -> SettingsAction {
    section_card(ui, width, palette, |ui| {
        toggle_row(
            ui,
            "TypeSafe AI Jev Adjudicator (Optional)",
            Some("Scores uncertain leftovers while keeping all OS safety guards active."),
            &mut settings.jev.enabled,
            true,
            palette,
        );

        paint_hdiv(ui, width - 28.0, palette);

        ui.add_enabled_ui(settings.jev.enabled, |ui| {
            egui::Grid::new("jev_settings_grid")
                .num_columns(2)
                .spacing([10.0, 7.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Endpoint").color(palette.text_secondary));
                    ui.add_sized(
                        [(width - 115.0).max(160.0), 24.0],
                        TextEdit::singleline(&mut settings.jev.endpoint),
                    );
                    ui.end_row();

                    ui.label(RichText::new("API Key").color(palette.text_secondary));
                    ui.add_sized(
                        [(width - 115.0).max(160.0), 24.0],
                        TextEdit::singleline(&mut settings.jev.api_key)
                            .password(true)
                            .hint_text("ts_..."),
                    );
                    ui.end_row();

                    ui.label(RichText::new("Threshold").color(palette.text_secondary));
                    ui.add(
                        egui::Slider::new(&mut settings.jev.auto_select_threshold, 0.70..=0.99)
                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                    );
                    ui.end_row();
                });

            ui.add_space(4.0);
            egui::Frame::new()
                .fill(palette.success_soft)
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "✓ Privacy guard: local Windows usernames & profile paths are redacted before sending.",
                        )
                        .size(10.8)
                        .color(palette.success),
                    );
                });
        });
    });

    SettingsAction::None
}

fn render_about_tab(
    ui: &mut Ui,
    width: f32,
    channel: DistributionChannel,
    brand_wordmark: Option<(&TextureHandle, f32)>,
    palette: &Palette,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    section_card(ui, width, palette, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(4.0);
            if let Some((tex, aspect)) = brand_wordmark {
                let h = 30.0_f32;
                let w = (h * aspect).round();
                ui.add(egui::Image::new((tex.id(), Vec2::new(w, h))));
            } else {
                ui.label(
                    RichText::new("ThisUninstaller")
                        .size(18.0)
                        .strong()
                        .color(palette.text_primary),
                );
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Fast, surgical, open-source Windows uninstaller & leftover cleaner.")
                    .size(11.3)
                    .color(palette.text_secondary),
            );
            ui.add_space(2.0);
        });
    });

    section_card(ui, width, palette, |ui| {
        let rows = [
            ("Version", format!("v{CURRENT_VERSION}")),
            ("Distribution", channel.label().to_string()),
            ("Engine", "Rust · Win32 Registry & WinRT PackageManager".to_string()),
            ("License", "GNU GPLv3 (GPL-3.0-or-later)".to_string()),
            ("Publisher", "Legit Lab".to_string()),
        ];
        for (i, (k, v)) in rows.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(*k).size(11.3).color(palette.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(v.as_str()).size(11.3).color(palette.text_primary));
                });
            });
            if i + 1 < rows.len() {
                paint_hdiv(ui, width - 28.0, palette);
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for (label, url) in [
            ("GitHub", GITHUB_REPO_URL),
            ("Releases", GITHUB_RELEASES_URL),
            ("Privacy Policy", PRIVACY_URL),
            ("GPLv3 License", LICENSE_URL),
            ("Report Issue", ISSUES_URL),
        ] {
            if secondary_btn(ui, label, 0.0, palette).clicked() {
                action = SettingsAction::OpenUrl(url.to_string());
            }
        }
    });

    action
}

fn paint_hdiv(ui: &mut Ui, width: f32, palette: &Palette) {
    let (div, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter()
        .rect_filled(div, CornerRadius::ZERO, palette.border_hairline);
}
