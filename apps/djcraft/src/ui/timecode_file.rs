//! Settings → Audio → Inputs / DVS → "Timecode file": write the DjCraft timecode signal to a WAV
//! file from the window. The write is a background job of the session (`dvs.timecode.generate`,
//! `dvs.timecode.state`, `dvs.timecode.cancel`), so the window keeps running: this panel picks the
//! length and rate, shows the size the file will have, asks where to save it, then shows progress
//! with Cancel and, in the end, what happened.

use super::{a11y, theme};
use crate::app::DjCraftApp;
use djcraft_i18n::{msg, tr, trf};
use djcraft_session::dvs::{format_bytes, timecode_file_bytes, MAX_WAV_BYTES};
use djcraft_session::timecode_job;
use egui::{RichText, Ui};
use serde_json::json;

/// Sample rates offered (44.1 kHz is a CD's).
const RATES: [u32; 4] = [44_100, 48_000, 96_000, 192_000];

/// What the panel remembers between frames (view state: the job itself is the session's).
pub struct TimecodeFileUi {
    /// Length in minutes.
    pub minutes: f64,
    /// Sample rate in Hz.
    pub rate: u32,
}

impl Default for TimecodeFileUi {
    fn default() -> Self {
        Self { minutes: 30.0, rate: 44_100 }
    }
}

/// The collapsible "Timecode file" panel.
pub fn section(app: &mut DjCraftApp, ui: &mut Ui) {
    egui::CollapsingHeader::new(RichText::new(tr("Timecode file")).strong())
        .id_salt("dvs_timecode_file")
        .default_open(false)
        .show(ui, |ui| body(app, ui));
}

fn body(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.label(
        RichText::new(tr(
            "The DjCraft timecode signal lets a record, CD or file control a deck. Save it to a WAV file, then burn it to a CD, play it from a media player, or have it cut to vinyl. Commercial timecode records work in relative mode only; absolute mode needs this signal.",
        ))
        .small()
        .color(theme::tokens().dim),
    );
    let job = timecode_job::status(app);
    let state = job["state"].as_str().unwrap_or("idle").to_string();
    let running = state == "running";
    let mut minutes = app.view.timecode_file.minutes;
    let mut rate = app.view.timecode_file.rate;
    egui::Grid::new("dvs_timecode_file_grid").num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
        ui.label(tr("Length"));
        ui.add_enabled_ui(!running, |ui| {
            let r = ui.add(
                egui::DragValue::new(&mut minutes)
                    .range(0.1..=120.0)
                    .speed(0.5)
                    .max_decimals(1)
                    .suffix(tr(" min")),
            );
            a11y::name(&r, tr("Timecode file length in minutes"));
        });
        ui.end_row();

        ui.label(tr("Sample rate"));
        ui.add_enabled_ui(!running, |ui| {
            let combo = egui::ComboBox::from_id_salt("dvs_timecode_file_rate")
                .selected_text(trf!("{rate} Hz", rate = rate))
                .show_ui(ui, |ui| {
                    for r in RATES {
                        let label = if r == 44_100 {
                            trf!("{rate} Hz (CD)", rate = r)
                        } else {
                            trf!("{rate} Hz", rate = r)
                        };
                        ui.selectable_value(&mut rate, r, label);
                    }
                });
            a11y::combo(&combo.response, tr("Timecode file sample rate"), &trf!("{rate} Hz", rate = rate));
        });
        ui.end_row();

        // The generator writes one format only.
        ui.label(tr("Format"));
        ui.label(tr("16-bit stereo WAV"));
        ui.end_row();

        let bytes = timecode_file_bytes(minutes, rate);
        ui.label(tr("File size"));
        if bytes > MAX_WAV_BYTES {
            ui.label(
                RichText::new(trf!(
                    "about {size}: too big for a WAV file (4 GiB), shorten it or lower the rate",
                    size = format_bytes(bytes)
                ))
                .color(theme::tokens().bad),
            );
        } else {
            ui.label(trf!("about {size}", size = format_bytes(bytes)));
        }
        ui.end_row();
    });
    app.view.timecode_file.minutes = minutes;
    app.view.timecode_file.rate = rate;

    if running {
        let p = job["progress"].as_f64().unwrap_or(0.0) as f32;
        let percent = format!("{:.0}", p * 100.0);
        ui.horizontal(|ui| {
            let bar = ui.add(
                egui::ProgressBar::new(p)
                    .desired_width(theme::tokens().field_md)
                    .text(RichText::new(trf!("writing {percent}%", percent = percent.clone())).small()),
            );
            a11y::name(&bar, &trf!("Writing the timecode file, {percent} percent", percent = percent));
            let cancel = ui.button(tr("Cancel"));
            a11y::button(&cancel, tr("Cancel: stop writing the timecode file and delete the partial file"));
            if cancel.clicked() {
                app.run("dvs.timecode.cancel", json!({}));
            }
        });
        ui.ctx().request_repaint();
        ui.add_space(theme::tokens().space_sm);
        return;
    }
    let too_big = timecode_file_bytes(minutes, rate) > MAX_WAV_BYTES;
    ui.horizontal(|ui| {
        let save = ui.add_enabled(!too_big, egui::Button::new(tr("Save as…")));
        a11y::button(&save, tr("Save as: choose where to write the timecode file, then start"));
        if save.clicked() {
            let picked = rfd::FileDialog::new()
                .add_filter(tr("WAV audio"), &["wav"])
                .set_file_name("djcraft-timecode.wav")
                .save_file();
            if let Some(path) = picked {
                app.run(
                    "dvs.timecode.generate",
                    json!({"path": path, "minutes": minutes, "sample_rate": rate}),
                );
            }
        }
    });
    // How the last job ended, in words (not colour alone).
    match state.as_str() {
        "done" => {
            let path = job["path"].as_str().unwrap_or_default();
            let bytes = job["estimated_bytes"].as_u64().unwrap_or(0);
            ui.label(trf!("Saved {path} ({size}).", path = path, size = format_bytes(bytes)));
        }
        "failed" => {
            let error = job["error"].as_str().unwrap_or_default();
            ui.label(
                RichText::new(trf!("Could not write the file: {error}", error = msg(error)))
                    .color(theme::tokens().bad),
            );
        }
        "cancelled" => {
            ui.label(RichText::new(tr("Cancelled: no file was kept.")).color(theme::tokens().dim));
        }
        _ => {}
    }
    ui.add_space(theme::tokens().space_sm);
}
