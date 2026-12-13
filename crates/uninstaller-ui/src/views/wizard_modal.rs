use crate::{language::text as tr, theme::Palette};
use crate::views::titlebar::TITLEBAR_HEIGHT;
use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, ScrollArea, Stroke, Ui,
    Vec2,
};
use uninstaller_core::{
    format_bytes, AppEntry, BlockingProcess, CleanupReport, LeftoverItem, RiskLevel, TracedInstallLog,
};

#[derive(Debug, Clone)]
pub enum WizardStage {
    MonitoringInstall {
        status: String,
    },
    MonitorComplete(TracedInstallLog),
    RunningUninstaller {
        detail: String,
    },
    Scanning {
        percent: u8,
        message: String,
    },
    Review {
        items: Vec<LeftoverItem>,
        blocking_processes: Vec<BlockingProcess>,
        dry_preview: bool,
    },
    Deleting { stopping: bool },
    Done(CleanupReport),
    Failed(String),
    UninstallFailed { errors: Vec<String>, succeeded: Vec<AppEntry>, failed: Vec<AppEntry> },
    ConfirmRemoveEntries(Vec<AppEntry>),
    ConfirmTarget(Box<AppEntry>, std::path::PathBuf),
}

pub struct WizardState {
    pub app_name: String,
    pub was_mutating: bool,
    pub stage: WizardStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardAction {
    None,
    Cancel,
    SkipWait,
    KillBlockingProcesses,
    ConfirmDelete,
    StopDeleting,
    ForceAfterFailure,
    ScanSuccessful,
    ConfirmRemoveEntries,
    ConfirmTarget,
    ExportLeftovers,
    Close,
}

pub fn render_wizard_modal(
    ctx: &egui::Context,
    wizard: &mut WizardState,
    auto_backup_enabled: bool,
    palette: &Palette,
) -> WizardAction {
    let mut action = WizardAction::None;

    // Dimmed modal backdrop below the custom titlebar so the window stays movable/closable.
    paint_backdrop(ctx, palette);

    let (width, step_index) = match &wizard.stage {
        WizardStage::MonitoringInstall { .. } => (470.0, 0),
        WizardStage::MonitorComplete(_) => (480.0, 3),
        WizardStage::RunningUninstaller { .. } => (480.0, 0),
        WizardStage::Scanning { .. } => (520.0, 1),
        WizardStage::Review { items, .. } if items.is_empty() => (460.0, 2),
        WizardStage::Review { .. } => (580.0, 2),
        WizardStage::Deleting { .. } => (450.0, 2),
        WizardStage::Done(_) => (490.0, 3),
        WizardStage::Failed(_) => (460.0, 3),
        WizardStage::UninstallFailed { .. } | WizardStage::ConfirmRemoveEntries(_) | WizardStage::ConfirmTarget(..) => (520.0, 0),
    };

    egui::Area::new(egui::Id::new("uninstall_wizard_modal"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::new(0.0, TITLEBAR_HEIGHT * 0.4))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(palette.bg_chrome)
                .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                .corner_radius(CornerRadius::same(9))
                .shadow(ctx.style().visuals.window_shadow)
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);

                    // --- Zone 1: Structured Header + Step Breadcrumb ---
                    egui::Frame::new()
                        .fill(palette.bg_chrome)
                        .corner_radius(CornerRadius {
                            nw: 9,
                            ne: 9,
                            sw: 0,
                            se: 0,
                        })
                        .inner_margin(Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_width(width - 32.0);
                            ui.horizontal(|ui| {
                                let header_title = format!("{} — {}", tr("Uninstall Wizard", "Kaldırma sihirbazı"), wizard.app_name);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(header_title)
                                            .size(13.5)
                                            .strong()
                                            .color(palette.text_primary),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        render_step_pills(ui, step_index, palette);
                                    },
                                );
                            });
                        });

                    paint_divider(ui, width, palette);

                    // --- Zone 2 + Zone 3: Stage Content & Aligned Footer ---
                    match &mut wizard.stage {
                        WizardStage::MonitoringInstall { status } => {
                            modal_body(ui, width, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(tr("Install Monitor Active", "Kurulum izleniyor"))
                                            .size(13.0)
                                            .strong()
                                            .color(palette.text_primary),
                                    );
                                });
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(status.as_str())
                                        .size(12.0)
                                        .color(palette.text_secondary),
                                );
                            });
                            paint_divider(ui, width, palette);
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Watching filesystem & registry live")
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if styled_secondary_btn(ui, tr("Cancel", "İptal"), palette).clicked()
                                            {
                                                action = WizardAction::Cancel;
                                            }
                                        },
                                    );
                                });
                            });
                        }

                        WizardStage::MonitorComplete(log) => {
                            modal_body(ui, width, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.add_space(8.0);
                                    paint_success_circle(ui, palette);
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(format!("Trace saved for {}", log.app_name))
                                            .size(14.0)
                                            .strong()
                                            .color(palette.text_primary),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} folder(s) · {} shortcut(s) · {} registry key(s) recorded",
                                            log.created_dirs.len(),
                                            log.created_shortcuts.len(),
                                            log.created_registry_keys.len()
                                        ))
                                        .size(12.0)
                                        .color(palette.text_secondary),
                                    );
                                    ui.add_space(8.0);
                                });
                            });
                            paint_divider(ui, width, palette);
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(tr("Installation trace saved", "Kurulum kaydı kaydedildi"))
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if styled_primary_btn(ui, tr("Done", "Bitti"), palette).clicked() {
                                                action = WizardAction::Close;
                                            }
                                        },
                                    );
                                });
                            });
                        }

                        WizardStage::RunningUninstaller { detail } => {
                            modal_body(ui, width, |ui| {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(detail.as_str())
                                            .size(13.0)
                                            .strong()
                                            .color(palette.text_primary),
                                    );
                                });
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(
                                        tr("Tracking newly spawned uninstaller processes. Deep leftover scanning begins automatically on exit.", "Kaldırıcı ve başlattığı işlemler takip ediliyor. İşlemler bittiğinde kalıntı taraması başlayacak."),
                                    )
                                    .size(12.0)
                                    .color(palette.text_secondary),
                                );
                                ui.add_space(6.0);
                            });
                            paint_divider(ui, width, palette);
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    if styled_secondary_btn(ui, tr("Cancel", "İptal"), palette).clicked() {
                                        action = WizardAction::Cancel;
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if styled_secondary_btn(
                                                ui,
                                                "Skip Wait & Scan",
                                                palette,
                                            )
                                            .on_hover_text(
                                                tr("Proceed immediately to leftover scanning", "Doğrudan kalıntı taramasına geç"),
                                            )
                                            .clicked()
                                            {
                                                action = WizardAction::SkipWait;
                                            }
                                        },
                                    );
                                });
                            });
                        }

                        WizardStage::Scanning { percent, message } => {
                            modal_body(ui, width, |ui| {
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(
                                            tr("Scanning leftover files, Registry keys, Services & Scheduled Tasks...", "Dosyalar, kayıt defteri anahtarları, hizmetler ve zamanlanmış görevler taranıyor…"),
                                        )
                                        .size(12.5)
                                        .color(palette.text_primary),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(format!("{percent}%"))
                                                    .size(12.0)
                                                    .strong()
                                                    .color(palette.accent),
                                            );
                                        },
                                    );
                                });
                                ui.add_space(10.0);
                                let frac = (*percent as f32 / 100.0).clamp(0.0, 1.0);
                                paint_progress_bar(ui, width - 32.0, frac, palette);
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(message.as_str())
                                            .font(FontId::monospace(11.0))
                                            .color(palette.text_muted),
                                    )
                                    .truncate(),
                                );
                                ui.add_space(10.0);
                            });
                            paint_divider(ui, width, palette);
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("OS-critical Registry guards active")
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if styled_secondary_btn(ui, tr("Cancel", "İptal"), palette).clicked()
                                            {
                                                action = WizardAction::Cancel;
                                            }
                                        },
                                    );
                                });
                            });
                        }

                        WizardStage::Review {
                            items,
                            blocking_processes,
                            dry_preview,
                        } => {
                            if items.is_empty() {
                                modal_body(ui, width, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(10.0);
                                        paint_success_circle(ui, palette);
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Clean removal — no leftover traces found")
                                                .size(13.5)
                                                .strong()
                                                .color(palette.text_primary),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(
                                                tr("No remaining folders, shortcuts, startup items, or registry keys were detected.", "Kalan klasör, kısayol, başlangıç öğesi veya kayıt defteri anahtarı bulunamadı."),
                                            )
                                            .size(12.0)
                                            .color(palette.text_secondary),
                                        );
                                        ui.add_space(10.0);
                                    });
                                });
                                paint_divider(ui, width, palette);
                                modal_footer(ui, width, palette, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(tr("Inventory refreshed automatically", "Program listesi otomatik yenilendi"))
                                                .size(11.0)
                                                .color(palette.text_muted),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if styled_primary_btn(ui, tr("Done", "Bitti"), palette).clicked()
                                                {
                                                    action = WizardAction::Close;
                                                }
                                            },
                                        );
                                    });
                                });
                            } else {
                                let selected_count = items.iter().filter(|i| i.selected).count();
                                let selected_bytes: u64 = items
                                    .iter()
                                    .filter(|i| i.selected)
                                    .filter_map(|i| i.size_bytes)
                                    .sum();

                                modal_body(ui, width, |ui| {
                                    if !blocking_processes.is_empty() {
                                        egui::Frame::new()
                                            .fill(palette.warning_soft)
                                            .stroke(Stroke::new(1.0_f32, palette.warning))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(10, 6))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    let names: Vec<&str> = blocking_processes
                                                        .iter()
                                                        .take(3)
                                                        .map(|p| p.name.as_str())
                                                        .collect();
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} locking process(es): {}",
                                                            blocking_processes.len(),
                                                            names.join(", ")
                                                        ))
                                                        .size(11.5)
                                                        .color(palette.warning),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            if ui
                                                                .small_button(tr("Terminate", "Sonlandır"))
                                                                .clicked()
                                                            {
                                                                action =
                                                                    WizardAction::KillBlockingProcesses;
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                        ui.add_space(8.0);
                                    }

                                    // Summary strip card matching showcase
                                    egui::Frame::new()
                                        .fill(palette.bg_canvas)
                                        .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(11, 7))
                                        .show(ui, |ui| {
                                            ui.set_width(width - 54.0);
                                            ui.horizontal(|ui| {
                                                let prefix = if *dry_preview { tr("Preview", "Önizleme") } else { tr("Review", "İncele") };
                                                ui.label(
                                                    RichText::new(if selected_count == 0 {
                                                        tr("Select items below to remove them.", "Silinecek öğeleri aşağıdan seçin.").into()
                                                    } else { format!(
                                                        "{prefix} · {selected_count}/{} {} · {}",
                                                        items.len(), tr("selected", "seçili"),
                                                        format_bytes(selected_bytes)
                                                    ) })
                                                    .size(11.5)
                                                    .color(palette.text_primary),
                                                );
                                                if auto_backup_enabled {
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            egui::Frame::new()
                                                                .fill(palette.success_soft)
                                                                .corner_radius(CornerRadius::same(4))
                                                                .inner_margin(Margin::symmetric(
                                                                    7, 2,
                                                                ))
                                                                .show(ui, |ui| {
                                                                    ui.label(
                                                                        RichText::new(
                                                                            tr("✓ Automatic .reg backup", "✓ Otomatik .reg yedeği"),
                                                                        )
                                                                        .size(10.5)
                                                                        .color(palette.success),
                                                                    );
                                                                });
                                                        },
                                                    );
                                                }
                                            });
                                        });

                                    ui.add_space(9.0);

                                    // Grouped leftovers table container
                                    egui::Frame::new()
                                        .fill(palette.bg_canvas)
                                        .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::ZERO)
                                        .show(ui, |ui| {
                                            ui.set_width(width - 32.0);
                                            ScrollArea::vertical()
                                                .max_height((ctx.screen_rect().height() - if blocking_processes.is_empty() { 195.0 } else { 240.0 }).clamp(110.0, 252.0))
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    ui.spacing_mut().item_spacing.y = 0.0;

                                                    let fs_indices: Vec<usize> = items
                                                        .iter()
                                                        .enumerate()
                                                        .filter(|(_, i)| i.kind.is_filesystem())
                                                        .map(|(idx, _)| idx)
                                                        .collect();
                                                    let reg_indices: Vec<usize> = items
                                                        .iter()
                                                        .enumerate()
                                                        .filter(|(_, i)| i.kind.is_registry())
                                                        .map(|(idx, _)| idx)
                                                        .collect();
                                                    let task_indices: Vec<usize> = items
                                                        .iter()
                                                        .enumerate()
                                                        .filter(|(_, i)| i.kind.is_task())
                                                        .map(|(idx, _)| idx)
                                                        .collect();

                                                    if !fs_indices.is_empty() {
                                                        let fs_bytes: u64 = fs_indices
                                                            .iter()
                                                            .filter_map(|&i| items[i].size_bytes)
                                                            .sum();
                                                        render_group_section(
                                                            ui,
                                                            &format!(
                                                                "{} ({})",
                                                                tr("Files & Folders", "Dosya ve klasörler"), fs_indices.len()
                                                            ),
                                                            &format_bytes(fs_bytes),
                                                            &fs_indices,
                                                            items,
                                                            "File",
                                                            palette,
                                                        );
                                                    }
                                                    if !reg_indices.is_empty() {
                                                        render_group_section(
                                                            ui,
                                                            &format!(
                                                                "{} ({})",
                                                                tr("Registry, Startup & PATH", "Kayıt defteri, başlangıç ve PATH"), reg_indices.len()
                                                            ),
                                                            "Registry",
                                                            &reg_indices,
                                                            items,
                                                            "Key",
                                                            palette,
                                                        );
                                                    }
                                                    if !task_indices.is_empty() {
                                                        render_group_section(
                                                            ui,
                                                            &format!(
                                                                "Scheduled Tasks ({})",
                                                                task_indices.len()
                                                            ),
                                                            "Task Scheduler",
                                                            &task_indices,
                                                            items,
                                                            "Task",
                                                            palette,
                                                        );
                                                    }
                                                });
                                        });
                                });

                                paint_divider(ui, width, palette);
                                modal_footer(ui, width, palette, |ui| {
                                    ui.horizontal(|ui| {
                                        if styled_secondary_btn(ui, tr("Close", "Kapat"), palette).clicked() {
                                            action = WizardAction::Close;
                                        }
                                        if styled_secondary_btn(ui, tr("Export HTML…", "HTML olarak aktar…"), palette).clicked() {
                                            action = WizardAction::ExportLeftovers;
                                        }

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let del_btn = egui::Button::new(
                                                    RichText::new(format!(
                                                        "{} ({selected_count})", tr("Delete Selected", "Seçilenleri sil")
                                                    ))
                                                    .size(11.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(220, 38, 38))
                                                .stroke(Stroke::new(
                                                    1.0_f32,
                                                    Color32::from_rgb(239, 68, 68),
                                                ))
                                                .corner_radius(CornerRadius::same(5))
                                                .min_size(Vec2::new(0.0, 28.0));
                                                if ui
                                                    .add_enabled(selected_count > 0, del_btn)
                                                    .clicked()
                                                {
                                                    action = WizardAction::ConfirmDelete;
                                                }
                                                ui.add_space(4.0);
                                                if styled_secondary_btn(
                                                    ui,
                                                    tr("Select Safe Only", "Yalnızca güvenlileri seç"),
                                                    palette,
                                                )
                                                .clicked()
                                                {
                                                    for item in items.iter_mut() {
                                                        item.selected =
                                                            item.risk == RiskLevel::Safe;
                                                    }
                                                }
                                            },
                                        );
                                    });
                                });
                            }
                        }

                        WizardStage::Deleting { stopping } => {
                            modal_body(ui, width, |ui| {
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(if *stopping { tr("Stopping removal…", "Silme durduruluyor…") } else { tr("Backing up Registry & removing selected items...", "Kayıt defteri yedekleniyor ve seçilen öğeler siliniyor…") })
                                            .size(12.5)
                                            .strong()
                                            .color(palette.text_primary),
                                    );
                                });
                                ui.add_space(10.0);
                            });
                            modal_footer(ui, width, palette, |ui| {
                                if !*stopping && styled_secondary_btn(ui, tr("Stop removal", "Silmeyi durdur"), palette).clicked() {
                                    action = WizardAction::StopDeleting;
                                }
                            });
                        }

                        WizardStage::UninstallFailed { errors, succeeded, .. } => {
                            modal_body(ui, width, |ui| {
                                ui.label(tr("The uninstaller reported an error. Scan the failed programs for leftovers?", "Kaldırıcı hata bildirdi. Başarısız olan programların kalıntıları taransın mı?"));
                                ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                                    for error in errors { ui.label(error.as_str()); }
                                });
                            });
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    if styled_secondary_btn(ui, tr("Close", "Kapat"), palette).clicked() { action = WizardAction::Close; }
                                    if !succeeded.is_empty() && styled_secondary_btn(ui, tr("Scan successful only", "Yalnızca başarılı olanları tara"), palette).clicked() {
                                        action = WizardAction::ScanSuccessful;
                                    }
                                    if styled_primary_btn(ui, tr("Scan including failed", "Başarısız olanları da tara"), palette).clicked() { action = WizardAction::ForceAfterFailure; }
                                });
                            });
                        }

                        WizardStage::ConfirmTarget(app, path) => {
                            modal_body(ui, width, |ui| {
                                ui.strong(&app.display_name);
                                ui.add_space(6.0);
                                ui.label(path.display().to_string());
                                ui.add_space(10.0);
                                ui.label(tr("This target belongs to a registered program. Run its uninstaller and then scan for leftovers?", "Bu hedef kayıtlı bir programa ait. Programın kaldırıcısı çalıştırılıp kalıntılar taransın mı?"));
                            });
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    if styled_secondary_btn(ui, tr("Cancel", "İptal"), palette).clicked() { action = WizardAction::Close; }
                                    if styled_primary_btn(ui, tr("Run uninstaller", "Kaldırıcıyı çalıştır"), palette).clicked() { action = WizardAction::ConfirmTarget; }
                                });
                            });
                        }
                        WizardStage::ConfirmRemoveEntries(apps) => {
                            modal_body(ui, width, |ui| {
                                ui.label(tr("Remove these entries from the installed programs list? Applications and files are kept.", "Bu kayıtlar kurulu programlar listesinden kaldırılsın mı? Programlar ve dosyalar korunur."));
                                ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                                    for app in apps { ui.label(&app.display_name); }
                                });
                            });
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    if styled_secondary_btn(ui, tr("Cancel", "İptal"), palette).clicked() { action = WizardAction::Close; }
                                    if styled_primary_btn(ui, tr("Remove entries", "Liste kayıtlarını kaldır"), palette).clicked() { action = WizardAction::ConfirmRemoveEntries; }
                                });
                            });
                        }

                        WizardStage::Done(report) => {
                            modal_body(ui, width, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.add_space(12.0);
                                    paint_success_circle(ui, palette);
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            wizard.app_name,
                                            if report.cancelled { tr("removal stopped", "silme durduruldu") }
                                            else if report.failed_items.is_empty() { tr("removal finished", "silme tamamlandı") }
                                            else { tr("removal finished with errors", "silme hatalarla tamamlandı") }
                                        ))
                                        .size(14.0)
                                        .strong()
                                        .color(palette.text_primary),
                                    );
                                    ui.add_space(4.0);
                                    let reboot_note = if report.scheduled_on_reboot_count > 0 {
                                        format!(
                                            " · {} scheduled on reboot",
                                            report.scheduled_on_reboot_count
                                        )
                                    } else {
                                        String::new()
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "{} leftover items deleted{} · {} errors",
                                            report.removed_count,
                                            reboot_note,
                                            report.failed_items.len()
                                        ))
                                        .size(12.0)
                                        .color(palette.text_secondary),
                                    );
                                    if let Some(backup) = &report.backup_reg_path {
                                        ui.add_space(8.0);
                                        let name = backup
                                            .file_name()
                                            .and_then(|n| n.to_str())
                                            .unwrap_or("backup.reg");
                                        egui::Frame::new()
                                            .fill(palette.success_soft)
                                            .corner_radius(CornerRadius::same(4))
                                            .inner_margin(Margin::symmetric(9, 3))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Registry backup saved: {name}"
                                                    ))
                                                    .size(10.8)
                                                    .color(palette.success),
                                                );
                                            })
                                            .response
                                            .on_hover_text(backup.display().to_string());
                                    }
                                    ui.add_space(10.0);
                                });

                                if !report.failed_items.is_empty() {
                                    ui.add_space(4.0);
                                    egui::Frame::new()
                                        .fill(palette.bg_canvas)
                                        .stroke(Stroke::new(1.0_f32, palette.border_hairline))
                                        .corner_radius(CornerRadius::same(5))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            ScrollArea::vertical().max_height(100.0).show(ui, |ui| {
                                                for (path, err) in &report.failed_items {
                                                    ui.label(
                                                        RichText::new(format!("{path} — {err}"))
                                                            .font(FontId::monospace(10.5))
                                                            .color(palette.warning),
                                                    );
                                                }
                                            });
                                        });
                                }
                            });
                            paint_divider(ui, width, palette);
                            modal_footer(ui, width, palette, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(tr("Inventory refreshed automatically", "Program listesi otomatik yenilendi"))
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if styled_primary_btn(ui, tr("Done", "Bitti"), palette).clicked() {
                                                action = WizardAction::Close;
                                            }
                                        },
                                    );
                                });
                            });
                        }

                        WizardStage::Failed(err) => {
                            modal_body(ui, width, |ui| {
                                ui.label(
                                     RichText::new(tr("Uninstall did not complete", "Kaldırma tamamlanamadı"))
                                        .size(13.0)
                                        .strong()
                                        .color(palette.danger),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(err.as_str())
                                        .size(12.0)
                                        .color(palette.text_secondary),
                                );
                            });
                            paint_divider(ui, width, palette);
                            modal_footer(ui, width, palette, |ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if styled_secondary_btn(ui, tr("Close", "Kapat"), palette).clicked() {
                                            action = WizardAction::Close;
                                        }
                                    },
                                );
                            });
                        }
                    }
                });
        });

    action
}

