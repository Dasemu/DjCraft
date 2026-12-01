//! Video decks UI: the picture preview in each deck, the video mixer window and the output
//! window (a second native window, full screen on the monitor it was moved to).

use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use crate::video::{current_plan, mix_position};
use djcraft_library::TrackRow;
use djcraft_video::mix::Transition;
use egui::{Color32, RichText};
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
    let label = if app.video.show_output { "🎬 Video: output on" } else { "🎬 Video" };
    let r = ui
        .add(egui::Button::new(RichText::new(label).color(theme::TEXT)).selected(app.video.show_mixer))
        .on_hover_text("Video mixer and output window");
    if r.clicked() {
        app.video.show_mixer = !app.video.show_mixer;
    }
}

/// A deck's picture and video status, shown only when the deck holds a movie.
pub fn deck_preview(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize) {
    let Some(Some(v)) = app.video.decks.get(d) else { return };
    ui.horizontal(|ui| {
        // The picture fits a box up to 2.4 times as wide as it is high.
        let max_w = PREVIEW_H * 2.4;
        let aspect = v.aspect.max(0.01);
        let (w, h) = if aspect > 2.4 {
            (max_w, max_w / aspect)
        } else {
            ((PREVIEW_H * aspect).max(PREVIEW_H * 0.5), PREVIEW_H)
        };
        match &v.texture {
            Some(t) => {
                let name = format!("Deck {} picture", deck_letter(d));
                let r = ui.add(egui::Image::new((t.id(), egui::vec2(w, h))));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, &name));
                r.on_hover_text(name.clone());
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
                ui.painter().rect_filled(rect, 3.0, Color32::BLACK);
            }
        }
        ui.vertical(|ui| {
            let st = &v.status;
            if st.opening {
                ui.label(RichText::new("Opening video…").small().color(theme::DIM));
            } else if let Some(info) = &st.info {
                if let Some(why) = &info.unsupported {
                    ui.label(RichText::new(format!("⚠ {why}")).small().color(theme::YELLOW));
                    ui.label(RichText::new("The audio plays normally.").small().color(theme::DIM));
                } else {
                    ui.label(RichText::new(format!("🎬 {}", info.summary())).small().color(theme::TEXT));
                    let line = match &st.error {
                        Some(e) => RichText::new(format!("⚠ {e}")).small().color(theme::YELLOW),
                        None => RichText::new(format!(
                            "{} new pictures/s · decode {:.0} ms",
                            v.uploads.per_second(),
                            st.last_decode_ms
                        ))
                        .small()
                        .color(theme::DIM),
                    };
                    ui.label(line);
                }
            } else if let Some(e) = &st.error {
                ui.label(RichText::new(format!("⚠ No video: {e}")).small().color(theme::YELLOW));
            }
        });
    });
}

/// The video mixer window and the output window.
pub fn windows(app: &mut DjCraftApp, ctx: &egui::Context) {
    if app.video.show_mixer {
        mixer_window(app, ctx);
    }
    if app.video.show_output {
        output_window(app, ctx);
    }
}

