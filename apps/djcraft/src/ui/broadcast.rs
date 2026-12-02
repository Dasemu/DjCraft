//! Broadcast UI: the LIVE button in the top bar and the settings section.

use super::theme;
use crate::app::DjCraftApp;
use djcraft_broadcast::{BroadcastState, Codec};
use egui::RichText;

fn fmt_uptime(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn fmt_bytes(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    } else {
        format!("{:.0} kB", b as f64 / 1024.0)
    }
}

/// LIVE button next to REC: toggles streaming, colour shows the state.
pub fn live_button(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let snap = app.broadcast.broadcaster.as_ref().map(|b| b.status());
    let state = snap.as_ref().map(|s| s.state).unwrap_or(BroadcastState::Idle);
    let (fill, text_color) = match state {
        BroadcastState::Idle => (theme::tokens().broadcast_idle, theme::tokens().text_strong),
        BroadcastState::Connecting | BroadcastState::Reconnecting => {
            (theme::tokens().broadcast_connecting, theme::readable_on(theme::tokens().broadcast_connecting))
        }
        BroadcastState::Live => {
            (theme::tokens().broadcast_live, theme::readable_on(theme::tokens().broadcast_live))
        }
        BroadcastState::Error => {
            (theme::tokens().broadcast_error, theme::readable_on(theme::tokens().broadcast_error))
        }
    };
    let label = match (&snap, state) {
        (Some(s), BroadcastState::Live) => {
            format!("((•)) LIVE {}", fmt_uptime(s.uptime.map(|u| u.as_secs()).unwrap_or(0)))
        }
        (_, BroadcastState::Connecting) => "((•)) CONNECTING".into(),
        (_, BroadcastState::Reconnecting) => "((•)) RECONNECTING".into(),
        (_, BroadcastState::Error) => "((•)) LIVE ERROR".into(),
        _ => "((•)) LIVE".into(),
    };
    let mut tip = String::new();
    let cfg = &app.config.broadcast;
    match &snap {
        None => {
            tip.push_str(&format!(
                "Stream the master to {}\nClick to go live. Configure in Settings → Broadcast.",
                cfg.listen_url()
            ));
        }
        Some(s) => {
            tip.push_str(&format!("State: {}\n", s.state.label()));
            if let Some(u) = s.uptime {
                tip.push_str(&format!("Uptime: {}\n", fmt_uptime(u.as_secs())));
            }
            tip.push_str(&format!(
                "{} {} kbps · sending {:.0} kbps\nSent: {} · buffered: {}\n",
                cfg.codec.label(),
                cfg.bitrate_kbps(),
                s.kbps,
                fmt_bytes(s.bytes_sent),
                fmt_bytes(s.buffered_bytes)
            ));
            let engine_dropped =
                app.engine.shared().broadcast_dropped_samples.load(std::sync::atomic::Ordering::Relaxed) / 2;
            if s.dropped_frames > 0 || engine_dropped > 0 {
                let sr = app.sample_rate().max(1) as f64;
                tip.push_str(&format!(
                    "Dropped audio: {:.1} s (network) + {:.1} s (tap)\n",
                    s.dropped_frames as f64 / sr,
                    engine_dropped as f64 / sr
                ));
            }
            if s.reconnects > 0 {
                tip.push_str(&format!("Reconnects: {}\n", s.reconnects));
            }
            if let Some(np) = &s.now_playing {
                tip.push_str(&format!("Now playing: {np}\n"));
            }
            if let Some(e) = &s.last_error {
                tip.push_str(&format!("Last error: {e}\n"));
            }
            if let Some(e) = &s.metadata_error {
                tip.push_str(&format!("Metadata error: {e}\n"));
            }
            if !s.message.is_empty() {
                tip.push_str(&s.message);
                tip.push('\n');
            }
            tip.push_str("Click to disconnect.");
        }
    }
    if ui
        .add(egui::Button::new(RichText::new(label).color(text_color)).fill(fill))
        .on_hover_text(tip)
        .clicked()
    {
        app.run("broadcast.toggle", serde_json::json!({}));
    }
}

