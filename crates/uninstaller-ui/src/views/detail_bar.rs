use crate::{language::text as tr, theme::Palette};
use crate::views::UiAction;
use egui::{CornerRadius, RichText, Stroke, Ui};
use uninstaller_core::{format_bytes, AppEntry};

pub struct StatusBarProps<'a> {
    pub shown_count: usize,
    pub total_count: usize,
    pub selected_count: usize,
    pub total_size_bytes: u64,
    pub is_enriching: bool,
    pub is_elevated: bool,
    pub selected_app: Option<&'a AppEntry>,
    pub status_notice: Option<&'a str>,
}

pub fn render_detail_bar(
    ui: &mut Ui,
    props: StatusBarProps<'_>,
    palette: &Palette,
) -> Vec<UiAction> {
    let mut actions = Vec::new();

    ui.horizontal_centered(|ui| {
        if props.selected_count >= 2 {
            ui.label(
                RichText::new(format!("{} {}", props.selected_count, tr("selected", "seçili")))
                    .size(11.5)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.add_space(4.0);
            let batch_btn = egui::Button::new(
                RichText::new(tr("Batch Uninstall", "Toplu kaldır"))
                    .size(11.0)
                    .color(palette.danger),
            )
            .fill(palette.danger_soft)
            .stroke(Stroke::new(1.0_f32, palette.danger))
            .corner_radius(CornerRadius::same(4));
            if ui.add(batch_btn).clicked() {
                actions.push(UiAction::BatchUninstall { quiet: true });
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(tr("Clear", "Seçimi temizle"))
                            .size(11.0)
                            .color(palette.text_secondary),
                    )
                    .frame(false),
                )
                .clicked()
            {
                actions.push(UiAction::ClearSelection);
            }
        } else {
            if props.is_enriching {
                ui.spinner();
            }

            let count_text = if props.shown_count == props.total_count {
                format!(
                    "{} {}  ·  {}",
                    props.total_count,
                    tr("programs", "program"),
                    format_bytes(props.total_size_bytes)
                )
            } else {
                format!(
                    "{} {}/{}  ·  {}",
                    tr("Showing", "Gösterilen"),
                    props.shown_count,
                    props.total_count,
                    format_bytes(props.total_size_bytes)
                )
            };
            ui.label(
                RichText::new(count_text)
                    .size(11.5)
                    .color(palette.text_secondary),
            );
        }

        if let Some(notice) = props.status_notice {
            ui.separator();
            ui.label(RichText::new(notice).size(11.5).color(palette.accent));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (priv_label, priv_color) = if props.is_elevated {
                (tr("Administrator", "Yönetici"), palette.success)
            } else {
                (tr("Standard", "Standart"), palette.text_muted)
            };
            ui.label(RichText::new(priv_label).size(11.0).color(priv_color));

            if let Some(app) = props.selected_app {
                if let Some(loc) = &app.install_location {
                    ui.separator();
                    let path_str = loc.display().to_string();
                    let truncated = truncate_middle(&path_str, 54);
                    ui.label(
                        RichText::new(truncated)
                            .size(11.0)
                            .color(palette.text_muted),
                    )
                    .on_hover_text(path_str);
                }
            }
        });
    });

    actions
}

fn truncate_middle(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(3) / 2;
    let start: String = chars[..keep].iter().collect();
    let end: String = chars[chars.len() - keep..].iter().collect();
    format!("{start}...{end}")
}
