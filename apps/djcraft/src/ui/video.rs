//! Video decks UI: the picture preview in each deck, the video mixer window and the output
//! window (a second native window, full screen on the monitor it was moved to). The mixer's
//! controls run the session's `video.*` commands, as a controller or automation client would.

use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use djcraft_i18n::{msg, tr, trf};
use djcraft_library::TrackRow;
use djcraft_session::video::{current_plan, mix_position, transition_name};
use djcraft_video::mix::Transition;
use egui::RichText;
use serde_json::json;
use std::collections::HashSet;

/// Height of the picture preview in a deck.
const PREVIEW_H: f32 = 54.0;

/// The browser's title cell: movies with pictures are marked.
pub fn browser_title(video_ids: &HashSet<i64>, row: &TrackRow) -> String {
    if video_ids.contains(&row.id) {
        format!("🎬 {}", row.title)
    } else {
        row.title.clone()
    }
}

/// The top bar's button for the video mixer.
pub fn top_bar_button(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let label = if app.session.video.output_open { tr("🎬 Video: output on") } else { tr("🎬 Video") };
    let r = ui
        .add(
            egui::Button::new(RichText::new(label).color(theme::tokens().text))
                .selected(app.video.show_mixer),
        )
        .on_hover_text(tr("Video mixer and output window"));
    if r.clicked() {
        app.run("ui.video_mixer.toggle", json!({}));
    }
}

/// A deck's picture and video status, shown only when the deck holds a movie.
pub fn deck_preview(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize) {
    let Some(Some(v)) = app.session.video.decks.get(d) else { return };
    let tex = app.video.textures.get(d).and_then(Option::as_ref);
    ui.horizontal(|ui| {
        // The picture fits a box up to 2.4 times as wide as it is high.
        let max_w = PREVIEW_H * 2.4;
        let aspect = tex.map_or(16.0 / 9.0, |t| t.aspect).max(0.01);
        let (w, h) = if aspect > 2.4 {
            (max_w, max_w / aspect)
        } else {
            ((PREVIEW_H * aspect).max(PREVIEW_H * 0.5), PREVIEW_H)
        };
        match tex {
            Some(t) => {
                let name = trf!("Deck {deck} picture", deck = deck_letter(d));
                let r = ui.add(egui::Image::new((t.texture.id(), egui::vec2(w, h))));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, &name));
                r.on_hover_text(name.clone());
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
                ui.painter().rect_filled(rect, 3.0, theme::tokens().video_bg);
            }
        }
        ui.vertical(|ui| {
            let st = &v.status;
            if st.opening {
                ui.label(RichText::new(tr("Opening video…")).small().color(theme::tokens().dim));
            } else if let Some(info) = &st.info {
                if let Some(why) = &info.unsupported {
                    ui.label(RichText::new(format!("⚠ {why}")).small().color(theme::tokens().warn));
                    ui.label(
                        RichText::new(tr("The audio plays normally.")).small().color(theme::tokens().dim),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("🎬 {}", info.summary())).small().color(theme::tokens().text),
                    );
                    let line = match &st.error {
                        Some(e) => RichText::new(format!("⚠ {}", msg(e))).small().color(theme::tokens().warn),
                        None => RichText::new(trf!(
                            "{pictures} new pictures/s · decode {ms} ms",
                            pictures = tex.map_or(0, |t| t.uploads.per_second()),
                            ms = format!("{:.0}", st.last_decode_ms)
                        ))
                        .small()
                        .color(theme::tokens().dim),
                    };
                    ui.label(line);
                }
            } else if let Some(e) = &st.error {
                ui.label(
                    RichText::new(trf!("⚠ No video: {e}", e = msg(e))).small().color(theme::tokens().warn),
                );
            }
        });
    });
}

/// The video mixer window and the output window.
pub fn windows(app: &mut DjCraftApp, ctx: &egui::Context) {
    if app.video.show_mixer {
        mixer_window(app, ctx);
    }
    if app.session.video.output_open {
        output_window(app, ctx);
    }
}

