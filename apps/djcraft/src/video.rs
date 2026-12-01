//! Video decks in the app: one `djcraft_video::VideoPlayer` per deck that holds a movie, fed with
//! the deck's audio position (the master clock) every UI frame; the decoded pictures are uploaded
//! to one egui texture per deck, only when a new picture arrives. The mixer routing and
//! transitions are `djcraft_video::mix`; drawing is `ui::video`.

use crate::app::DjCraftApp;
use djcraft_engine::NUM_DECKS;
use djcraft_midi::Action;
use djcraft_video::mix::{self, DeckFeed, MixPlan, Transition};
use djcraft_video::{PlayerConfig, PlayerStatus, VideoPlayer};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Persisted video settings (in `AppConfig`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoSettings {
    /// Transition between the two sides of the video mix.
    pub transition: Transition,
    /// The video mix follows the audio crossfader; otherwise it has its own fader.
    pub link: bool,
    /// Show the "now playing" caption on the output.
    pub caption: bool,
    /// Delay of the pictures against the audio in milliseconds (positive shows them later), to
    /// match a projector's or a TV's latency.
    pub av_offset_ms: f32,
    /// Where the output window was last placed (its monitor), in points.
    pub output_pos: Option<[f32; 2]>,
    /// Its size.
    pub output_size: Option<[f32; 2]>,
    /// Open the output full screen.
    pub fullscreen: bool,
    /// Pictures are decoded at most this many lines high (720 or 1080).
    pub max_height: u32,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            transition: Transition::Fade,
            link: true,
            caption: true,
            av_offset_ms: 0.0,
            output_pos: None,
            output_size: None,
            fullscreen: false,
            max_height: 1080,
        }
    }
}

impl VideoSettings {
    fn player_config(&self) -> PlayerConfig {
        let h = self.max_height.clamp(240, 2160);
        PlayerConfig { max_width: h * 16 / 9, max_height: h, ..PlayerConfig::default() }
    }
}

/// Events per second over the last second.
#[derive(Debug, Default)]
pub struct RateCounter {
    times: VecDeque<Instant>,
}

impl RateCounter {
    /// Count one event now.
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.times.push_back(now);
        while self.times.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(1)) {
            self.times.pop_front();
        }
    }

    /// Events in the last second.
    pub fn per_second(&self) -> usize {
        let now = Instant::now();
        self.times.iter().filter(|t| now.duration_since(**t) <= Duration::from_secs(1)).count()
    }
}

/// A deck's movie.
pub struct DeckVideo {
    player: VideoPlayer,
    path: PathBuf,
    /// The deck's picture, replaced in place when a new one is decoded.
    pub texture: Option<egui::TextureHandle>,
    serial: u64,
    /// Width / height of the current picture.
    pub aspect: f32,
    /// New pictures uploaded per second.
    pub uploads: RateCounter,
    /// The player's state, refreshed every UI frame.
    pub status: PlayerStatus,
}

impl DeckVideo {
    /// Whether the deck shows pictures (decodable and at least one decoded).
    pub fn has_picture(&self) -> bool {
        self.texture.is_some() && self.status.info.as_ref().is_some_and(|i| i.decodable())
    }
}

/// The app's video state.
pub struct VideoApp {
    /// Per deck, the open movie.
    pub decks: Vec<Option<DeckVideo>>,
    /// The video crossfader (0 = side A, 1 = side B) when not linked.
    pub fader: f32,
    /// The video mixer window is open.
    pub show_mixer: bool,
    /// The output window is open.
    pub show_output: bool,
    /// The output window is full screen.
    pub fullscreen: bool,
    /// Library tracks that have pictures.
    pub library_ids: HashSet<i64>,
    ids_refreshed: Option<(Instant, u64)>,
    /// Frames the output window drew per second.
    pub output_fps: RateCounter,
}

impl Default for VideoApp {
    fn default() -> Self {
        Self {
            decks: (0..NUM_DECKS).map(|_| None).collect(),
            fader: 0.5,
            show_mixer: false,
            show_output: false,
            fullscreen: false,
            library_ids: HashSet::new(),
            ids_refreshed: None,
            output_fps: RateCounter::default(),
        }
    }
}

