//! More of the video output: pattern and additive transitions and keyed pictures (composed on the
//! CPU, [`djcraft_video::composite`]), the cut on the beat, a text overlay, karaoke lyrics from
//! `.lrc` files beside the tracks, and where the output window goes. State lives here, settings in
//! `[video]` ([`crate::video::VideoSettings`]), and everything is a `video.*` command
//! ([`COMMANDS`]) so a controller or an automation client does what the mixer panel does.

use crate::registry::{opt, req, CommandSpec, Effect, ParamSpec, ParamType};
use crate::Session;
use djcraft_engine::NUM_DECKS;
use djcraft_i18n::en;
use djcraft_video::composite::{Compositor, Key, KeyMode, LumaPattern};
use djcraft_video::lyrics::{self, Lyrics};
use djcraft_video::mix::{BeatCut, Cover};
use djcraft_video::Frame;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

/// Longest overlay text (characters).
pub const MAX_OVERLAY_CHARS: usize = 200;
/// Most remembered window placements.
pub const MAX_SCREENS: usize = 8;

// ---------------------------------------------------------------------------- settings

/// A key on one side's picture (settings and commands).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeySettings {
    /// Off, brightness key or colour key.
    pub mode: KeyMode,
    /// The colour keyed out (for a brightness key only its brightness counts).
    pub color: [u8; 3],
    /// How far from the key colour still counts, 0 to 1.
    pub tolerance: f32,
}

impl Default for KeySettings {
    fn default() -> Self {
        let k = Key::OFF;
        KeySettings { mode: k.mode, color: k.color, tolerance: k.tolerance }
    }
}

impl KeySettings {
    /// The compositor's key.
    pub fn key(&self) -> Key {
        Key { mode: self.mode, color: self.color, tolerance: self.tolerance }
    }

    /// Whether the key does anything.
    pub fn active(&self) -> bool {
        self.mode != KeyMode::Off
    }
}

/// Where the overlay text sits on the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlayPosition {
    /// Near the top edge.
    Top,
    /// Across the middle.
    Middle,
    /// In the lower third, above the caption.
    #[default]
    Bottom,
}

/// How large the overlay text is (a share of the output height).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlaySize {
    /// 5 % of the height.
    Small,
    /// 8 %.
    #[default]
    Medium,
    /// 13 %.
    Large,
}

impl OverlaySize {
    /// The text height as a fraction of the output height.
    pub fn fraction(self) -> f32 {
        match self {
            OverlaySize::Small => 0.05,
            OverlaySize::Medium => 0.08,
            OverlaySize::Large => 0.13,
        }
    }
}

/// The overlay colours: a fixed set, each a theme token (the app maps them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlayColor {
    /// The caption colour (`video.caption`).
    #[default]
    Caption,
    /// The accent (`accent.solid`).
    Accent,
    /// The good colour (`status.good`).
    Good,
    /// The warning colour (`status.warn`).
    Warn,
}

/// The text the DJ types onto the output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OverlaySettings {
    /// The words.
    pub text: String,
    /// Shown on the output.
    pub visible: bool,
    /// Where.
    pub position: OverlayPosition,
    /// How large.
    pub size: OverlaySize,
    /// In which colour.
    pub color: OverlayColor,
    /// Scroll across the output like a ticker instead of standing still.
    pub ticker: bool,
}

// ---------------------------------------------------------------------------- state

/// A deck's timed lyrics.
pub struct DeckLyrics {
    /// The file they came from.
    pub path: PathBuf,
    /// The lines.
    pub lyrics: Arc<Lyrics>,
    /// Loaded by `video.lyrics.load` rather than found beside the track.
    pub manual: bool,
}

/// The composed picture and its serial (changes with every new picture).
#[derive(Clone)]
pub struct MixFrame {
    /// Changes whenever the picture does.
    pub serial: u64,
    /// The picture (RGBA; transparent where neither side shows).
    pub frame: Arc<Frame>,
}

