//! Video decks in the session: one `djcraft_video::VideoPlayer` per deck that holds a movie, fed
//! with the deck's audio position (the master clock) on every [`Session::tick`], and the video
//! mixer's state (transition, link to the audio crossfader, video fader, caption, picture delay,
//! decode size, output window requests). The desktop app uploads the decoded pictures to
//! textures and draws the output; everything else is here, so automation reaches it too
//! (`video.*` commands, `video` in `session.state`).

use crate::Session;
use djcraft_engine::NUM_DECKS;
use djcraft_video::mix::{self, DeckFeed, MixPlan, Transition};
use djcraft_video::{Frame, PlayerConfig, PlayerStatus, VideoPlayer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Persisted video settings (`[video]` in the settings file).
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

/// Transition names in commands, in the order of [`Transition::ALL`].
pub const TRANSITION_NAMES: [&str; 4] = ["cut", "fade", "wipe_left", "wipe_right"];
/// Decode sizes the mixer offers.
pub const DECODE_SIZES: [&str; 2] = ["720", "1080"];

/// The command name of a transition.
pub fn transition_name(t: Transition) -> &'static str {
    let i = Transition::ALL.iter().position(|x| *x == t).unwrap_or(1);
    TRANSITION_NAMES.get(i).copied().unwrap_or("fade")
}

/// The transition a command name selects.
pub fn transition_from_name(name: &str) -> Option<Transition> {
    let i = TRANSITION_NAMES.iter().position(|n| *n == name)?;
    Transition::ALL.get(i).copied()
}

/// A deck's open movie.
pub struct DeckVideo {
    player: VideoPlayer,
    path: PathBuf,
    /// Changes whenever another movie is opened on the deck (for the app's texture).
    pub id: u64,
    /// The player's state, refreshed every tick.
    pub status: PlayerStatus,
    /// At least one picture was decoded.
    pub has_frame: bool,
}

impl DeckVideo {
    /// The newest decoded picture and its serial.
    pub fn latest(&self) -> Option<(u64, Arc<Frame>)> {
        self.player.latest()
    }

    /// Whether the deck shows pictures (decodable and at least one decoded).
    pub fn has_picture(&self) -> bool {
        self.has_frame && self.status.info.as_ref().is_some_and(|i| i.decodable())
    }

    /// The movie file.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

/// The session's video state.
pub struct VideoState {
    /// Per deck, the open movie.
    pub decks: Vec<Option<DeckVideo>>,
    /// The video crossfader (0 = side A, 1 = side B) when not linked.
    pub fader: f32,
    /// The output window is wanted (the desktop app shows it).
    pub output_open: bool,
    /// The output window is wanted full screen.
    pub output_fullscreen: bool,
    next_id: u64,
}

impl Default for VideoState {
    fn default() -> Self {
        Self {
            decks: (0..NUM_DECKS).map(|_| None).collect(),
            fader: 0.5,
            output_open: false,
            output_fullscreen: false,
            next_id: 0,
        }
    }
}

/// Follow the decks: open or close their movies, send their positions, refresh their status.
pub fn tick(s: &mut Session) {
    let shared = s.engine.shared().clone();
    let sr = f64::from(s.sample_rate().max(1));
    let offset = f64::from(s.config.video.av_offset_ms) / 1000.0;
    let config = s.config.video.player_config();
    for d in 0..NUM_DECKS {
        let Some(st) = shared.decks.get(d) else { continue };
        let want = s
            .decks
            .get(d)
            .filter(|k| !k.loading && st.loaded.load(Ordering::Relaxed))
            .and_then(|k| k.path.clone())
            .filter(|p| djcraft_video::is_video_extension(p));
        let next_id = &mut s.video.next_id;
        let Some(slot) = s.video.decks.get_mut(d) else { continue };
        if slot.as_ref().map(|v| &v.path) != want.as_ref() {
            *slot = want.and_then(|path| match VideoPlayer::open(path.clone(), config) {
                Ok(player) => {
                    *next_id += 1;
                    Some(DeckVideo {
                        player,
                        path,
                        id: *next_id,
                        status: PlayerStatus::default(),
                        has_frame: false,
                    })
                }
                Err(e) => {
                    log::warn!("video thread: {e}");
                    None
                }
            });
        }
        let Some(v) = slot.as_mut() else { continue };
        v.player.request(st.position.get() / sr - offset);
        v.status = v.player.status();
        if !v.has_frame {
            v.has_frame = v.player.latest().is_some();
        }
    }
}

/// Close every movie, so the next tick opens them again with the current settings.
pub fn reopen(s: &mut Session) {
    for v in s.video.decks.iter_mut() {
        *v = None;
    }
}

/// Where the video mix stands: the audio crossfader when linked, else the video fader.
pub fn mix_position(s: &Session) -> f32 {
    if s.config.video.link {
        s.mixer.crossfader
    } else {
        s.video.fader
    }
}

/// The layers the output draws now.
pub fn current_plan(s: &Session) -> MixPlan {
    let shared = s.engine.shared();
    let feeds: Vec<DeckFeed> = (0..s.visible_decks().min(NUM_DECKS))
        .filter_map(|d| {
            let k = s.decks.get(d)?;
            Some(DeckFeed {
                deck: d,
                side: k.xfader_assign,
                has_picture: s.video.decks.get(d)?.as_ref().is_some_and(|v| v.has_picture()),
                level: k.volume,
                playing: shared.decks.get(d).is_some_and(|x| x.playing.load(Ordering::Relaxed)),
            })
        })
        .collect();
    let (a, b) = mix::pick_sides(&feeds);
    mix::plan(s.config.video.transition, mix_position(s), a, b)
}

/// The video mixer and every deck's movie, for `session.state` and `video.state`.
pub fn inspect(s: &Session) -> Value {
    let plan = current_plan(s);
    let decks: Vec<Value> = (0..NUM_DECKS)
        .map(|d| match s.video.decks.get(d).and_then(Option::as_ref) {
            None => Value::Null,
            Some(v) => {
                let info = v.status.info.as_ref();
                json!({
                    "deck": d + 1,
                    "path": v.path.display().to_string(),
                    "opening": v.status.opening,
                    "decodable": info.map(|i| i.decodable()),
                    "summary": info.map(|i| i.summary()),
                    "unsupported": info.and_then(|i| i.unsupported.clone()),
                    "error": v.status.error,
                    "has_picture": v.has_picture(),
                    "pictures_decoded": v.status.stats.decoded,
                    "last_decode_ms": v.status.last_decode_ms,
                })
            }
        })
        .collect();
    let layers: Vec<Value> = plan
        .layers()
        .map(|l| json!({"deck": l.deck + 1, "opacity": l.opacity, "x0": l.x0, "x1": l.x1}))
        .collect();
    let c = &s.config.video;
    json!({
        "transition": transition_name(c.transition),
        "link": c.link,
        "fader": s.video.fader,
        "position": mix_position(s),
        "caption": c.caption,
        "delay_ms": c.av_offset_ms,
        "decode_height": c.max_height,
        "output_open": s.video.output_open,
        "output_fullscreen": s.video.output_fullscreen,
        "on_screen": layers,
        "dominant_deck": plan.dominant().map(|d| d + 1),
        "decks": decks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_names_round_trip() {
        for t in Transition::ALL {
            assert_eq!(transition_from_name(transition_name(t)), Some(t));
        }
        assert_eq!(transition_from_name("spin"), None);
    }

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
        // A settings file written before video decks existed has no [video] table.
        let old: crate::config::AppConfig = toml::from_str("decks = 4\n").unwrap();
        assert_eq!(old.video, VideoSettings::default());
    }
}