fn mixer_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = true;
    // Controls run the session's commands after the window is drawn.
    let mut run: Vec<(&'static str, serde_json::Value)> = Vec::new();
    let video = &app.session.video;
    let cfg = app.config.video.clone();
    let title = tr("Video mixer");
    egui::Window::new(title).open(&mut open).resizable(false).default_width(320.0).show(ctx, |ui| {
        let out = video.output_open;
        if ui
            .add(
                egui::Button::new(if out { tr("Close output window") } else { tr("Open output window") })
                    .selected(out),
            )
            .on_hover_text(tr("A second window to move to a projector or TV and show full screen"))
            .clicked()
        {
            run.push(("video.output.show", json!({"show": !out})));
        }
        if out {
            let fs = video.output_fullscreen;
            if ui.button(if fs { tr("Leave full screen") } else { tr("Full screen output") }).clicked() {
                run.push(("video.output.fullscreen", json!({"on": !fs})));
            }
            ui.label(
                RichText::new(tr(
                    "Move the output window to the projector's screen first; it reopens there.",
                ))
                .small()
                .color(theme::tokens().dim),
            );
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(tr("Transition"));
            egui::ComboBox::from_id_salt("video_transition")
                .selected_text(tr(cfg.transition.name()))
                .show_ui(ui, |ui| {
                    for t in Transition::ALL {
                        if ui.selectable_label(cfg.transition == t, tr(t.name())).clicked()
                            && cfg.transition != t
                        {
                            run.push(("video.transition.set", json!({"transition": transition_name(t)})));
                        }
                    }
                });
        });
        let mut link = cfg.link;
        if ui.checkbox(&mut link, tr("Follow the audio crossfader")).changed() {
            run.push(("video.link", json!({"on": link})));
        }
        ui.horizontal(|ui| {
            ui.label(tr("Video fader"));
            if cfg.link {
                let mut pos = mix_position(app);
                ui.add_enabled(false, egui::Slider::new(&mut pos, 0.0..=1.0).show_value(false))
                    .on_disabled_hover_text(tr("Linked to the audio crossfader"));
            } else {
                let mut f = video.fader;
                if ui.add(egui::Slider::new(&mut f, 0.0..=1.0).show_value(false)).changed() {
                    run.push(("video.fader.set", json!({"value": f})));
                }
            }
        });
        let mut caption = cfg.caption;
        if ui.checkbox(&mut caption, tr("Show artist and title on the output")).changed() {
            run.push(("video.caption", json!({"on": caption})));
        }
        ui.horizontal(|ui| {
            ui.label(tr("Picture delay"));
            let mut ms = cfg.av_offset_ms;
            if ui.add(egui::DragValue::new(&mut ms).range(-500.0..=500.0).suffix(" ms")).changed() {
                run.push(("video.delay.set", json!({"ms": ms})));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Decode size"));
            for h in [720u32, 1080] {
                if ui.selectable_label(cfg.max_height == h, trf!("{h}p", h = h)).clicked()
                    && cfg.max_height != h
                {
                    run.push(("video.decode_size.set", json!({"height": h.to_string()})));
                }
            }
        });
        ui.separator();
        let plan = current_plan(app);
        let sides: Vec<String> =
            plan.layers().map(|l| format!("{} {:.0}%", deck_letter(l.deck), l.weight() * 100.0)).collect();
        ui.label(
            RichText::new(if sides.is_empty() {
                tr("No deck has a picture").to_string()
            } else {
                trf!("On screen: {decks}", decks = sides.join(" · "))
            })
            .small(),
        );
        if out {
            ui.label(
                RichText::new(trf!("Output: {fps} frames/s", fps = app.video.output_fps.per_second()))
                    .small()
                    .color(theme::tokens().dim),
            );
        }
        ui.label(
            RichText::new(tr("Decoded: H.264, VP8, VP9, AV1, Motion JPEG in MP4, MOV, MKV, WebM."))
                .small()
                .color(theme::tokens().dim),
        );
    });
    if !open {
        run.push(("ui.video_mixer.toggle", json!({"show": false})));
    }
    for (id, params) in run {
        app.run(id, params);
    }
}