/// What the last composition was made from, to skip identical work.
#[derive(PartialEq)]
struct Memo {
    decks: (usize, usize),
    serials: (u64, u64),
    cover: Cover,
    pattern: LumaPattern,
    keys: (Key, Key),
}

/// Compositor, beat cut, lyrics and the output window placement request.
pub struct FxState {
    compositor: Compositor,
    /// The newest composed picture, while the plan needs one and the output window is open.
    pub composite: Option<MixFrame>,
    memo: Option<Memo>,
    serial: u64,
    /// Milliseconds the last composition took.
    pub composite_ms: f32,
    /// Compositions made since the session started.
    pub composites: u64,
    /// The cut-on-the-beat state.
    pub beat: BeatCut,
    /// Per deck, its lyrics.
    pub lyrics: Vec<Option<DeckLyrics>>,
    /// Per deck, the track whose sidecar was last looked for.
    checked: Vec<Option<PathBuf>>,
    /// A request to move the output window: its serial and left/top in points. The window acts
    /// on each serial once.
    pub output_move: Option<(u64, [f32; 2])>,
    /// Size of the screen the output window is on, as the window system reports it.
    pub output_monitor: Option<[f32; 2]>,
    screen_cursor: usize,
}

impl Default for FxState {
    fn default() -> Self {
        FxState {
            compositor: Compositor::new(),
            composite: None,
            memo: None,
            serial: 0,
            composite_ms: 0.0,
            composites: 0,
            beat: BeatCut::default(),
            lyrics: (0..NUM_DECKS).map(|_| None).collect(),
            checked: vec![None; NUM_DECKS],
            output_move: None,
            output_monitor: None,
            screen_cursor: 0,
        }
    }
}

/// One step: the cut on the beat, sidecar lyrics for newly loaded tracks, the composition.
pub fn tick(s: &mut Session) {
    update_beat_cut(s);
    update_lyrics(s);
    compose(s);
}

fn update_beat_cut(s: &mut Session) {
    if s.config.video.transition != djcraft_video::mix::Transition::BeatCut {
        s.video.fx.beat.reset();
        return;
    }
    let (a, b) = crate::video::sides(s);
    let want_b = crate::video::mix_position(s) >= 0.5;
    let incoming = if want_b { b } else { a };
    // The beat position of the deck that comes in; none when it is not playing or has no grid.
    let beat = incoming.and_then(|d| {
        let playing = s.engine.shared().decks.get(d)?.playing.load(Ordering::Relaxed);
        let grid = s.deck_grid(d)?;
        playing.then(|| grid.beat_at(s.playhead_secs(d)))
    });
    s.video.fx.beat.update(want_b, beat);
}

fn compose(s: &mut Session) {
    let plan = crate::video::current_plan(s);
    let Some(comp) = plan.composite.filter(|_| s.video.output_open) else {
        s.video.fx.composite = None;
        s.video.fx.memo = None;
        return;
    };
    let latest = |d: usize| s.video.decks.get(d)?.as_ref()?.latest();
    let (Some((sa, fa)), Some((sb, fb))) = (latest(comp.a), latest(comp.b)) else {
        s.video.fx.composite = None;
        return;
    };
    let c = &s.config.video;
    let memo = Memo {
        decks: (comp.a, comp.b),
        serials: (sa, sb),
        cover: comp.cover,
        pattern: c.luma_pattern,
        keys: (c.key_a.key(), c.key_b.key()),
    };
    let (pattern, ka, kb) = (c.luma_pattern, c.key_a.key(), c.key_b.key());
    if s.video.fx.memo.as_ref() == Some(&memo) && s.video.fx.composite.is_some() {
        return;
    }
    let started = Instant::now();
    let frame = s.video.fx.compositor.compose(&fa, &fb, comp.cover, pattern, ka, kb);
    let fx = &mut s.video.fx;
    fx.composite_ms = started.elapsed().as_secs_f32() * 1000.0;
    fx.composites += 1;
    fx.serial += 1;
    fx.composite = Some(MixFrame { serial: fx.serial, frame });
    fx.memo = Some(memo);
}

