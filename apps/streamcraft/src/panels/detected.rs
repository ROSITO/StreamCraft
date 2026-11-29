use std::collections::HashMap;
use std::time::Instant;

use egui::RichText;
use streamcraft_core::media::models::DetectedMedia;

use crate::detect;
use crate::theme::{self, ACCENT, BORDER, MUTED, PANEL, TEXT};

pub enum DetectedAction {
    None,
    OpenDownload(usize),
    Clear,
}

/// Slide-in length for a new card, then how long its accent border fades.
const SLIDE_S: f32 = 0.25;
const GLOW_S: f32 = 1.5;

pub fn show(
    ui: &mut egui::Ui,
    detected: &[DetectedMedia],
    appeared: &HashMap<String, Instant>,
) -> DetectedAction {
    let mut action = DetectedAction::None;
    ui.painter().rect_filled(ui.max_rect(), 0.0, PANEL);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.heading(RichText::new("Detected").color(TEXT).size(18.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(12.0);
            if theme::ghost_button(ui, "Clear").clicked() {
                action = DetectedAction::Clear;
            }
        });
    });
    ui.add_space(8.0);
    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if detected.is_empty() {
                ui.add_space(24.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Play a video — streams appear here.")
                            .color(MUTED)
                            .size(13.0),
                    );
                });
                return;
            }
            for (i, m) in detected.iter().enumerate() {
                ui.add_space(8.0);
                // Age of the card drives a short slide + fade, then an accent border that
                // fades out, so a new stream (or a Rescan result) is noticed.
                let age = appeared
                    .get(m.source_url.as_str())
                    .map_or(f32::MAX, |t| t.elapsed().as_secs_f32());
                let slide = ease_out((age / SLIDE_S).min(1.0));
                let glow = 1.0 - (age / GLOW_S).min(1.0);
                if glow > 0.0 {
                    ui.ctx().request_repaint();
                }
                let border = lerp_color(BORDER, ACCENT, glow);
                let shift = ((1.0 - slide) * 28.0) as i8;
                ui.scope(|ui| {
                ui.multiply_opacity(slide);
                egui::Frame::new()
                    .fill(crate::theme::ELEVATED)
                    .stroke(egui::Stroke::new(1.0 + glow, border))
                    .corner_radius(10.0)
                    .inner_margin(12.0)
                    .outer_margin(egui::Margin { left: 12 + shift, right: 12 - shift, top: 0, bottom: 0 })
                    .show(ui, |ui| {
                        // Every card spans the panel; long text is cut, not widening it.
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(detect::kind_label(m.kind))
                                .color(ACCENT)
                                .size(11.0)
                                .strong(),
                        );
                        if let Some(t) = &m.suggested_title {
                            ui.add(
                                egui::Label::new(RichText::new(t).color(TEXT).size(13.0).strong())
                                    .truncate(),
                            );
                        }
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(m.source_url.as_str())
                                    .color(MUTED)
                                    .monospace()
                                    .size(11.0),
                            )
                            .truncate(), // egui shows the full URL on hover
                        );
                        if let Some(n) = m.segment_count {
                            ui.label(RichText::new(format!("{n} segments")).color(MUTED).size(11.0));
                        }
                        ui.add_space(8.0);
                        if matches!(m.protection, streamcraft_core::MediaProtection::Drm { .. }) {
                            ui.label(
                                RichText::new(streamcraft_core::media::protection::REFUSAL_MESSAGE)
                                    .color(theme::BAD)
                                    .size(12.0),
                            );
                        } else if theme::primary_button(ui, "Download").clicked() {
                            action = DetectedAction::OpenDownload(i);
                        }
                    });
                });
            }
        });
    action
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}
