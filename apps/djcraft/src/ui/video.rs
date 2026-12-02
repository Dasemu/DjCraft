//! Video decks UI: the picture preview in each deck, the video mixer window and the output
//! window (a second native window, full screen on the monitor it was moved to). The mixer's
//! controls run the session's `video.*` commands, as a controller or automation client would.

use super::a11y::Named;
use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use crate::video::VideoApp;
use djcraft_i18n::{msg, tr, trf, trnf};
use djcraft_library::TrackRow;
use djcraft_session::video::{current_plan, mix_position, transition_name};
use djcraft_session::video_fx::{self, OverlayColor, OverlayPosition};
use djcraft_session::Session;
use djcraft_video::composite::{KeyMode, LumaPattern};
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
    let name = if app.session.video.output_open { tr("Video mixer, output on") } else { tr("Video mixer") };
    super::a11y::toggle(&r, name, app.video.show_mixer);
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
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &name));
                r.on_hover_text(name.clone());
            }
            None => {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
                ui.painter().rect_filled(rect, 3.0, theme::tokens().video_bg);
                let name = trf!("Deck {deck} picture, none yet", deck = deck_letter(d));
                super::a11y::surface(ui.ctx(), resp.id, rect, egui::accesskit::Role::Image, &name, None);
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
    let mut entry: Option<egui::Response> = None;
    let shown = egui::Window::new(title).open(&mut open).resizable(false).default_width(theme::tokens().field_lg + 2.0 * theme::tokens().space_lg).show(ctx, |ui| {
        let out = video.output_open;
        let first = ui
            .add(
                egui::Button::new(if out { tr("Close output window") } else { tr("Open output window") })
                    .selected(out),
            )
            .on_hover_text(tr("A second window to move to a projector or TV and show full screen"));
        if first.clicked() {
            run.push(("video.output.show", json!({"show": !out})));
        }
        entry = Some(first);
        if out {
            let fs = video.output_fullscreen;
            if ui.button(if fs { tr("Leave full screen") } else { tr("Full screen output") }).clicked() {
                run.push(("video.output.fullscreen", json!({"on": !fs})));
            }
            ui.label(
                RichText::new(tr(
                    "Drag the output window to the projector's screen, or use Output screen below, then go full screen.",
                ))
                    .small()
                    .color(theme::tokens().dim),
            );
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(tr("Transition"));
            let combo = egui::ComboBox::from_id_salt("video_transition")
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
            super::a11y::combo(&combo.response, tr("Transition"), tr(cfg.transition.name()));
        });
        if cfg.transition == Transition::Luma {
            ui.horizontal(|ui| {
                ui.label(tr("Pattern"));
                let combo = egui::ComboBox::from_id_salt("video_pattern").selected_text(tr(cfg.luma_pattern.name())).show_ui(
                    ui,
                    |ui| {
                        for p in LumaPattern::ALL {
                            if ui.selectable_label(cfg.luma_pattern == p, tr(p.name())).clicked()
                                && cfg.luma_pattern != p
                            {
                                run.push(("video.pattern.set", json!({"pattern": p.id()})));
                            }
                        }
                    },
                );
                super::a11y::combo(&combo.response, tr("Pattern"), tr(cfg.luma_pattern.name()));
            });
        }
        if cfg.transition == Transition::BeatCut {
            let waiting = video.fx.beat.waiting();
            ui.label(
                RichText::new(if waiting {
                    tr("Waiting for the next beat of the deck that comes in.")
                } else {
                    tr("Switches on the next beat of the deck that comes in; at once if it is not playing or has no beat grid.")
                })
                .small()
                .color(theme::tokens().dim),
            );
        }
        let mut link = cfg.link;
        if ui.checkbox(&mut link, tr("Follow the audio crossfader")).changed() {
            run.push(("video.link", json!({"on": link})));
        }
        ui.horizontal(|ui| {
            ui.label(tr("Video fader"));
            if cfg.link {
                let mut pos = mix_position(&app.session);
                let r = ui
                    .add_enabled(false, egui::Slider::new(&mut pos, 0.0..=1.0).show_value(false))
                    .on_disabled_hover_text(tr("Linked to the audio crossfader"));
                super::a11y::name(&r, tr("Video fader, linked to the audio crossfader"));
            } else {
                let mut f = video.fader;
                let r = ui.add(egui::Slider::new(&mut f, 0.0..=1.0).show_value(false));
                super::a11y::name(&r, tr("Video fader"));
                if r.changed() {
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
            let r = ui.add(egui::DragValue::new(&mut ms).range(-500.0..=500.0).suffix(" ms"));
            super::a11y::name(&r, tr("Picture delay"));
            if r.changed() {
                run.push(("video.delay.set", json!({"ms": ms})));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Decode size"));
            for h in [720u32, 1080] {
                let r = ui.selectable_label(cfg.max_height == h, trf!("{h}p", h = h));
                super::a11y::toggle(&r, &trf!("{h}p: decode size", h = h), cfg.max_height == h);
                if r.clicked() && cfg.max_height != h {
                    run.push(("video.decode_size.set", json!({"height": h.to_string()})));
                }
            }
        });
        extra_sections(&app.session, &mut app.video, ui, &mut run);
        ui.separator();
        let plan = current_plan(&app.session);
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
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(super::a11y::Window::VideoMixer, w.response.rect, &e);
    }
    if !open {
        run.push(("ui.video_mixer.toggle", json!({"show": false})));
    }
    for (id, params) in run {
        app.run(id, params);
    }
}

/// The mixer's sections for the text overlay, karaoke lyrics, keys and the output screen.
fn extra_sections(
    session: &Session,
    vapp: &mut VideoApp,
    ui: &mut egui::Ui,
    run: &mut Vec<(&'static str, serde_json::Value)>,
) {
    let cfg = session.config.video.clone();
    let out = session.video.output_open;
    ui.separator();
    ui.collapsing(tr("Text on the output"), |ui| {
        // The box keeps what is being typed; the session gets it on Enter or when focus leaves.
        if vapp.overlay_synced != cfg.overlay.text {
            vapp.overlay_edit = cfg.overlay.text.clone();
            vapp.overlay_synced = cfg.overlay.text.clone();
        }
        let r = ui.add(
            egui::TextEdit::singleline(&mut vapp.overlay_edit)
                .hint_text(tr("Type the words to show"))
                .desired_width(f32::INFINITY),
        );
        super::a11y::name(&r, tr("Text on the output"));
        let commit = r.lost_focus() && vapp.overlay_edit != cfg.overlay.text;
        ui.horizontal(|ui| {
            let show = cfg.overlay.visible;
            if ui.button(if show { tr("Hide the text") } else { tr("Show the text") }).clicked() {
                if vapp.overlay_edit != cfg.overlay.text {
                    run.push(("video.overlay.text", json!({"text": vapp.overlay_edit})));
                }
                run.push(("video.overlay.show", json!({"on": !show})));
            } else if commit {
                run.push(("video.overlay.text", json!({"text": vapp.overlay_edit})));
            }
            let mut ticker = cfg.overlay.ticker;
            if ui.checkbox(&mut ticker, tr("Scroll like a ticker")).changed() {
                run.push(("video.overlay.style", json!({"ticker": ticker})));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Place"));
            for (p, name) in [
                (OverlayPosition::Top, tr("Top")),
                (OverlayPosition::Middle, tr("Middle")),
                (OverlayPosition::Bottom, tr("Bottom")),
            ] {
                if ui.selectable_label(cfg.overlay.position == p, name).clicked() && cfg.overlay.position != p
                {
                    run.push(("video.overlay.style", json!({"position": video_fx::overlay_position_id(p)})));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Size"));
            for (p, name) in [
                (video_fx::OverlaySize::Small, tr("Small")),
                (video_fx::OverlaySize::Medium, tr("Medium")),
                (video_fx::OverlaySize::Large, tr("Large")),
            ] {
                if ui.selectable_label(cfg.overlay.size == p, name).clicked() && cfg.overlay.size != p {
                    run.push(("video.overlay.style", json!({"size": video_fx::overlay_size_id(p)})));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Colour"));
            for (c, name) in [
                (OverlayColor::Caption, tr("Caption")),
                (OverlayColor::Accent, tr("Accent")),
                (OverlayColor::Good, tr("Good")),
                (OverlayColor::Warn, tr("Warning")),
            ] {
                let swatch = RichText::new(name).color(overlay_color(c));
                if ui.selectable_label(cfg.overlay.color == c, swatch).clicked() && cfg.overlay.color != c {
                    run.push(("video.overlay.style", json!({"color": video_fx::overlay_color_id(c)})));
                }
            }
        });
    });
    ui.collapsing(tr("Karaoke lyrics"), |ui| {
        let mut on = cfg.karaoke;
        if ui.checkbox(&mut on, tr("Show the lyrics line of the playing track")).changed() {
            run.push(("video.karaoke", json!({"on": on})));
        }
        let loaded: Vec<String> = session
            .video
            .fx
            .lyrics
            .iter()
            .enumerate()
            .filter_map(|(d, l)| {
                l.as_ref().map(|l| {
                    trnf!(
                        l.lyrics.lines.len(),
                        "{deck}: {n} line",
                        "{deck}: {n} lines",
                        deck = deck_letter(d)
                    )
                })
            })
            .collect();
        let text = if loaded.is_empty() {
            tr("No deck has timed lyrics. Put a .lrc file with the same name beside the track.").to_string()
        } else {
            trf!("Lyrics loaded for deck {decks}.", decks = loaded.join(", "))
        };
        ui.label(RichText::new(text).small().color(theme::tokens().dim));
        if let Some(k) = video_fx::karaoke(session) {
            ui.label(
                RichText::new(trf!(
                    "Now: {line}",
                    line = k.current.as_deref().unwrap_or(tr("(between lines)"))
                ))
                .small(),
            );
        }
    });
    ui.collapsing(tr("Key one picture over the other"), |ui| {
        ui.label(
            RichText::new(tr("A key makes a colour or brightness in one side's picture transparent, so the other side shows through."))
                .small()
                .color(theme::tokens().dim),
        );
        for (side, name, key) in [("a", tr("Side A"), &cfg.key_a), ("b", tr("Side B"), &cfg.key_b)] {
            ui.horizontal(|ui| {
                ui.label(name);
                let combo = egui::ComboBox::from_id_salt(("video_key", side)).selected_text(tr(key.mode.name())).show_ui(ui, |ui| {
                    for m in KeyMode::ALL {
                        if ui.selectable_label(key.mode == m, tr(m.name())).clicked() && key.mode != m {
                            run.push(("video.key.set", json!({"side": side, "mode": m.id()})));
                        }
                    }
                });
                super::a11y::combo(&combo.response, &trf!("{side}: key", side = name), tr(key.mode.name()));
                if key.active() {
                    let mut rgb = key.color;
                    if ui.color_edit_button_srgb(&mut rgb).labelled(&trf!("{side}: key colour", side = name)).changed() {
                        let hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                        run.push(("video.key.set", json!({"side": side, "color": hex})));
                    }
                    let mut t = key.tolerance;
                    if ui
                        .add(egui::Slider::new(&mut t, 0.0..=1.0).show_value(false))
                        .on_hover_text(tr("Tolerance"))
                        .labelled(&trf!("{side}: key tolerance", side = name))
                        .changed()
                    {
                        run.push(("video.key.set", json!({"side": side, "tolerance": t})));
                    }
                }
            });
        }
    });
    ui.collapsing(tr("Output screen"), |ui| {
        ui.label(
            RichText::new(tr("DjCraft cannot list your monitors. It can move the output window to a position, to a screen placement you saved, or one screen width to the right, and show it full screen where it lands."))
                .small()
                .color(theme::tokens().dim),
        );
        if out {
            let pos = cfg.output_pos.map_or(tr("unknown").to_string(), |p| format!("{:.0}, {:.0}", p[0], p[1]));
            let size = session
                .video
                .fx
                .output_monitor
                .map_or(tr("unknown").to_string(), |m| format!("{:.0} × {:.0}", m[0], m[1]));
            ui.label(RichText::new(trf!("Window at {pos}; its screen is {size} points.", pos = pos, size = size)).small());
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(out, egui::Button::new(tr("Move to the next screen")))
                .on_hover_text(tr("Goes to the next saved placement, or one screen width to the right if none is saved"))
                .clicked()
            {
                run.push(("video.output.next_screen", json!({})));
            }
            if ui.add_enabled(out, egui::Button::new(tr("Save this placement"))).clicked() {
                run.push(("video.output.remember", json!({})));
            }
        });
        for (i, p) in cfg.screens.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(trf!(
                    "Placement {n}: {width} × {height} at {x}, {y}",
                    n = i + 1,
                    width = format!("{:.0}", p[2]),
                    height = format!("{:.0}", p[3]),
                    x = format!("{:.0}", p[0]),
                    y = format!("{:.0}", p[1])
                ));
                if ui.add_enabled(out, egui::Button::new(tr("Go"))).clicked() {
                    run.push(("video.output.place", json!({"x": p[0], "y": p[1]})));
                }
                if ui.button(tr("Forget")).clicked() {
                    run.push(("video.output.forget", json!({"index": i + 1})));
                }
            });
        }
    });
}

/// The theme colour of an overlay colour name.
fn overlay_color(c: OverlayColor) -> egui::Color32 {
    let t = theme::tokens();
    match c {
        OverlayColor::Caption => t.video_caption,
        OverlayColor::Accent => t.accent,
        OverlayColor::Good => t.good,
        OverlayColor::Warn => t.warn,
    }
}

/// The overlay text and the karaoke lines on top of the picture.
fn draw_text_layers(app: &DjCraftApp, painter: &egui::Painter, rect: egui::Rect) {
    let band = |y: f32, h: f32| {
        let bar = egui::Rect::from_min_max(egui::pos2(rect.left(), y), egui::pos2(rect.right(), y + h));
        painter.rect_filled(bar, 0.0, theme::with_alpha(theme::tokens().video_bg, 170));
        bar
    };
    let o = &app.config.video.overlay;
    if o.visible && !o.text.is_empty() {
        let size = (rect.height() * o.size.fraction()).clamp(12.0, 160.0);
        let top = rect.top()
            + rect.height()
                * match o.position {
                    OverlayPosition::Top => 0.06,
                    OverlayPosition::Middle => 0.42,
                    OverlayPosition::Bottom => 0.62,
                };
        let bar = band(top, size * 1.6);
        let font = theme::font(size);
        let color = overlay_color(o.color);
        let clipped = painter.with_clip_rect(bar);
        if o.ticker {
            let galley = painter.layout_no_wrap(o.text.clone(), font, color);
            // Scroll right to left at four text heights per second, then start again.
            let time = f64::from(painter.ctx().input(|i| i.time) as f32);
            let travel = galley.size().x + rect.width();
            let x = rect.right() - ((time as f32 * size * 4.0) % travel.max(1.0));
            clipped.galley(egui::pos2(x, bar.center().y - galley.size().y * 0.5), galley, color);
        } else {
            let galley = painter.layout(o.text.clone(), font, color, rect.width() * 0.92);
            let pos =
                egui::pos2(bar.center().x - galley.size().x * 0.5, bar.center().y - galley.size().y * 0.5);
            clipped.galley(pos, galley, color);
        }
    }
    if let Some(k) = video_fx::karaoke(app) {
        let size = (rect.height() / 16.0).clamp(14.0, 64.0);
        let top = rect.top() + rect.height() * 0.72;
        let bar = band(top, size * 2.9);
        if let Some(line) = &k.current {
            painter.with_clip_rect(bar).text(
                egui::pos2(bar.center().x, bar.top() + size * 0.9),
                egui::Align2::CENTER_CENTER,
                line,
                theme::font(size),
                theme::tokens().video_caption,
            );
        }
        if let Some(line) = &k.next {
            painter.with_clip_rect(bar).text(
                egui::pos2(bar.center().x, bar.top() + size * 2.1),
                egui::Align2::CENTER_CENTER,
                line,
                theme::font(size * 0.65),
                theme::tokens().dim,
            );
        }
    }
}

/// Draw the video mix into `rect`.
fn draw_mix(app: &DjCraftApp, painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(rect, 0.0, theme::tokens().video_bg);
    let plan = current_plan(app);
    // Pattern and additive transitions and keyed pictures come composed (see the session's
    // compositor); everything else is drawn as texture layers.
    let composed = plan.composite.is_some().then_some(app.video.mix.as_ref()).flatten();
    if let Some(m) = composed {
        let aspect = m.aspect.max(0.01);
        let (w, h) = if rect.width() / rect.height().max(1.0) > aspect {
            (rect.height() * aspect, rect.height())
        } else {
            (rect.width(), rect.width() / aspect)
        };
        painter.image(
            m.texture.id(),
            egui::Rect::from_center_size(rect.center(), egui::vec2(w, h)),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            theme::picture_tint(1.0),
        );
    }
    for layer in plan.layers().filter(|_| composed.is_none()) {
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
    draw_text_layers(app, painter, rect);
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
                    theme::font(size),
                    theme::tokens().video_caption,
                );
            }
        }
    }
}

/// Act on a request to move the output window (`video.output.place`): leave full screen, move,
/// wait a few frames for the window system, then let full screen resume on the new screen. The
/// window system may ignore the move (Wayland does); the window's reported position then stays
/// where it was, which the mixer shows.
fn move_output(app: &mut DjCraftApp, ctx: &egui::Context, is_fs: bool) {
    use crate::video::Moving;
    // Frames to wait for the window system after a move or after leaving full screen.
    const SETTLE: u32 = 12;
    if let Some((serial, to)) = app.session.video.fx.output_move {
        if serial != app.video.moved_serial {
            app.video.moved_serial = serial;
            app.video.moving = Some(Moving { to, leaving_fullscreen: is_fs, frames: 0 });
            if is_fs {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(to[0], to[1])));
            }
        }
    }
    let Some(mut m) = app.video.moving else { return };
    m.frames += 1;
    if m.leaving_fullscreen && (!is_fs || m.frames > SETTLE * 4) {
        m.leaving_fullscreen = false;
        m.frames = 0;
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(m.to[0], m.to[1])));
    }
    app.video.moving = (m.leaving_fullscreen || m.frames < SETTLE).then_some(m);
}