// ---------------------------------------------------------------------------- lyrics

/// The sidecar names tried beside a track: `song.lrc`, then `song.LRC`.
fn sidecars(track: &Path) -> [PathBuf; 2] {
    [track.with_extension("lrc"), track.with_extension("LRC")]
}

/// Read and parse a lyrics file through the session's file access.
pub fn read_lyrics(s: &Session, path: &Path) -> Result<Lyrics, String> {
    let path = s.access.read(path)?;
    let file = std::fs::File::open(&path).map_err(|e| en!("cannot read the lyrics file: {e}", e = e))?;
    let mut bytes = Vec::new();
    // One byte past the cap, so that a longer file is read only up to the cap.
    file.take(lyrics::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| en!("cannot read the lyrics file: {e}", e = e))?;
    lyrics::parse(&bytes).map_err(|e| e.to_string())
}

fn update_lyrics(s: &mut Session) {
    for d in 0..NUM_DECKS {
        let loaded = s.engine.shared().decks.get(d).is_some_and(|st| st.loaded.load(Ordering::Relaxed));
        let track = s.decks.get(d).filter(|k| !k.loading && loaded).and_then(|k| k.path.clone());
        if s.video.fx.checked.get(d).is_some_and(|c| *c == track) {
            continue;
        }
        if let Some(slot) = s.video.fx.checked.get_mut(d) {
            *slot = track.clone();
        }
        let found = track.as_deref().and_then(|t| {
            sidecars(t).into_iter().filter(|p| p.is_file()).find_map(|p| {
                let lyrics = read_lyrics(s, &p).ok()?;
                Some(DeckLyrics { path: p, lyrics: Arc::new(lyrics), manual: false })
            })
        });
        if let Some(slot) = s.video.fx.lyrics.get_mut(d) {
            *slot = found;
        }
    }
}

/// The karaoke lines on screen now.
#[derive(Debug, Clone, PartialEq)]
pub struct Karaoke {
    /// The deck whose lyrics they are (0-based).
    pub deck: usize,
    /// What is sung now, `None` before the first line and in a gap.
    pub current: Option<String>,
    /// The next line with words.
    pub next: Option<String>,
}

/// The lyrics line to show, from the deck on screen (else the audible playing deck with lyrics),
/// at that deck's audio position less the picture delay, so tempo changes, loops and scratches
/// move it as they move the picture. `None` without lyrics, with karaoke off, or when no line
/// is near.
pub fn karaoke(s: &Session) -> Option<Karaoke> {
    if !s.config.video.karaoke {
        return None;
    }
    let has = |d: usize| s.video.fx.lyrics.get(d).is_some_and(Option::is_some);
    let shared = s.engine.shared();
    let deck = crate::video::current_plan(s).dominant().filter(|d| has(*d)).or_else(|| {
        (0..s.visible_decks().min(NUM_DECKS))
            .filter(|d| has(*d))
            .filter(|d| shared.decks.get(*d).is_some_and(|x| x.playing.load(Ordering::Relaxed)))
            .filter_map(|d| Some((d, s.decks.get(d)?.volume)))
            .filter(|(_, v)| *v > 0.001)
            .max_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(d, _)| d)
    })?;
    let lyrics = &s.video.fx.lyrics.get(deck)?.as_ref()?.lyrics;
    let t = s.playhead_secs(deck) - f64::from(s.config.video.av_offset_ms) / 1000.0;
    let at = lyrics.at(t);
    if at.current.is_none() && at.next.is_none() {
        return None;
    }
    Some(Karaoke { deck, current: at.current.map(str::to_string), next: at.next.map(str::to_string) })
}

// ---------------------------------------------------------------------------- inspect