/// "Broadcast" section of the Settings window.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut changed = false;
    let before = app.config.broadcast.clone();
    let mut edited = before.clone();
    let live = app.broadcast.broadcaster.is_some();
    let title = if live { "Broadcast (live)" } else { "Broadcast" };
    let header = egui::CollapsingHeader::new(RichText::new(title).heading()).id_salt("bc_section");
    header.default_open(live).show(ui, |ui| {
        ui.add_enabled_ui(!live, |ui| {
            let cfg = &mut edited;
            egui::Grid::new("broadcast_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Host / port");
                ui.horizontal(|ui| {
                    changed |=
                        ui.add(egui::TextEdit::singleline(&mut cfg.host).desired_width(220.0)).changed();
                    changed |= ui.add(egui::DragValue::new(&mut cfg.port).range(1..=65535)).changed();
                    changed |= ui.checkbox(&mut cfg.tls, "TLS (https)").changed();
                });
                ui.end_row();

                ui.label("Mount point");
                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.mount).desired_width(220.0)).changed();
                ui.end_row();
                ui.label("User");
                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.user).desired_width(220.0)).changed();
                ui.end_row();

                ui.label("Password");
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.password).password(true).desired_width(220.0))
                    .changed();
                ui.end_row();

                ui.label("Stream name");
                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.name).desired_width(300.0)).changed();
                ui.end_row();
                ui.label("Description");
                changed |=
                    ui.add(egui::TextEdit::singleline(&mut cfg.description).desired_width(300.0)).changed();
                ui.end_row();
                ui.label("Genre");
                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.genre).desired_width(220.0)).changed();
                ui.end_row();
                ui.label("Web site");
                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.url).desired_width(300.0)).changed();
                ui.end_row();

                ui.label("Format");
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("bc_codec").selected_text(cfg.codec.label()).show_ui(
                        ui,
                        |ui| {
                            for c in Codec::ALL {
                                if ui.selectable_value(&mut cfg.codec, c, c.label()).changed() {
                                    cfg.bitrate = c.nearest_bitrate(cfg.bitrate);
                                    changed = true;
                                }
                            }
                        },
                    );
                    egui::ComboBox::from_id_salt("bc_bitrate")
                        .selected_text(format!("{} kbps", cfg.bitrate_kbps()))
                        .show_ui(ui, |ui| {
                            for &b in cfg.codec.bitrates() {
                                changed |=
                                    ui.selectable_value(&mut cfg.bitrate, b, format!("{b} kbps")).changed();
                            }
                        });
                    ui.label(RichText::new("stereo").small().color(theme::tokens().dim));
                });
                ui.end_row();

                ui.label("Options");
                ui.vertical(|ui| {
                    changed |= ui.checkbox(&mut cfg.public, "List in public directories").changed();
                    changed |=
                        ui.checkbox(&mut cfg.send_metadata, "Send \"now playing\" (on-air deck)").changed();
                });
                ui.end_row();
            });
            if let Some(w) = cfg.warning() {
                ui.label(RichText::new(w).small().color(theme::tokens().warn));
            }
            if let Err(e) = cfg.validate() {
                ui.label(RichText::new(format!("Not ready: {e}")).small().color(theme::tokens().dim));
            }
        });
        if live {
            ui.label(
                RichText::new("Disconnect (LIVE button) to change the broadcast settings.")
                    .small()
                    .color(theme::tokens().dim),
            );
        }
    });
    if changed {
        // `broadcast.configure` owns these settings (it validates and keeps the format and
        // bitrate in step); send it what changed.
        let mut p = serde_json::Map::new();
        let (b, e) = (&before, &edited);
        macro_rules! diff {
            ($($f:ident),*) => {$( if b.$f != e.$f { p.insert(stringify!($f).into(), serde_json::json!(e.$f)); } )*};
        }
        diff!(
            host,
            port,
            tls,
            mount,
            user,
            password,
            name,
            description,
            genre,
            url,
            bitrate,
            public,
            send_metadata
        );
        if b.codec != e.codec {
            p.insert("format".into(), serde_json::json!(e.codec.id()));
            p.remove("bitrate");
        }
        if !p.is_empty() {
            app.run("broadcast.configure", serde_json::Value::Object(p));
        }
    }
}