fn mixer_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = true;
    let mut save = false;
    egui::Window::new("Video mixer").open(&mut open).resizable(false).default_width(320.0).show(ctx, |ui| {
        let out = app.video.show_output;
        if ui
            .add(
                egui::Button::new(if out { "Close output window" } else { "Open output window" })
                    .selected(out),
            )
            .on_hover_text("A second window to move to a projector or TV and show full screen")
            .clicked()
        {
            app.video.show_output = !out;
            app.video.fullscreen = !out && app.config.video.fullscreen;
        }
        if app.video.show_output {
            let fs = app.video.fullscreen;
            if ui.button(if fs { "Leave full screen" } else { "Full screen output" }).clicked() {
                app.video.fullscreen = !fs;
                app.config.video.fullscreen = !fs;
                save = true;
            }
            ui.label(
                RichText::new("Move the output window to the projector's screen first; it reopens there.")
                    .small()
                    .color(theme::DIM),
            );
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Transition");
            egui::ComboBox::from_id_salt("video_transition")
                .selected_text(app.config.video.transition.name())
                .show_ui(ui, |ui| {
                    for t in Transition::ALL {
                        if ui.selectable_value(&mut app.config.video.transition, t, t.name()).changed() {
                            save = true;
                        }
                    }
                });
        });
        if ui.checkbox(&mut app.config.video.link, "Follow the audio crossfader").changed() {
            save = true;
        }
        ui.horizontal(|ui| {
            ui.label("Video fader");
            if app.config.video.link {
                let mut pos = mix_position(app);
                ui.add_enabled(false, egui::Slider::new(&mut pos, 0.0..=1.0).show_value(false))
                    .on_disabled_hover_text("Linked to the audio crossfader");
            } else {
                ui.add(egui::Slider::new(&mut app.video.fader, 0.0..=1.0).show_value(false));
            }
        });
        if ui.checkbox(&mut app.config.video.caption, "Show artist and title on the output").changed() {
            save = true;
        }
        ui.horizontal(|ui| {
            ui.label("Picture delay");
            if ui
                .add(
                    egui::DragValue::new(&mut app.config.video.av_offset_ms)
                        .range(-500.0..=500.0)
                        .suffix(" ms"),
                )
                .changed()
            {
                save = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Decode size");
            for h in [720u32, 1080] {
                if ui.selectable_label(app.config.video.max_height == h, format!("{h}p")).clicked()
                    && app.config.video.max_height != h
                {
                    app.config.video.max_height = h;
                    save = true;
                    // Reopen the movies at the new size.
                    for v in app.video.decks.iter_mut() {
                        *v = None;
                    }
                }
            }
        });
        ui.separator();
        let plan = current_plan(app);
        let sides: Vec<String> =
            plan.layers().map(|l| format!("{} {:.0}%", deck_letter(l.deck), l.weight() * 100.0)).collect();
        ui.label(
            RichText::new(if sides.is_empty() {
                "No deck has a picture".into()
            } else {
                format!("On screen: {}", sides.join(" · "))
            })
            .small(),
        );
        if app.video.show_output {
            ui.label(
                RichText::new(format!("Output: {} frames/s", app.video.output_fps.per_second()))
                    .small()
                    .color(theme::DIM),
            );
        }
        ui.label(
            RichText::new("Decoded: H.264, VP8, VP9, AV1, Motion JPEG in MP4, MOV, MKV, WebM.")
                .small()
                .color(theme::DIM),
        );
    });
    if !open {
        app.video.show_mixer = false;
    }
    if save {
        app.config.save(&app.paths);
    }
}

/// Draw the video mix into `rect`.
fn draw_mix(app: &DjCraftApp, painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    let plan = current_plan(app);
    for layer in plan.layers() {
        let Some(Some(v)) = app.video.decks.get(layer.deck) else { continue };
        let Some(tex) = &v.texture else { continue };
        // Letterbox the picture inside the output.
        let aspect = v.aspect.max(0.01);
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
        let tint = Color32::WHITE.gamma_multiply(layer.opacity.clamp(0.0, 1.0));
        painter.with_clip_rect(visible).image(
            tex.id(),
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
                painter.rect_filled(bar, 0.0, Color32::from_black_alpha(170));
                painter.text(
                    egui::pos2(bar.left() + size, bar.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(size),
                    Color32::WHITE,
                );
            }
        }
    }
}

fn output_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut builder = egui::ViewportBuilder::default().with_title("DjCraft video output").with_inner_size(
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
            egui::Window::new("Video output").open(&mut open).default_size([480.0, 270.0]).show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(
                    ui.available_size().max(egui::vec2(160.0, 90.0)),
                    egui::Sense::hover(),
                );
                draw_mix(app, ui.painter(), rect);
            });
            if !open {
                app.video.show_output = false;
            }
            return;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::BLACK)).show(ctx, |ui| {
            let rect = ui.max_rect();
            let r = ui.interact(rect, ui.id().with("video-output"), egui::Sense::click());
            draw_mix(app, ui.painter(), rect);
            if r.double_clicked() {
                app.video.fullscreen = !app.video.fullscreen;
            }
        });
        let (close, f11, esc, outer) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.key_pressed(egui::Key::F11),
                i.key_pressed(egui::Key::Escape),
                i.viewport().outer_rect,
            )
        });
        if f11 {
            app.video.fullscreen = !app.video.fullscreen;
        }
        if esc {
            app.video.fullscreen = false;
        }
        let is_fs = ctx.input(|i| i.viewport().fullscreen).unwrap_or(false);
        if is_fs != app.video.fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(app.video.fullscreen));
        }
        if let (Some(o), false) = (outer, is_fs) {
            // Remember where the window is (its monitor) for next time.
            app.config.video.output_pos = Some([o.left(), o.top()]);
            app.config.video.output_size = Some([o.width(), o.height()]);
        }
        if close {
            app.video.show_output = false;
            app.video.fullscreen = false;
            app.config.save(&app.paths);
        }
        ctx.request_repaint();
    });
}