/// Add the fields of this module to `video.state`.
pub fn inspect_into(s: &Session, state: &mut Value) {
    let c = &s.config.video;
    let fx = &s.video.fx;
    let key = |k: &KeySettings| json!({"mode": k.mode.id(), "color": hex(k.color), "tolerance": k.tolerance});
    let lyrics: Vec<Value> = fx
        .lyrics
        .iter()
        .enumerate()
        .filter_map(|(d, l)| {
            let l = l.as_ref()?;
            Some(json!({
                "deck": d + 1,
                "path": l.path.display().to_string(),
                "lines": l.lyrics.lines.len(),
                "loaded_by_command": l.manual,
            }))
        })
        .collect();
    let line = karaoke(s);
    let extra = json!({
        "pattern": c.luma_pattern.id(),
        "key": {"a": key(&c.key_a), "b": key(&c.key_b)},
        "beat_cut": {
            "showing": fx.beat.shown_b().map(|b| if b { "B" } else { "A" }),
            "waiting_for_beat": fx.beat.waiting(),
        },
        "composite": {
            "needed": crate::video::current_plan(s).composite.is_some(),
            "pictures_composed": fx.composites,
            "last_ms": fx.composite_ms,
        },
        "overlay": {
            "text": c.overlay.text,
            "visible": c.overlay.visible,
            "position": overlay_position_id(c.overlay.position),
            "size": overlay_size_id(c.overlay.size),
            "color": overlay_color_id(c.overlay.color),
            "ticker": c.overlay.ticker,
        },
        "karaoke": {
            "enabled": c.karaoke,
            "lyrics": lyrics,
            "deck": line.as_ref().map(|k| k.deck + 1),
            "current": line.as_ref().and_then(|k| k.current.clone()),
            "next": line.as_ref().and_then(|k| k.next.clone()),
        },
        "output_screen_size": fx.output_monitor,
        "output_position": c.output_pos,
        "remembered_screens": c.screens.iter().map(|p| json!({"x": p[0], "y": p[1], "width": p[2], "height": p[3]})).collect::<Vec<_>>(),
    });
    if let (Some(state), Some(extra)) = (state.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            state.insert(k.clone(), v.clone());
        }
    }
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn parse_hex(text: &str) -> Result<[u8; 3], String> {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(en!("the colour must be six hex digits such as #00ff00"));
    }
    let n = |i: usize| u8::from_str_radix(&t[i..i + 2], 16).map_err(|_| en!("bad colour"));
    Ok([n(0)?, n(2)?, n(4)?])
}

// ---------------------------------------------------------------------------- names

/// Pattern names in commands, in the order of [`LumaPattern::ALL`].
pub const PATTERN_IDS: [&str; 6] = ["linear", "radial", "blinds", "clock", "diamond", "noise"];
const KEY_SIDES: [&str; 2] = ["a", "b"];
const KEY_MODES: [&str; 3] = ["off", "luma", "chroma"];
const POSITIONS: [&str; 3] = ["top", "middle", "bottom"];
const SIZES: [&str; 3] = ["small", "medium", "large"];
const COLORS: [&str; 4] = ["caption", "accent", "good", "warn"];

/// The command name of an overlay position.
pub fn overlay_position_id(p: OverlayPosition) -> &'static str {
    match p {
        OverlayPosition::Top => "top",
        OverlayPosition::Middle => "middle",
        OverlayPosition::Bottom => "bottom",
    }
}

/// The command name of an overlay size.
pub fn overlay_size_id(p: OverlaySize) -> &'static str {
    match p {
        OverlaySize::Small => "small",
        OverlaySize::Medium => "medium",
        OverlaySize::Large => "large",
    }
}

/// The command name of an overlay colour.
pub fn overlay_color_id(p: OverlayColor) -> &'static str {
    match p {
        OverlayColor::Caption => "caption",
        OverlayColor::Accent => "accent",
        OverlayColor::Good => "good",
        OverlayColor::Warn => "warn",
    }
}