fn paint_backdrop(ctx: &egui::Context, palette: &Palette) {
    let screen = ctx.screen_rect();
    let backdrop_rect = Rect::from_min_max(
        Pos2::new(screen.left(), screen.top() + TITLEBAR_HEIGHT),
        screen.right_bottom(),
    );
    egui::Area::new(egui::Id::new("wizard_modal_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(backdrop_rect.left_top())
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(backdrop_rect.size(), egui::Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, palette.bg_backdrop);
        });
}

fn render_step_pills(ui: &mut Ui, active: usize, palette: &Palette) {
    // right-to-left order
    let steps = [tr("Review & Clean", "İncele ve temizle"), tr("Deep Scan", "Ayrıntılı tara"), tr("Uninstall", "Kaldır")];
    for (rev_i, label) in steps.iter().enumerate() {
        let step_num = 2 - rev_i;
        let (prefix, color, strong) = if active > step_num {
            ("✓ ", palette.success, false)
        } else if active == step_num {
            ("● ", palette.text_primary, true)
        } else {
            ("", palette.text_muted, false)
        };
        let mut rt = RichText::new(format!("{prefix}{label}"))
            .size(10.5)
            .color(color);
        if strong {
            rt = rt.strong();
        }
        ui.label(rt);
        if rev_i < 2 {
            ui.label(RichText::new("›").size(10.5).color(palette.text_muted));
        }
    }
}