/// The video output window's first size and smallest picture: sizes of the 16:9 picture, not of
/// the interface (they are not theme tokens).
const OUTPUT_DEFAULT: egui::Vec2 = egui::Vec2 { x: 960.0, y: 540.0 };
const OUTPUT_MIN: egui::Vec2 = egui::Vec2 { x: 160.0, y: 90.0 };

fn output_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut builder =
        egui::ViewportBuilder::default().with_title(tr("DjCraft video output")).with_inner_size(
            app.config
                .video
                .output_size
                .map_or(OUTPUT_DEFAULT, |s| egui::vec2(s[0].max(OUTPUT_MIN.x), s[1].max(OUTPUT_MIN.y))),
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
            let shown =
                egui::Window::new(title).open(&mut open).default_size(OUTPUT_DEFAULT * 0.5).show(ctx, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(ui.available_size().max(OUTPUT_MIN), egui::Sense::hover());
                    draw_mix(app, ui.painter(), rect);
                    // Accessibility: the picture takes focus, so the window can be reached and closed
                    // with Escape.
                    let close = ui.interact(
                        rect,
                        ui.id().with("video-output-focus"),
                        egui::Sense::focusable_noninteractive(),
                    );
                    super::a11y::surface(
                        ui.ctx(),
                        close.id,
                        rect,
                        egui::accesskit::Role::Image,
                        tr("Video output"),
                        None,
                    );
                    close
                });
            if let Some(w) = &shown {
                if let Some(entry) = &w.inner {
                    app.view.a11y.window(super::a11y::Window::VideoOutput, w.response.rect, entry);
                }
            }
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
        let (close, f11, esc, outer, monitor) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.key_pressed(egui::Key::F11),
                i.key_pressed(egui::Key::Escape),
                i.viewport().outer_rect,
                i.viewport().monitor_size,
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
        move_output(app, ctx, is_fs);
        // While the window moves to another screen, full screen waits (see `move_output`).
        if is_fs != want_fs && app.video.moving.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(want_fs));
        }
        if let (Some(o), false) = (outer, is_fs) {
            // Remember where the window is (its monitor) for next time.
            let (pos, size) = ([o.left(), o.top()], [o.width(), o.height()]);
            let mon = monitor.map(|m| [m.x, m.y]);
            if app.config.video.output_pos != Some(pos)
                || app.config.video.output_size != Some(size)
                || (mon.is_some() && app.session.video.fx.output_monitor != mon)
            {
                let mut params = json!({"x": pos[0], "y": pos[1], "width": size[0], "height": size[1]});
                if let (Some(m), Some(obj)) = (mon, params.as_object_mut()) {
                    obj.insert("monitor_width".into(), json!(m[0]));
                    obj.insert("monitor_height".into(), json!(m[1]));
                }
                app.run("ui.video_output.geometry", params);
            }
        }
        if close {
            app.run("video.output.show", json!({"show": false}));
        }
        ctx.request_repaint();
    });
}