fn clean_overlay(text: &str) -> String {
    let mut out: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if let Some((i, _)) = out.char_indices().nth(MAX_OVERLAY_CHARS) {
        out.truncate(i);
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------------------- commands

const DECK: ParamSpec = req("deck", ParamType::Deck, "the deck");
const ON: ParamSpec = opt("on", ParamType::Bool, "on or off; leave out to toggle");

fn has_window(s: &Session) -> Result<(), String> {
    if s.is_offline() {
        Err(en!("only in the desktop app; a headless session has no output window"))
    } else {
        Ok(())
    }
}

fn toggle_or(on: Option<bool>, current: bool) -> bool {
    on.unwrap_or(!current)
}

fn place(s: &mut Session, pos: [f32; 2]) {
    let serial = s.video.fx.output_move.map_or(1, |(n, _)| n + 1);
    s.video.fx.output_move = Some((serial, pos));
    s.video.output_open = true;
}

/// The commands of this module (part of [`crate::commands::all`]).
pub static COMMANDS: &[CommandSpec<Session>] = &[
    CommandSpec {
        id: "video.pattern.set",
        label: "Pattern of the pattern transition",
        help: "The greyscale pattern the pattern transition sweeps: linear (diagonal), radial (circle), blinds, clock, diamond or noise (fixed-seed blocks).",
        params: &[req("pattern", ParamType::Choice(&PATTERN_IDS), "the pattern")],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            let p = LumaPattern::from_id(a.text("pattern")?).ok_or(en!("unknown pattern"))?;
            s.config.video.luma_pattern = p;
            s.save_config();
            Ok(json!({"pattern": p.id()}))
        },
    },
    CommandSpec {
        id: "video.key.set",
        label: "Key a side's picture",
        help: "Make the colour or brightness of side a or b's picture transparent, so the other side shows through: mode off, luma (as bright as the colour, e.g. black) or chroma (the colour's hue, e.g. a green screen); colour as #rrggbb; tolerance 0 to 1. Leave out what should stay as it is.",
        params: &[
            req("side", ParamType::Choice(&KEY_SIDES), "side a (left of the crossfader) or b"),
            opt("mode", ParamType::Choice(&KEY_MODES), "off, luma or chroma"),
            opt("color", ParamType::Text, "the colour to key out, #rrggbb"),
            opt("tolerance", ParamType::Number { min: 0.0, max: 1.0 }, "how far from the colour still counts"),
        ],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            let color = a.opt_text("color").map(parse_hex).transpose()?;
            let mode = match a.opt_text("mode") {
                Some(m) => Some(KeyMode::from_id(m).ok_or(en!("unknown key mode"))?),
                None => None,
            };
            let side = a.text("side")?;
            let key = if side == "b" { &mut s.config.video.key_b } else { &mut s.config.video.key_a };
            if let Some(m) = mode {
                key.mode = m;
            }
            if let Some(c) = color {
                key.color = c;
            }
            if let Some(t) = a.opt_number("tolerance") {
                key.tolerance = t as f32;
            }
            let out = json!({"side": side, "mode": key.mode.id(), "color": hex(key.color), "tolerance": key.tolerance});
            s.save_config();
            Ok(out)
        },
    },
    CommandSpec {
        id: "video.overlay.text",
        label: "Overlay text",
        help: "Set the text shown on the video output (at most 200 characters; line breaks become spaces). It shows once the overlay is shown (video.overlay.show).",
        params: &[req("text", ParamType::Text, "the words")],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            s.config.video.overlay.text = clean_overlay(a.text("text")?);
            s.save_config();
            Ok(json!({"text": s.config.video.overlay.text, "visible": s.config.video.overlay.visible}))
        },
    },
    CommandSpec {
        id: "video.overlay.show",
        label: "Show or hide the overlay text",
        help: "Show or hide the overlay text on the video output. Showing an empty text shows nothing and says so.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            let on = toggle_or(a.opt_bool("on"), s.config.video.overlay.visible);
            s.config.video.overlay.visible = on;
            if on && s.config.video.overlay.text.is_empty() {
                s.set_status(en!("The overlay text is empty, so nothing shows yet"));
            } else {
                s.set_status(if on { en!("Overlay text shown") } else { en!("Overlay text hidden") });
            }
            s.save_config();
            Ok(json!({"visible": on, "text": s.config.video.overlay.text}))
        },
    },
    CommandSpec {
        id: "video.overlay.style",
        label: "Overlay text style",
        help: "Where the overlay text sits (top, middle, bottom), how large (small, medium, large), its colour (caption, accent, good, warn: theme colours) and whether it scrolls like a ticker. Leave out what should stay as it is.",
        params: &[
            opt("position", ParamType::Choice(&POSITIONS), "top, middle or bottom"),
            opt("size", ParamType::Choice(&SIZES), "small, medium or large"),
            opt("color", ParamType::Choice(&COLORS), "caption, accent, good or warn"),
            opt("ticker", ParamType::Bool, "scroll across the output"),
        ],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            let o = &mut s.config.video.overlay;
            if let Some(p) = a.opt_text("position") {
                o.position = match p {
                    "top" => OverlayPosition::Top,
                    "middle" => OverlayPosition::Middle,
                    _ => OverlayPosition::Bottom,
                };
            }
            if let Some(p) = a.opt_text("size") {
                o.size = match p {
                    "small" => OverlaySize::Small,
                    "large" => OverlaySize::Large,
                    _ => OverlaySize::Medium,
                };
            }
            if let Some(p) = a.opt_text("color") {
                o.color = match p {
                    "accent" => OverlayColor::Accent,
                    "good" => OverlayColor::Good,
                    "warn" => OverlayColor::Warn,
                    _ => OverlayColor::Caption,
                };
            }
            if let Some(t) = a.opt_bool("ticker") {
                o.ticker = t;
            }
            let out = json!({
                "position": overlay_position_id(o.position),
                "size": overlay_size_id(o.size),
                "color": overlay_color_id(o.color),
                "ticker": o.ticker,
            });
            s.save_config();
            Ok(out)
        },
    },
    CommandSpec {
        id: "video.karaoke",
        label: "Karaoke lyrics",
        help: "Show the current and next line of the playing track's timed lyrics (an .lrc file beside the track, or one loaded with video.lyrics.load) on the video output.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            s.config.video.karaoke = toggle_or(a.opt_bool("on"), s.config.video.karaoke);
            s.save_config();
            Ok(json!({"karaoke": s.config.video.karaoke}))
        },
    },
    CommandSpec {
        id: "video.lyrics.load",
        label: "Load lyrics file",
        help: "Use a timed lyrics file (LRC: lines such as [01:23.45] words) for the track on a deck, instead of the .lrc beside the track. Read through the session's file access; it lasts until another track loads on the deck.",
        params: &[DECK, req("path", ParamType::Path, "the .lrc file")],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let path = a.path("path")?;
            let lyrics = read_lyrics(s, &path)?;
            let lines = lyrics.lines.len();
            let slot = s.video.fx.lyrics.get_mut(d).ok_or(en!("no such deck"))?;
            *slot = Some(DeckLyrics { path, lyrics: Arc::new(lyrics), manual: true });
            Ok(json!({"deck": d + 1, "lines": lines}))
        },
    },
    CommandSpec {
        id: "video.lyrics.clear",
        label: "Clear lyrics",
        help: "Forget a deck's lyrics (they are looked for again beside the next track that loads).",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: crate::registry::always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let slot = s.video.fx.lyrics.get_mut(d).ok_or(en!("no such deck"))?;
            let had = slot.take().is_some();
            Ok(json!({"deck": d + 1, "cleared": had}))
        },
    },
    CommandSpec {
        id: "video.output.place",
        label: "Move the video output window",
        help: "Move the video output window so that its top left corner is at x, y (points, in the desktop's coordinates; the second screen is usually at the first one's width). Opens the window and keeps it full screen if it was. The window system may refuse (Wayland does): video.state shows where the window actually is.",
        params: &[
            req("x", ParamType::Number { min: -100_000.0, max: 100_000.0 }, "left edge"),
            req("y", ParamType::Number { min: -100_000.0, max: 100_000.0 }, "top edge"),
        ],
        effect: Effect::Changes,
        enabled: has_window,
        run: |s, a| {
            let pos = [a.number("x")? as f32, a.number("y")? as f32];
            place(s, pos);
            Ok(json!({"moving_to": pos}))
        },
    },
    CommandSpec {
        id: "video.output.remember",
        label: "Remember the output window's screen",
        help: "Save where the video output window is now (position and size) as a placement that video.output.next_screen can return to. At most eight are kept; the oldest is dropped.",
        params: &[],
        effect: Effect::Changes,
        enabled: has_window,
        run: |s, _| {
            let (Some(p), Some(z)) = (s.config.video.output_pos, s.config.video.output_size) else {
                return Err(en!("the output window has not reported where it is yet; open it first"));
            };
            let slot = [p[0], p[1], z[0], z[1]];
            let screens = &mut s.config.video.screens;
            if !screens.contains(&slot) {
                if screens.len() >= MAX_SCREENS {
                    screens.remove(0);
                }
                screens.push(slot);
            }
            let n = screens.len();
            s.save_config();
            Ok(json!({"remembered": n}))
        },
    },
    CommandSpec {
        id: "video.output.forget",
        label: "Forget a remembered placement",
        help: "Remove remembered output window placement number `index` (1 is the oldest).",
        params: &[req("index", ParamType::Int { min: 1, max: MAX_SCREENS as i64 }, "placement number")],
        effect: Effect::Changes,
        enabled: has_window,
        run: |s, a| {
            let i = a.index("index")?;
            if i >= s.config.video.screens.len() {
                return Err(en!("no such remembered placement"));
            }
            s.config.video.screens.remove(i);
            s.save_config();
            Ok(json!({"remembered": s.config.video.screens.len()}))
        },
    },
    CommandSpec {
        id: "video.output.next_screen",
        label: "Output window to the next screen",
        help: "Move the video output window to the next remembered placement (video.output.remember). Without any, move it right by the width of the screen it reports, a guess that suits screens side by side: DjCraft cannot list the monitors, so it does not know whether a screen is there. A full screen window leaves and re-enters full screen around the move.",
        params: &[],
        effect: Effect::Changes,
        enabled: has_window,
        run: |s, _| {
            let screens = s.config.video.screens.clone();
            if screens.is_empty() {
                let (Some(p), Some(m)) = (s.config.video.output_pos, s.video.fx.output_monitor) else {
                    return Err(en!("the output window has not reported its screen yet; open it first"));
                };
                let to = [p[0] + m[0], p[1]];
                place(s, to);
                return Ok(json!({"moving_to": to, "guess": true}));
            }
            let cursor = (s.video.fx.screen_cursor + 1) % screens.len();
            s.video.fx.screen_cursor = cursor;
            let p = screens.get(cursor).copied().unwrap_or_default();
            place(s, [p[0], p[1]]);
            Ok(json!({"moving_to": [p[0], p[1]], "guess": false, "remembered_index": cursor + 1}))
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_and_print() {
        assert_eq!(parse_hex("#00ff7f"), Ok([0, 255, 127]));
        assert_eq!(hex([1, 2, 255]), "#0102ff");
        for bad in ["", "#12", "#gg0000", "#0000000", "red"] {
            assert!(parse_hex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn overlay_text_is_cleaned_and_capped() {
        assert_eq!(clean_overlay("  hi\nthere\t! "), "hi there !");
        assert_eq!(clean_overlay(&"é".repeat(1000)).chars().count(), MAX_OVERLAY_CHARS);
    }

    #[test]
    fn pattern_names_match_the_patterns() {
        for (id, p) in PATTERN_IDS.iter().zip(LumaPattern::ALL) {
            assert_eq!(*id, p.id());
        }
    }
}