/// Follow the decks: open or close their movies, send their positions, upload new pictures.
pub fn tick(app: &mut DjCraftApp, ctx: &egui::Context) {
    refresh_library_ids(app);
    let shared = app.engine.shared().clone();
    let sr = f64::from(app.sample_rate().max(1));
    let offset = f64::from(app.config.video.av_offset_ms) / 1000.0;
    let config = app.config.video.player_config();
    for d in 0..NUM_DECKS {
        let Some(st) = shared.decks.get(d) else { continue };
        let deck = app.decks.get(d);
        let want = deck
            .filter(|ui| !ui.loading && st.loaded.load(Ordering::Relaxed))
            .and_then(|ui| ui.path.clone())
            .filter(|p| djcraft_video::is_video_extension(p));
        let Some(slot) = app.video.decks.get_mut(d) else { continue };
        if slot.as_ref().map(|v| &v.path) != want.as_ref() {
            *slot = want.and_then(|path| match VideoPlayer::open(path.clone(), config) {
                Ok(player) => Some(DeckVideo {
                    player,
                    path,
                    texture: None,
                    serial: 0,
                    aspect: 16.0 / 9.0,
                    uploads: RateCounter::default(),
                    status: PlayerStatus::default(),
                }),
                Err(e) => {
                    log::warn!("video thread: {e}");
                    None
                }
            });
        }
        let Some(v) = slot.as_mut() else { continue };
        v.player.request(st.position.get() / sr - offset);
        v.status = v.player.status();
        if let Some((serial, frame)) = v.player.latest() {
            if serial != v.serial {
                v.serial = serial;
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [frame.width as usize, frame.height as usize],
                    &frame.rgba,
                );
                match v.texture.as_mut() {
                    Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                    None => {
                        v.texture = Some(ctx.load_texture(
                            format!("video-deck-{d}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        ))
                    }
                }
                v.aspect = frame.width as f32 / frame.height.max(1) as f32;
                v.uploads.tick();
            }
        }
    }
}

fn refresh_library_ids(app: &mut DjCraftApp) {
    let count = app.browser.track_count;
    let stale =
        app.video.ids_refreshed.is_none_or(|(t, c)| c != count || t.elapsed() > Duration::from_secs(5));
    if !stale {
        return;
    }
    if let Some(lib) = app.library.try_lock() {
        if let Ok(ids) = lib.video_track_ids() {
            app.video.library_ids = ids;
        }
        app.video.ids_refreshed = Some((Instant::now(), count));
    }
}

/// Where the video mix stands: the audio crossfader when linked, else the video fader.
pub fn mix_position(app: &DjCraftApp) -> f32 {
    if app.config.video.link {
        app.mixer.crossfader
    } else {
        app.video.fader
    }
}

/// The layers the output draws now.
pub fn current_plan(app: &DjCraftApp) -> MixPlan {
    let shared = app.engine.shared();
    let feeds: Vec<DeckFeed> = (0..app.visible_decks().min(NUM_DECKS))
        .filter_map(|d| {
            let ui = app.decks.get(d)?;
            Some(DeckFeed {
                deck: d,
                side: ui.xfader_assign,
                has_picture: app.video.decks.get(d)?.as_ref().is_some_and(|v| v.has_picture()),
                level: ui.volume,
                playing: shared.decks.get(d).is_some_and(|s| s.playing.load(Ordering::Relaxed)),
            })
        })
        .collect();
    let (a, b) = mix::pick_sides(&feeds);
    mix::plan(app.config.video.transition, mix_position(app), a, b)
}

/// MIDI and keyboard actions of the video mixer.
pub fn handle_action(app: &mut DjCraftApp, action: Action, value: f32, pressed: bool) {
    match action {
        Action::VideoCrossfader => app.video.fader = value.clamp(0.0, 1.0),
        Action::VideoTransition if pressed => {
            app.config.video.transition = app.config.video.transition.next();
            app.set_status(format!("Video transition: {}", app.config.video.transition.name()));
            app.config.save(&app.paths);
        }
        Action::VideoOutput if pressed => {
            app.video.show_output = !app.video.show_output;
            app.video.fullscreen = app.video.show_output && app.config.video.fullscreen;
        }
        Action::VideoLink if pressed => {
            app.config.video.link = !app.config.video.link;
            app.set_status(if app.config.video.link {
                "Video mix follows the crossfader"
            } else {
                "Video mix uses the video fader"
            });
            app.config.save(&app.paths);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_old_configs_get_defaults() {
        let s = VideoSettings {
            transition: Transition::WipeRight,
            link: false,
            output_pos: Some([10.0, 20.0]),
            ..Default::default()
        };
        let back: VideoSettings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        // A config written before video decks existed has no [video] table.
        let old: crate::config::AppConfig = toml::from_str("decks = 4\n").unwrap();
        assert_eq!(old.video, VideoSettings::default());
        let junk: VideoSettings = toml::from_str("transition = \"Spin\"\n").unwrap_or_default();
        assert_eq!(junk.transition, VideoSettings::default().transition);
    }
}
