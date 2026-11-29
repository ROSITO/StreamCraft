//! "Batch…" sheet: paste many URLs, one per line; per-line queue status.

use std::sync::{Arc, Mutex};

use egui::RichText;

use crate::theme::{self, BAD, BORDER, MUTED, OK, PANEL, TEXT};

#[derive(Clone)]
pub enum LineStatus {
    Pending,
    Queued,
    Failed(String),
}

#[derive(Default)]
pub struct BatchSheet {
    pub text: String,
    /// Shared with the async workers that resolve + enqueue each line.
    pub lines: Arc<Mutex<Vec<(String, LineStatus)>>>,
}

pub enum BatchAction {
    None,
    Close,
    Run,
}

pub fn show(ui: &mut egui::Ui, sheet: &mut BatchSheet) -> BatchAction {
    let mut action = BatchAction::None;
    let full = ui.max_rect();
    ui.painter()
        .rect_filled(full, 0.0, egui::Color32::from_black_alpha(160));
    let w = 560.0_f32.min(full.width() - 40.0);
    let h = 560.0_f32.min(full.height() - 40.0);
    let panel = egui::Rect::from_center_size(full.center(), egui::vec2(w, h));

    egui::Area::new(egui::Id::unique(egui::IdSalt::new("batch_sheet")))
        .fixed_pos(panel.min)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .corner_radius(12.0)
                .inner_margin(18.0)
                .show(ui, |ui| {
                    ui.set_width(w - 36.0);
                    ui.set_max_height(h - 36.0);
                    ui.heading(RichText::new("Batch download").color(TEXT).size(20.0));
                    ui.label(
                        RichText::new(
                            "One stream URL per line (.m3u8, .mpd, .mp4). Page URLs are skipped: open them in Browse.",
                        )
                        .color(MUTED)
                        .size(12.0),
                    );
                    ui.add_space(8.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut sheet.text)
                            .desired_rows(8)
                            .desired_width(f32::INFINITY)
                            .hint_text("https://cdn.example/a.m3u8\nhttps://cdn.example/b.mp4"),
                    );
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .max_height(h - 300.0)
                        .show(ui, |ui| {
                            for (url, st) in sheet.lines.lock().unwrap().iter() {
                                ui.horizontal(|ui| {
                                    let (txt, c) = match st {
                                        LineStatus::Pending => ("working…".to_string(), MUTED),
                                        LineStatus::Queued => ("queued".to_string(), OK),
                                        LineStatus::Failed(e) => (format!("failed: {e}"), BAD),
                                    };
                                    ui.label(RichText::new(txt).color(c).size(11.0));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(url).color(MUTED).monospace().size(11.0),
                                        )
                                        .truncate(),
                                    );
                                });
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if theme::primary_button(ui, "Queue all").clicked() {
                            action = BatchAction::Run;
                        }
                        if theme::ghost_button(ui, "Close").clicked() {
                            action = BatchAction::Close;
                        }
                    });
                });
        });
    action
}
