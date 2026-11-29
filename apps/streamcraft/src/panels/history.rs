//! History tab: completed downloads from `DownloadHistoryStore`, newest first.

use egui::RichText;
use streamcraft_core::store::history::{DownloadHistoryStore, HistoryEntry};

use crate::theme::{self, BORDER, ELEVATED, MUTED, TEXT};

#[derive(Default)]
pub struct HistoryUi {
    pub search: String,
}

pub enum HistoryAction {
    None,
    Open(String),
    ShowInFolder(String),
    /// Re-resolve this source URL (stream) or navigate to it (page).
    Redownload(String),
}

fn matches(e: &HistoryEntry, q: &str) -> bool {
    q.is_empty() || e.title.to_lowercase().contains(q) || e.source_url.to_lowercase().contains(q)
}

pub fn show(
    ui: &mut egui::Ui,
    store: &mut DownloadHistoryStore,
    state: &mut HistoryUi,
) -> HistoryAction {
    let mut action = HistoryAction::None;
    let mut remove = None;
    let mut clear = false;
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.add_space(24.0);
        ui.heading(RichText::new("History").color(TEXT).size(22.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(24.0);
            if !store.entries.is_empty() && theme::ghost_button(ui, "Clear all").clicked() {
                clear = true;
            }
        });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(24.0);
        ui.add(
            egui::TextEdit::singleline(&mut state.search)
                .hint_text("Search title or URL")
                .desired_width(ui.available_width() - 24.0),
        );
    });
    ui.add_space(12.0);

    let q = state.search.trim().to_lowercase();
    let shown: Vec<&HistoryEntry> = store.entries.iter().filter(|e| matches(e, &q)).collect();
    if shown.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            let msg = if store.entries.is_empty() {
                "No downloads yet."
            } else {
                "No match."
            };
            ui.label(RichText::new(msg).color(MUTED));
        });
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for e in shown {
                egui::Frame::new()
                    .fill(ELEVATED)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .corner_radius(10.0)
                    .inner_margin(14.0)
                    .outer_margin(egui::Margin::symmetric(24, 0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                RichText::new(&e.title).color(TEXT).size(13.0).strong(),
                            )
                            .truncate(),
                        );
                        let when = e
                            .completed_at
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string();
                        ui.label(RichText::new(when).color(MUTED).size(11.0));
                        ui.add(
                            egui::Label::new(
                                RichText::new(&e.source_url).color(MUTED).monospace().size(11.0),
                            )
                            .truncate(),
                        );
                        ui.add(
                            egui::Label::new(RichText::new(&e.output_path).color(MUTED).size(11.0))
                                .truncate(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let exists = std::path::Path::new(&e.output_path).exists();
                            ui.add_enabled_ui(exists, |ui| {
                                if theme::primary_button(ui, "Open").clicked() {
                                    action = HistoryAction::Open(e.output_path.clone());
                                }
                                if theme::ghost_button(ui, "Show in folder").clicked() {
                                    action = HistoryAction::ShowInFolder(e.output_path.clone());
                                }
                            });
                            if theme::ghost_button(ui, "Re-download").clicked() {
                                action = HistoryAction::Redownload(e.source_url.clone());
                            }
                            if theme::ghost_button(ui, "Remove").clicked() {
                                remove = Some(e.id);
                            }
                        });
                    });
                ui.add_space(10.0);
            }
        });

    if clear {
        store.clear();
        let _ = store.save();
    } else if let Some(id) = remove {
        store.remove(id);
        let _ = store.save();
    }
    action
}