/// Draw the video mix into `rect`.
fn draw_mix(app: &DjCraftApp, painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(rect, 0.0, theme::tokens().video_bg);
    let plan = current_plan(app);
    for layer in plan.layers() {
        let Some(Some(tex)) = app.video.textures.get(layer.deck) else { continue };
        // Letterbox the picture inside the output.
        let aspect = tex.aspect.max(0.01);
        let (w, h) = if rect.width() / rect.height().max(1.0) > aspect {
            (rect.height() * aspect, rect.height())
        } else {
            (rect.width(), rect.width() / aspect)
        };
        let fit = egui::Rect::from_center_size(rect.center(), egui::vec2(w, h));
        let visible = egui::Rect::from_x_y_ranges(
            (rect.left() + layer.x0 * rect.width())..=(rect.left() + layer.x1 * rect.width()),
            rect.y_range(),
        );
        let tint = theme::picture_tint(layer.opacity);
        painter.with_clip_rect(visible).image(
            tex.texture.id(),
            fit,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            tint,
        );
    }
    if app.config.video.caption {
        if let Some(d) = plan.dominant() {
            let deck = &app.decks[d];
            let text = match (deck.artist.is_empty(), deck.title.is_empty()) {
                (_, true) => String::new(),
                (true, false) => deck.title.clone(),
                (false, false) => format!("{} — {}", deck.artist, deck.title),
            };
            if !text.is_empty() {
                let size = (rect.height() / 22.0).clamp(12.0, 48.0);
                let bar = egui::Rect::from_min_max(
                    egui::pos2(rect.left(), rect.bottom() - size * 2.6),
                    egui::pos2(rect.right(), rect.bottom() - size * 0.8),
                );
                painter.rect_filled(bar, 0.0, theme::with_alpha(theme::tokens().video_bg, 170));
                painter.text(
                    egui::pos2(bar.left() + size, bar.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(size),
                    theme::tokens().video_caption,
                );
            }
        }
    }
}

fn output_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut builder =
        egui::ViewportBuilder::default().with_title(tr("DjCraft video output")).with_inner_size(
            app.config
                .video
                .output_size
                .map_or(egui::vec2(960.0, 540.0), |s| egui::vec2(s[0].max(160.0), s[1].max(90.0))),
        );
    if let Some(p) = app.config.video.output_pos {
        builder = builder.with_position(egui::pos2(p[0], p[1]));
    }
    let id = egui::ViewportId::from_hash_of("djcraft-video-output");
    ctx.show_viewport_immediate(id, builder, |ctx, class| {
        app.video.output_fps.tick();
        if class == egui::ViewportClass::Embedded {
            // No second native window on this platform: show the output inside the main one.
            let mut open = true;
            let title = tr("Video output");
            egui::Window::new(title).open(&mut open).default_size([480.0, 270.0]).show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(
                    ui.available_size().max(egui::vec2(160.0, 90.0)),
                    egui::Sense::hover(),
                );
                draw_mix(app, ui.painter(), rect);
            });
            if !open {
                app.run("video.output.show", json!({"show": false}));
            }
            return;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::tokens().video_bg)).show(
            ctx,
            |ui| {
                let rect = ui.max_rect();
                let r = ui.interact(rect, ui.id().with("video-output"), egui::Sense::click());
                draw_mix(app, ui.painter(), rect);
                if r.double_clicked() {
                    app.run("video.output.fullscreen", json!({}));
                }
            },
        );
        let (close, f11, esc, outer) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.key_pressed(egui::Key::F11),
                i.key_pressed(egui::Key::Escape),
                i.viewport().outer_rect,
            )
        });
        let fullscreen = app.session.video.output_fullscreen;
        if f11 {
            app.run("video.output.fullscreen", json!({"on": !fullscreen}));
        }
        if esc && fullscreen {
            app.run("video.output.fullscreen", json!({"on": false}));
        }
        let want_fs = app.session.video.output_fullscreen;
        let is_fs = ctx.input(|i| i.viewport().fullscreen).unwrap_or(false);
        if is_fs != want_fs {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(want_fs));
        }
        if let (Some(o), false) = (outer, is_fs) {
            // Remember where the window is (its monitor) for next time.
            let (pos, size) = ([o.left(), o.top()], [o.width(), o.height()]);
            if app.config.video.output_pos != Some(pos) || app.config.video.output_size != Some(size) {
                app.run(
                    "ui.video_output.geometry",
                    json!({"x": pos[0], "y": pos[1], "width": size[0], "height": size[1]}),
                );
            }
        }
        if close {
            app.run("video.output.show", json!({"show": false}));
        }
        ctx.request_repaint();
    });
}