fn paint_progress_bar(ui: &mut Ui, width: f32, frac: f32, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(3), palette.bg_elevated);
    let fill_w = (rect.width() * frac.clamp(0.02, 1.0)).max(6.0);
    let fill_rect = Rect::from_min_size(rect.left_top(), Vec2::new(fill_w, rect.height()));
    ui.painter()
        .rect_filled(fill_rect, CornerRadius::same(3), palette.accent);
}

fn paint_success_circle(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), 19.0, palette.success_soft);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "✓",
        FontId::proportional(19.0),
        palette.success,
    );
}

fn styled_secondary_btn(ui: &mut Ui, label: &str, palette: &Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(palette.text_primary))
            .fill(palette.bg_elevated)
            .stroke(Stroke::new(1.0_f32, palette.border_hairline))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

fn styled_primary_btn(ui: &mut Ui, label: &str, palette: &Palette) -> egui::Response {
    let text_col = if palette.bg_canvas == Color32::BLACK {
        Color32::from_rgb(9, 9, 11)
    } else {
        Color32::WHITE
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).strong().color(text_col))
            .fill(palette.accent)
            .stroke(Stroke::new(1.0_f32, palette.accent))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(62.0, 28.0)),
    )
}

fn modal_body(ui: &mut Ui, width: f32, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(width - 32.0);
            add_contents(ui);
        });
}

