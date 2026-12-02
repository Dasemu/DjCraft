//! Broadcast UI: the LIVE button in the top bar and the settings section.

use super::a11y::Named;
use super::theme;
use crate::app::DjCraftApp;
use djcraft_broadcast::{BroadcastState, Codec};
use djcraft_i18n::{msg, tr, trf};
use egui::RichText;

fn fmt_uptime(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn fmt_bytes(b: u64) -> String {
    if b >= 1 << 20 {
        trf!("{size} MB", size = format!("{:.1}", b as f64 / (1u64 << 20) as f64))
    } else {
        trf!("{size} kB", size = format!("{:.0}", b as f64 / 1024.0))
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
            trf!("((•)) LIVE {uptime}", uptime = fmt_uptime(s.uptime.map(|u| u.as_secs()).unwrap_or(0)))
        }
        (_, BroadcastState::Connecting) => tr("((•)) CONNECTING").into(),
        (_, BroadcastState::Reconnecting) => tr("((•)) RECONNECTING").into(),
        (_, BroadcastState::Error) => tr("((•)) LIVE ERROR").into(),
        _ => tr("((•)) LIVE").into(),
    };
    let mut tip = String::new();
    let cfg = &app.config.broadcast;
    match &snap {
        None => {
            tip.push_str(&trf!(
                "Stream the master to {url}\nClick to go live. Configure in Settings → Broadcast.",
                url = cfg.listen_url()
            ));
        }
        Some(s) => {
            tip.push_str(&trf!("State: {state}\n", state = tr(s.state.label())));
            if let Some(u) = s.uptime {
                tip.push_str(&trf!("Uptime: {uptime}\n", uptime = fmt_uptime(u.as_secs())));
            }
            tip.push_str(&trf!(
                "{codec} {bitrate} kbps · sending {rate} kbps\nSent: {sent} · buffered: {buffered}\n",
                codec = cfg.codec.label(),
                bitrate = cfg.bitrate_kbps(),
                rate = format!("{:.0}", s.kbps),
                sent = fmt_bytes(s.bytes_sent),
                buffered = fmt_bytes(s.buffered_bytes)
            ));
            let engine_dropped =
                app.engine.shared().broadcast_dropped_samples.load(std::sync::atomic::Ordering::Relaxed) / 2;
            if s.dropped_frames > 0 || engine_dropped > 0 {
                let sr = app.sample_rate().max(1) as f64;
                tip.push_str(&trf!(
                    "Dropped audio: {network} s (network) + {tap} s (tap)\n",
                    network = format!("{:.1}", s.dropped_frames as f64 / sr),
                    tap = format!("{:.1}", engine_dropped as f64 / sr)
                ));
            }
            if s.reconnects > 0 {
                tip.push_str(&trf!("Reconnects: {count}\n", count = s.reconnects));
            }
            if let Some(np) = &s.now_playing {
                tip.push_str(&trf!("Now playing: {track}\n", track = np));
            }
            if let Some(e) = &s.last_error {
                tip.push_str(&trf!("Last error: {e}\n", e = msg(e)));
            }
            if let Some(e) = &s.metadata_error {
                tip.push_str(&trf!("Metadata error: {e}\n", e = msg(e)));
            }
            if !s.message.is_empty() {
                tip.push_str(&msg(&s.message));
                tip.push('\n');
            }
            tip.push_str(tr("Click to disconnect."));
        }
    }
    let r = ui.add(egui::Button::new(RichText::new(label).color(text_color)).fill(fill));
    // Accessibility: the state in words (the fill colour is not the only signal).
    let name = trf!("LIVE: broadcast, {state}", state = tr(state.label()));
    super::a11y::toggle(&r, &name, state == BroadcastState::Live);
    super::a11y::describe(&r, &tip);
    if r.clicked() {
        app.run("broadcast.toggle", serde_json::json!({}));
    }
}

/// "Broadcast" section of the Settings window.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut changed = false;
    let before = app.config.broadcast.clone();
    let mut edited = before.clone();
    let live = app.broadcast.broadcaster.is_some();
    let title = if live { tr("Broadcast (live)") } else { tr("Broadcast") };
    let header = egui::CollapsingHeader::new(RichText::new(title).heading()).id_salt("bc_section");
    header.default_open(live).show(ui, |ui| {
        ui.add_enabled_ui(!live, |ui| {
            let cfg = &mut edited;
            egui::Grid::new("broadcast_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Host / port"));
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut cfg.host).desired_width(theme::tokens().field_md),
                        )
                        .labelled(tr("Broadcast host"))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(&mut cfg.port).range(1..=65535))
                        .labelled(tr("Port"))
                        .changed();
                    changed |= ui.checkbox(&mut cfg.tls, tr("TLS (https)")).changed();
                });
                ui.end_row();

                ui.label(tr("Mount point"));
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.mount).desired_width(theme::tokens().field_md))
                    .labelled(tr("Mount point"))
                    .changed();
                ui.end_row();
                ui.label(tr("User"));
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.user).desired_width(theme::tokens().field_md))
                    .labelled(tr("User"))
                    .changed();
                ui.end_row();

                ui.label(tr("Password"));
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut cfg.password)
                            .password(true)
                            .desired_width(theme::tokens().field_md),
                    )
                    .labelled(tr("Password"))
                    .changed();
                ui.end_row();

                ui.label(tr("Stream name"));
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.name).desired_width(theme::tokens().field_lg))
                    .labelled(tr("Stream name"))
                    .changed();
                ui.end_row();
                ui.label(tr("Description"));
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut cfg.description)
                            .desired_width(theme::tokens().field_lg),
                    )
                    .labelled(tr("Description"))
                    .changed();
                ui.end_row();
                ui.label(tr("Genre"));
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.genre).desired_width(theme::tokens().field_md))
                    .labelled(tr("Genre"))
                    .changed();
                ui.end_row();
                ui.label(tr("Web site"));
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.url).desired_width(theme::tokens().field_lg))
                    .labelled(tr("Web site"))
                    .changed();
                ui.end_row();

                ui.label(tr("Format"));
                ui.horizontal(|ui| {
                    let codec_label = cfg.codec.label();
                    let combo = egui::ComboBox::from_id_salt("bc_codec")
                        .selected_text(cfg.codec.label())
                        .show_ui(ui, |ui| {
                            for c in Codec::ALL {
                                if ui.selectable_value(&mut cfg.codec, c, c.label()).changed() {
                                    cfg.bitrate = c.nearest_bitrate(cfg.bitrate);
                                    changed = true;
                                }
                            }
                        });
                    super::a11y::combo(&combo.response, tr("Format"), codec_label);
                    let bitrate_text = trf!("{bitrate} kbps", bitrate = cfg.bitrate_kbps());
                    let combo = egui::ComboBox::from_id_salt("bc_bitrate")
                        .selected_text(trf!("{bitrate} kbps", bitrate = cfg.bitrate_kbps()))
                        .show_ui(ui, |ui| {
                            for &b in cfg.codec.bitrates() {
                                changed |= ui
                                    .selectable_value(
                                        &mut cfg.bitrate,
                                        b,
                                        trf!("{bitrate} kbps", bitrate = b),
                                    )
                                    .changed();
                            }
                        });
                    super::a11y::combo(&combo.response, tr("Bit rate"), &bitrate_text);
                    ui.label(RichText::new(tr("stereo")).small().color(theme::tokens().dim));
                });
                ui.end_row();

                ui.label(tr("Options"));
                ui.vertical(|ui| {
                    changed |= ui.checkbox(&mut cfg.public, tr("List in public directories")).changed();
                    changed |= ui
                        .checkbox(&mut cfg.send_metadata, tr("Send \"now playing\" (on-air deck)"))
                        .changed();
                });
                ui.end_row();
            });
            if let Some(w) = cfg.warning() {
                ui.label(RichText::new(msg(&w)).small().color(theme::tokens().warn));
            }
            if let Err(e) = cfg.validate() {
                ui.label(
                    RichText::new(trf!("Not ready: {e}", e = msg(&e.to_string())))
                        .small()
                        .color(theme::tokens().dim),
                );
            }
        });
        if live {
            ui.label(
                RichText::new(tr("Disconnect (LIVE button) to change the broadcast settings."))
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