fn modal_footer(ui: &mut Ui, width: f32, palette: &Palette, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(palette.bg_header)
        .corner_radius(CornerRadius {
            nw: 0,
            ne: 0,
            sw: 9,
            se: 9,
        })
        .inner_margin(Margin::symmetric(16, 10))
        .show(ui, |ui| {
            ui.set_width(width - 32.0);
            add_contents(ui);
        });
}

fn paint_divider(ui: &mut Ui, width: f32, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, palette.border_hairline);
}

fn render_group_section(
    ui: &mut Ui,
    title: &str,
    right_meta: &str,
    indices: &[usize],
    items: &mut [LeftoverItem],
    fallback_unit: &str,
    palette: &Palette,
) {
    let avail_w = ui.available_width();

    // Full-width group header bar matching showcase
    let (hdr_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 24.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(hdr_rect, CornerRadius::ZERO, palette.bg_header);
    ui.painter().line_segment(
        [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
        Stroke::new(1.0_f32, palette.border_subtle),
    );
    ui.painter().text(
        Pos2::new(hdr_rect.left() + 10.0, hdr_rect.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(10.5),
        palette.text_secondary,
    );
    ui.painter().text(
        Pos2::new(hdr_rect.right() - 10.0, hdr_rect.center().y),
        Align2::RIGHT_CENTER,
        right_meta,
        FontId::proportional(10.5),
        palette.text_secondary,
    );

    // Individual leftover rows
    for &idx in indices {
        let item = &mut items[idx];
        let (row_rect, row_resp) =
            ui.allocate_exact_size(Vec2::new(avail_w, 27.0), egui::Sense::click());
        let enabled = item.risk != RiskLevel::SystemCritical;
        if enabled && row_resp.clicked() {
            item.selected = !item.selected;
        }
        row_resp.context_menu(|ui| {
            if let Some(path) = item.fs_path.as_deref() {
                if ui.button(tr("Browse in Explorer", "Dosya Gezgini’nde aç")).clicked() {
                    if let Err(error) = uninstaller_core::open_in_explorer(path) {
                        ui.label(error.to_string());
                    } else { ui.close_menu(); }
                }
            } else if let (Some(hive), Some(subkey)) = (item.reg_hive, item.reg_subkey.as_deref()) {
                if ui.button(tr("Browse in Registry Editor", "Kayıt Defteri Düzenleyicisi’nde aç")).clicked() {
                    if let Err(error) = uninstaller_core::jump_to_registry(hive, subkey) {
                        ui.label(error.to_string());
                    } else { ui.close_menu(); }
                }
            }
            if ui.button(tr("Copy path", "Yolu kopyala")).clicked() {
                ui.ctx().copy_text(item.display_path.clone());
                ui.close_menu();
            }
        });
        if row_resp.hovered() {
            ui.painter()
                .rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_hover);
        }
        ui.painter().line_segment(
            [row_rect.left_bottom(), row_rect.right_bottom()],
            Stroke::new(1.0_f32, palette.border_subtle),
        );

        let cy = row_rect.center().y;
        // Crisp custom checkbox
        let chk_rect = Rect::from_center_size(Pos2::new(row_rect.left() + 17.0, cy), Vec2::splat(13.0));
        if item.selected {
            ui.painter()
                .rect_filled(chk_rect, CornerRadius::same(3), palette.accent);
            ui.painter().text(
                chk_rect.center(),
                Align2::CENTER_CENTER,
                "✓",
                FontId::proportional(9.5),
                Color32::WHITE,
            );
        } else {
            ui.painter().rect_stroke(
                chk_rect,
                CornerRadius::same(3),
                Stroke::new(1.0_f32, palette.border_focus),
                egui::StrokeKind::Inside,
            );
        }

        // Right-aligned size / unit label
        let size_text = item
            .size_bytes
            .map(format_bytes)
            .unwrap_or_else(|| if item.env_path_entry.is_some() { "PATH" } else { fallback_unit }.to_string());
        let size_right = row_rect.right() - 10.0;
        ui.painter().text(
            Pos2::new(size_right, cy),
            Align2::RIGHT_CENTER,
            size_text,
            FontId::proportional(10.5),
            palette.text_muted,
        );

        // Right-aligned Risk pill (just left of size column)
        let (fg, bg) = palette.risk_colors(item.risk);
        let badge_text = if let Some(adj) = &item.adjudication {
            format!("{} {:.0}%", item.risk.label(), adj.belongs_probability * 100.0)
        } else {
            item.risk.label().to_string()
        };
        let badge_w = if item.adjudication.is_some() { 58.0 } else { 42.0 };
        let badge_rect = Rect::from_center_size(
            Pos2::new(size_right - 60.0 - badge_w * 0.5, cy),
            Vec2::new(badge_w, 15.5),
        );
        ui.painter()
            .rect_filled(badge_rect, CornerRadius::same(3), bg);
        ui.painter().text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge_text,
            FontId::proportional(9.5),
            fg,
        );

        // Monospace path truncated cleanly between checkbox and risk pill
        let path_clip = Rect::from_min_max(
            Pos2::new(chk_rect.right() + 9.0, row_rect.top()),
            Pos2::new(badge_rect.left() - 10.0, row_rect.bottom()),
        );
        let galley = ui.painter().layout_no_wrap(
            item.display_path.clone(),
            FontId::monospace(10.8),
            palette.text_primary,
        );
        ui.painter().with_clip_rect(path_clip).galley(
            Pos2::new(path_clip.left(), cy - galley.size().y * 0.5),
            galley,
            palette.text_primary,
        );

        let tip = item
            .adjudication
            .as_ref()
            .map(|a| format!("{}\n{} — {}", item.display_path, a.provider, a.note))
            .unwrap_or_else(|| format!("{}\n{}", item.display_path, item.reason));
        row_resp.on_hover_text(tip);
    }
}
