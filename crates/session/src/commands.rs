//! The session's registered commands.
//!
//! Every user-visible action of DjCraft is one of these: keyboard shortcuts and MIDI
//! ([`crate::midi_bridge`]) dispatch them, the desktop app's control channel and the CLI
//! (`djcraft-cli run`, `djcraft-cli mcp`) execute them. `docs/automation.md` lists them.
//!
//! Deck numbers are 1-based (or letters `A`–`D`), as in controller mapping files; so are hot cue,
//! pad, FX slot and sampler pad numbers.

use crate::inspect;
use crate::performance::PadMode;
use crate::registry::{always, opt, req, CommandSpec, Effect, ParamSpec, ParamType, Target};
use crate::{Session, AUTO_LOOP_SIZES};
use djcraft_dsp::effects::FxKind;
use djcraft_engine::track::NUM_HOT_CUES;
use djcraft_engine::{Command, FxTarget, NUM_FX_SLOTS, NUM_SAMPLER_PADS};
use djcraft_i18n::en;
use djcraft_library::import::ImportKind;
use serde_json::{json, Value};
use std::time::Duration;

/// Every session command: this table and the panel commands ([`crate::panel_commands`]).
pub fn all() -> impl Iterator<Item = &'static CommandSpec<Session>> {
    COMMANDS
        .iter()
        .chain(crate::panel_commands::COMMANDS.iter())
        .chain(crate::video_fx::COMMANDS.iter())
        .chain(crate::language::COMMANDS.iter())
        .chain(crate::stem_fx::COMMANDS.iter())
}

/// A session command by id.
pub fn find(id: &str) -> Option<&'static CommandSpec<Session>> {
    all().find(|c| c.id == id)
}

/// Run a session command (checked parameters; never panics on bad input).
pub fn execute(s: &mut Session, id: &str, params: &Value) -> Result<Value, crate::CommandError> {
    let out = match find(id) {
        Some(spec) => crate::registry::execute_spec(spec, s, params),
        None => Err(crate::CommandError::Unknown(id.chars().take(128).collect())),
    };
    s.settle();
    out
}

/// Every session command, described for listings (with `enabled` evaluated now).
pub fn list(s: &Session) -> Vec<Value> {
    all().map(|c| c.describe(s)).collect()
}

const DECK: ParamSpec = req("deck", ParamType::Deck, "the deck");
const TARGET: ParamSpec = req("target", ParamType::FxTarget, "a deck's FX unit or the master FX unit");
const SLOT: ParamSpec = req("slot", ParamType::Int { min: 1, max: NUM_FX_SLOTS as i64 }, "FX slot");
const UNIT: ParamType = ParamType::Number { min: 0.0, max: 1.0 };
const PRESSED: ParamSpec =
    opt("pressed", ParamType::Bool, "pressed (default) or released, as a controller button");
const ON: ParamSpec = opt("on", ParamType::Bool, "on or off; leave out to toggle");
const HOT_CUE: ParamSpec =
    req("index", ParamType::Int { min: 1, max: NUM_HOT_CUES as i64 }, "hot cue number");
const SAMPLER_PAD: ParamSpec =
    req("pad", ParamType::Int { min: 1, max: NUM_SAMPLER_PADS as i64 }, "sampler pad number");
const TRACK_ID: ParamType = ParamType::Int { min: 1, max: i64::MAX };

/// Effect names accepted by `fx.slot.select` (the order of [`FxKind::ALL`]).
pub const FX_NAMES: [&str; 9] =
    ["Echo", "Flanger", "Phaser", "Reverb", "BitCrusher", "Gate", "LowPass", "HighPass", "Distortion"];
const BANDS: [&str; 3] = ["low", "mid", "high"];
const SIDES: [&str; 3] = ["left", "thru", "right"];
const PLAY_STATES: [&str; 3] = ["toggle", "play", "pause"];
const IMPORT_KINDS: [&str; 4] = ["rekordbox", "itunes", "m3u", "serato"];

fn ok() -> Result<Value, String> {
    Ok(json!({"ok": true}))
}

fn offline_only(s: &Session) -> Result<(), String> {
    if s.is_offline() {
        Ok(())
    } else {
        Err(en!("only in an offline session (djcraft-cli run / mcp); a live session runs on its own clock"))
    }
}

/// Video decks: the output window exists only in the desktop app, whose session is live.
fn has_window(s: &Session) -> Result<(), String> {
    if s.is_offline() {
        Err(en!("only in the desktop app; a headless session has no output window"))
    } else {
        Ok(())
    }
}

fn fx_target(t: Target) -> FxTarget {
    match t {
        Target::Deck(d) => FxTarget::Deck(d),
        Target::Master => FxTarget::Master,
    }
}

fn fx_slot(s: &Session, t: Target, slot: usize) -> Option<crate::FxSlot> {
    match t {
        Target::Deck(d) => s.decks.get(d).and_then(|k| k.fx.get(slot)).copied(),
        Target::Master => s.master_fx.get(slot).copied(),
    }
}

fn fx_state(s: &Session, t: Target, slot: usize) -> Value {
    fx_slot(s, t, slot)
        .map(|f| json!({"effect": f.kind.name(), "enabled": f.enabled, "params": f.params, "mix": f.mix}))
        .unwrap_or(Value::Null)
}

/// After a load: in an offline session the track is in the deck (or failed); live it is loading.
fn load_outcome(s: &Session, d: usize) -> Result<Value, String> {
    let deck = s.decks.get(d).ok_or(en!("no such deck"))?;
    if let Some(e) = &deck.error {
        return Err(en!("load failed: {e}", e = e));
    }
    Ok(json!({"deck": d + 1, "loading": deck.loading, "title": deck.title, "artist": deck.artist}))
}

const STEM: ParamSpec =
    req("stem", ParamType::Choice(&crate::stems::STEM_IDS), "vocals, drums, bass or other");

fn stem_arg(a: &crate::registry::Args) -> Result<djcraft_engine::Stem, String> {
    djcraft_engine::Stem::parse(a.text("stem")?).ok_or_else(|| en!("unknown stem"))
}

fn toggle_or(on: Option<bool>, current: bool) -> bool {
    on.unwrap_or(!current)
}

/// The session's commands.
pub static COMMANDS: &[CommandSpec<Session>] = &[
    // ------------------------------------------------------------------ transport
    CommandSpec {
        id: "deck.play",
        label: "Play / pause",
        help: "Start or stop a deck (toggles unless `state` says play or pause).",
        params: &[DECK, opt("state", ParamType::Choice(&PLAY_STATES), "toggle (default), play or pause")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.send(match a.opt_text("state").unwrap_or("toggle") {
                "play" => Command::Play(d),
                "pause" => Command::Pause(d),
                _ => Command::TogglePlay(d),
            });
            s.focused_deck = d;
            ok()
        },
    },
    CommandSpec {
        id: "deck.cue",
        label: "Cue",
        help: "The cue button: stopped, sets or previews the cue point while held; playing, returns to it.",
        params: &[DECK, PRESSED],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.send(if a.bool_or("pressed", true) { Command::Cue(d) } else { Command::CuePreview(d, false) });
            ok()
        },
    },
    CommandSpec {
        id: "deck.cue_play",
        label: "Cue and play",
        help: "Jump to the cue point and play.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::CuePlay(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.sync",
        label: "Sync",
        help: "Match the deck's tempo and phase to the sync master.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::Sync(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.master",
        label: "Make sync master",
        help: "Make the deck the tempo master other decks sync to.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::SetMaster(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.focus",
        label: "Focus deck",
        help: "Make the deck the one shortcuts without a deck act on.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.focused_deck = a.deck("deck")?;
            ok()
        },
    },
    CommandSpec {
        id: "deck.seek",
        label: "Seek",
        help: "Move the playhead to `seconds` from the start, or to `fraction` (0–1) of the track.",
        params: &[
            DECK,
            opt("seconds", ParamType::Number { min: 0.0, max: 86_400.0 }, "position in seconds"),
            opt("fraction", UNIT, "position as a fraction of the track"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            match (a.opt_number("seconds"), a.opt_number("fraction")) {
                (Some(secs), None) => s.send(Command::Seek(d, secs * f64::from(s.sample_rate()))),
                (None, Some(f)) => s.send(Command::SeekFraction(d, f)),
                _ => return Err(en!("give exactly one of `seconds` and `fraction`")),
            }
            ok()
        },
    },
    CommandSpec {
        id: "deck.hot_cue",
        label: "Hot cue",
        help: "A hot cue pad: sets the cue if empty, otherwise jumps to it (previews while held when stopped).",
        params: &[DECK, HOT_CUE, PRESSED],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (d, i) = (a.deck("deck")?, a.index("index")?);
            if a.bool_or("pressed", true) {
                s.hot_cue_used(d, i);
                s.send(Command::HotCue(d, i));
            } else {
                s.send(Command::CuePreview(d, false));
            }
            ok()
        },
    },
    CommandSpec {
        id: "deck.hot_cue.delete",
        label: "Delete hot cue",
        help: "Delete a hot cue with its label and colour.",
        params: &[DECK, HOT_CUE],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (d, i) = (a.deck("deck")?, a.index("index")?);
            s.delete_hot_cue(d, i);
            ok()
        },
    },
    CommandSpec {
        id: "deck.pad",
        label: "Performance pad",
        help: "A performance pad, doing what the deck's pad mode says (hot cue, roll, slice, keys, saved loop).",
        params: &[
            DECK,
            req("index", ParamType::Int { min: 1, max: crate::performance::NUM_PADS as i64 }, "pad number"),
            PRESSED,
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (d, i) = (a.deck("deck")?, a.index("index")?);
            s.pad(d, i, a.bool_or("pressed", true));
            ok()
        },
    },
    CommandSpec {
        id: "deck.pad_mode.set",
        label: "Pad mode",
        help: "Choose what the performance pads do.",
        params: &[DECK, req("mode", ParamType::Choice(&djcraft_midi::action::PAD_MODE_NAMES), "pad mode")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let name = a.text("mode")?;
            let i = djcraft_midi::action::PAD_MODE_NAMES.iter().position(|m| *m == name).ok_or(en!("unknown pad mode"))?;
            s.set_pad_mode(d, PadMode::from_index(i));
            Ok(json!({"pad_mode": PadMode::from_index(i).label()}))
        },
    },
    CommandSpec {
        id: "deck.pad_mode.next",
        label: "Next pad mode",
        help: "Step to the next pad mode.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let next = (s.decks[d].perf.pad_mode.index() + 1) % PadMode::ALL.len();
            s.set_pad_mode(d, PadMode::from_index(next));
            Ok(json!({"pad_mode": PadMode::from_index(next).label()}))
        },
    },
    // ------------------------------------------------------------------ loops
    CommandSpec {
        id: "deck.loop.auto",
        label: "Auto loop",
        help: "Loop `beats` beats from the playhead (the deck's selected loop size when left out).",
        params: &[DECK, opt("beats", ParamType::Number { min: 1.0 / 32.0, max: 64.0 }, "loop length in beats")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            match a.opt_number("beats") {
                Some(b) => s.send(Command::AutoLoop(d, b)),
                None => s.auto_loop_selected(d),
            }
            ok()
        },
    },
    CommandSpec {
        id: "deck.loop.in",
        label: "Loop in",
        help: "Set the loop start at the playhead.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::LoopIn(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.loop.out",
        label: "Loop out",
        help: "Set the loop end at the playhead and start looping.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::LoopOut(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.loop.reloop",
        label: "Reloop / exit",
        help: "Exit the active loop, or jump back into the last one.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::Reloop(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.loop.exit",
        label: "Exit loop",
        help: "Leave the active loop.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::LoopExit(a.deck("deck")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.loop.halve",
        label: "Halve loop",
        help: "Halve the loop (and the selected loop size).",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.send(Command::LoopHalve(d));
            if s.decks[d].loop_size_idx > 0 {
                s.decks[d].loop_size_idx -= 1;
            }
            ok()
        },
    },
    CommandSpec {
        id: "deck.loop.double",
        label: "Double loop",
        help: "Double the loop (and the selected loop size).",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.send(Command::LoopDouble(d));
            if s.decks[d].loop_size_idx + 1 < AUTO_LOOP_SIZES.len() {
                s.decks[d].loop_size_idx += 1;
            }
            ok()
        },
    },
    CommandSpec {
        id: "deck.beat_jump",
        label: "Beat jump",
        help: "Jump `beats` beats forward (negative: back).",
        params: &[DECK, req("beats", ParamType::Int { min: -256, max: 256 }, "beats to jump")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let beats = i32::try_from(a.int("beats")?).map_err(|e| e.to_string())?;
            s.send(Command::BeatJump(a.deck("deck")?, beats));
            ok()
        },
    },
    // ------------------------------------------------------------------ beat grid (grid.rs)
    crate::grid::GRID_GET,
    crate::grid::GRID_BPM_SET,
    crate::grid::GRID_BPM_ADJUST,
    crate::grid::GRID_SCALE,
    crate::grid::GRID_SHIFT,
    crate::grid::GRID_FIRST_BEAT_HERE,
    crate::grid::GRID_TAP,
    crate::grid::GRID_ANCHOR_ADD,
    crate::grid::GRID_ANCHOR_MOVE,
    crate::grid::GRID_ANCHOR_DELETE,
    crate::grid::GRID_REANALYZE,
    // bars: downbeat and beats per bar (grid.rs)
    crate::grid::GRID_DOWNBEAT,
    crate::grid::GRID_BAR_SHIFT,
    crate::grid::GRID_BEATS_PER_BAR,
    // ------------------------------------------------------------------ deck modes
    CommandSpec {
        id: "deck.keylock",
        label: "Key lock",
        help: "Keep the key when the tempo changes.",
        params: &[DECK, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let on = toggle_or(a.opt_bool("on"), s.decks[d].keylock);
            s.set_keylock(d, on);
            Ok(json!({"keylock": on}))
        },
    },
    CommandSpec {
        id: "deck.slip",
        label: "Slip",
        help: "Keep a hidden playhead running under loops, scratches and reverse.",
        params: &[DECK, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let on = toggle_or(a.opt_bool("on"), s.decks[d].slip);
            s.set_slip(d, on);
            Ok(json!({"slip": on}))
        },
    },
    CommandSpec {
        id: "deck.quantize",
        label: "Quantise",
        help: "Snap cues, loops and jumps to the beat grid.",
        params: &[DECK, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let on = toggle_or(a.opt_bool("on"), s.decks[d].quantize);
            s.set_quantize(d, on);
            Ok(json!({"quantize": on}))
        },
    },
    CommandSpec {
        id: "deck.reverse",
        label: "Reverse",
        help: "Play backwards while on.",
        params: &[DECK, req("on", ParamType::Bool, "reverse on or off")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::SetReverse(a.deck("deck")?, a.bool_or("on", false)));
            ok()
        },
    },
    // ------------------------------------------------------------------ timecode control (DVS)
    CommandSpec {
        id: "deck.dvs_mode.cycle",
        label: "Timecode mode",
        help: "Step the deck's timecode control mode: internal, absolute (DjCraft timecode only), \
               relative, through.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let mode = crate::dvs::cycle_mode(s, a.deck("deck")?);
            Ok(json!({"mode": mode.id()}))
        },
    },
    CommandSpec {
        id: "deck.dvs_mode.set",
        label: "Set timecode mode",
        help: "Choose how the deck uses its timecode input: internal (own transport), absolute \
               (speed and needle position; needs the DjCraft timecode signal), relative (speed \
               and direction) or through (the input audio replaces the track).",
        params: &[DECK, req("mode", ParamType::Choice(&crate::dvs::MODE_IDS), "the control mode")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let mode = djcraft_engine::dvs::DvsMode::from_id(a.text("mode")?).ok_or(en!("unknown mode"))?;
            crate::dvs::set_mode(s, d, mode)?;
            Ok(json!({"mode": mode.id()}))
        },
    },
    CommandSpec {
        id: "deck.dvs.configure",
        label: "Timecode settings",
        help: "Change a deck's timecode settings; parameters left out stay as they are.",
        params: &[
            DECK,
            opt("timecode", ParamType::Choice(&crate::dvs::FORMAT_IDS), "timecode signal / carrier preset"),
            opt("custom_hz", ParamType::Number { min: 100.0, max: 10_000.0 }, "carrier of the custom preset"),
            opt("rpm", ParamType::Choice(&["33", "45"]), "turntable speed that counts as 1.0×"),
            opt("swap", ParamType::Bool, "swap left and right"),
            opt("invert", ParamType::Bool, "invert the right channel"),
            opt("software_pitch", ParamType::Bool, "tempo slider multiplies the record speed (relative mode)"),
            opt("input", ParamType::Choice(&crate::dvs::INPUT_IDS), "input pair feeding the deck"),
            opt("threshold_db", ParamType::Number { min: -80.0, max: -20.0 }, "signal threshold in dBFS"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let input = a.opt_text("input").map(|i| match i {
                "1/2" => Some(0),
                "3/4" => Some(1),
                _ => None,
            });
            let changes = crate::dvs::DeckChanges {
                timecode: a.opt_text("timecode").map(str::to_string),
                rpm45: a.opt_text("rpm").map(|r| r == "45"),
                swap: a.opt_bool("swap"),
                invert: a.opt_bool("invert"),
                software_pitch: a.opt_bool("software_pitch"),
                input_pair: input,
                threshold_db: a.opt_number("threshold_db").map(|v| v as f32),
                custom_hz: a.opt_number("custom_hz").map(|v| v as f32),
            };
            crate::dvs::configure(s, d, changes);
            s.settle();
            Ok(crate::dvs::inspect(s, d))
        },
    },
    CommandSpec {
        id: "deck.dvs.state",
        label: "Timecode state",
        help: "Mode, signal, speed and (absolute mode) needle position with its confidence and \
               the detected wiring of a deck, plus the audio input's rate, latency and xruns.",
        params: &[DECK],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            Ok(json!({"deck": crate::dvs::inspect(s, d), "input": crate::dvs::input_state(s)}))
        },
    },
    CommandSpec {
        id: "dvs.timecode.generate",
        label: "Generate timecode",
        help: "Write the DjCraft timecode signal (relative and absolute control) as a 16-bit stereo \
               WAV file to burn to CD, play from a media player or cut to vinyl. Writing takes a few \
               seconds per ten minutes of signal; the session waits for it.",
        params: &[
            req("path", ParamType::Path, "WAV file to write"),
            req("minutes", ParamType::Number { min: 0.01, max: 120.0 }, "length in minutes"),
            opt("sample_rate", ParamType::Int { min: 32_000, max: 192_000 }, "sample rate (default 44100)"),
        ],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let rate = a.opt_int("sample_rate").unwrap_or(44_100) as u32;
            let out = crate::dvs::generate_for_session(s, &a.path("path")?, a.number("minutes")?, rate)?;
            serde_json::to_value(out).map_err(|e| e.to_string())
        },
    },
    // ------------------------------------------------------------------ tempo
    CommandSpec {
        id: "deck.tempo.set",
        label: "Tempo",
        help: "Set the tempo slider: −1 to 1 across the tempo range (0 = original tempo).",
        params: &[DECK, req("slider", ParamType::Number { min: -1.0, max: 1.0 }, "slider position")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.set_tempo_slider(d, a.number("slider")?);
            Ok(json!({"tempo_ratio": s.decks[d].tempo_ratio(s.config.tempo_range)}))
        },
    },
    CommandSpec {
        id: "deck.tempo.nudge",
        label: "Tempo nudge",
        help: "Move the tempo slider by `delta` (clamped to −1..1).",
        params: &[DECK, req("delta", ParamType::Number { min: -2.0, max: 2.0 }, "slider change")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let v = s.decks[d].tempo_slider + a.number("delta")?;
            s.set_tempo_slider(d, v);
            Ok(json!({"tempo_slider": s.decks[d].tempo_slider}))
        },
    },
    CommandSpec {
        id: "deck.tempo.reset",
        label: "Reset tempo",
        help: "Back to the original tempo.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_tempo_slider(a.deck("deck")?, 0.0);
            ok()
        },
    },
    CommandSpec {
        id: "deck.pitch.set",
        label: "Key shift",
        help: "Shift the key by semitones (with key lock).",
        params: &[DECK, req("semitones", ParamType::Number { min: -12.0, max: 12.0 }, "key shift")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_pitch_semis(a.deck("deck")?, a.number("semitones")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "deck.bend",
        label: "Pitch bend",
        help: "Temporarily speed up (1), slow down (−1) or release (0).",
        params: &[DECK, req("direction", ParamType::Int { min: -1, max: 1 }, "bend direction")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let dir = a.int("direction")?.clamp(-1, 1) as i8;
            s.set_bend(a.deck("deck")?, dir);
            ok()
        },
    },
    CommandSpec {
        id: "deck.jog",
        label: "Jog wheel",
        help: "Turn the jog wheel by `ticks`: scratches while touched, otherwise nudges the tempo.",
        params: &[DECK, req("ticks", ParamType::Number { min: -10_000.0, max: 10_000.0 }, "wheel ticks")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.jog(a.deck("deck")?, a.number("ticks")?);
            ok()
        },
    },
    CommandSpec {
        id: "deck.jog.touch",
        label: "Jog touch",
        help: "Touch (scratch) or release the platter.",
        params: &[DECK, req("on", ParamType::Bool, "touched")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::SetScratching(a.deck("deck")?, a.bool_or("on", false)));
            ok()
        },
    },
    CommandSpec {
        id: "deck.gain.set",
        label: "Trim",
        help: "Set the channel trim in dB.",
        params: &[DECK, req("db", ParamType::Number { min: -24.0, max: 12.0 }, "trim")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_gain(a.deck("deck")?, a.number("db")? as f32);
            ok()
        },
    },
    // ------------------------------------------------------------------ loading
    CommandSpec {
        id: "deck.load",
        label: "Load track",
        help: "Load a library track (`track_id`) or an audio file (`path`) into a deck.",
        params: &[DECK, opt("track_id", TRACK_ID, "library track id"), opt("path", ParamType::Path, "audio file")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            match (a.opt_int("track_id"), a.opt_path("path")) {
                (Some(id), None) => {
                    let row = s.library.lock().track(id).map_err(|e| e.to_string())?;
                    let row = row.ok_or_else(|| en!("no track with id {id} in the library", id = id))?;
                    s.load_row_to_deck(d, &row);
                }
                (None, Some(path)) => s.load_path_to_deck(d, &path),
                _ => return Err(en!("give exactly one of `track_id` and `path`")),
            }
            load_outcome(s, d)
        },
    },
    CommandSpec {
        id: "deck.load.selected",
        label: "Load selected track",
        help: "Load the track selected in the library browser.",
        params: &[DECK],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            if s.browser.selected.and_then(|i| s.browser.rows.get(i)).is_none() {
                return Err(en!("no track is selected in the library"));
            }
            s.load_selected_to_deck(d);
            load_outcome(s, d)
        },
    },
    CommandSpec {
        id: "deck.eject",
        label: "Eject",
        help: "Unload the deck's track.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.eject(a.deck("deck")?);
            ok()
        },
    },
    CommandSpec {
        id: "deck.state",
        label: "Deck state",
        help: "The deck's track, transport, loop, cues and channel settings.",
        params: &[DECK],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| Ok(inspect::deck(s, a.deck("deck")?)),
    },
    // ------------------------------------------------------------------ mixer
    CommandSpec {
        id: "mixer.channel.volume.set",
        label: "Channel fader",
        help: "Set a channel fader (0–1).",
        params: &[DECK, req("value", UNIT, "fader position")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_volume(a.deck("deck")?, a.number("value")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.channel.eq.set",
        label: "Channel EQ",
        help: "Set one EQ band in dB (−60 kills the band).",
        params: &[
            DECK,
            req("band", ParamType::Choice(&BANDS), "EQ band"),
            req(
                "db",
                ParamType::Number { min: djcraft_dsp::eq::KILL_DB as f64, max: djcraft_dsp::eq::MAX_BOOST_DB as f64 },
                "gain",
            ),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let band = BANDS.iter().position(|b| *b == a.text("band").unwrap_or("")).ok_or(en!("unknown band"))?;
            s.set_eq(d, band, a.number("db")? as f32);
            Ok(json!({"eq_db": s.decks[d].eq}))
        },
    },
    CommandSpec {
        id: "mixer.channel.filter.set",
        label: "Channel filter",
        help: "Set the DJ filter: −1 low-pass … 0 off … 1 high-pass.",
        params: &[DECK, req("value", ParamType::Number { min: -1.0, max: 1.0 }, "filter position")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_filter(a.deck("deck")?, a.number("value")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.channel.pfl",
        label: "Headphone cue",
        help: "Send the channel to the headphones.",
        params: &[DECK, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let cur = s.engine.shared().decks[d].pfl.load(std::sync::atomic::Ordering::Relaxed);
            let on = toggle_or(a.opt_bool("on"), cur);
            s.send(Command::SetPfl(d, on));
            Ok(json!({"pfl": on}))
        },
    },
    CommandSpec {
        id: "mixer.channel.crossfader_assign",
        label: "Crossfader side",
        help: "Put the channel on the left or right of the crossfader, or through it.",
        params: &[DECK, req("side", ParamType::Choice(&SIDES), "crossfader side")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let side = match a.text("side")? {
                "left" => -1,
                "right" => 1,
                _ => 0,
            };
            s.set_xfader_assign(a.deck("deck")?, side);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.crossfader.set",
        label: "Crossfader",
        help: "Set the crossfader: 0 left … 1 right.",
        params: &[req("value", UNIT, "crossfader position")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_crossfader(a.number("value")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.master_volume.set",
        label: "Master volume",
        help: "Set the master volume (0–1).",
        params: &[req("value", UNIT, "volume")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_master_volume(a.number("value")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.headphone_volume.set",
        label: "Headphone volume",
        help: "Set the headphone volume (0–1).",
        params: &[req("value", UNIT, "volume")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_headphone_volume(a.number("value")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.headphone_mix.set",
        label: "Headphone mix",
        help: "Blend the headphones from cue (0) to master (1).",
        params: &[req("value", UNIT, "mix")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_headphone_mix(a.number("value")? as f32);
            ok()
        },
    },
    CommandSpec {
        id: "mixer.state",
        label: "Mixer state",
        help: "Crossfader, master, headphones, master FX and sampler.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(inspect::mixer(s)),
    },
    // ------------------------------------------------------------------ effects
    CommandSpec {
        id: "fx.slot.enable",
        label: "Effect on/off",
        help: "Switch an effect slot on or off.",
        params: &[TARGET, SLOT, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            let cur = fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            let on = toggle_or(a.opt_bool("on"), cur.enabled);
            s.set_fx(fx_target(t), slot, |f| f.enabled = on);
            Ok(fx_state(s, t, slot))
        },
    },
    CommandSpec {
        id: "fx.slot.select",
        label: "Choose effect",
        help: "Choose the effect of a slot.",
        params: &[TARGET, SLOT, req("effect", ParamType::Choice(&FX_NAMES), "effect")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            let name = a.text("effect")?;
            let kind = FxKind::ALL.iter().copied().find(|k| k.name() == name).ok_or(en!("unknown effect"))?;
            fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            s.set_fx(fx_target(t), slot, |f| f.kind = kind);
            Ok(fx_state(s, t, slot))
        },
    },
    CommandSpec {
        id: "fx.slot.next",
        label: "Next effect",
        help: "Step a slot to the next effect.",
        params: &[TARGET, SLOT],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            s.set_fx(fx_target(t), slot, |f| f.kind = FxKind::from_index(f.kind.index() + 1));
            Ok(fx_state(s, t, slot))
        },
    },
    CommandSpec {
        id: "fx.slot.param.set",
        label: "Effect parameter",
        help: "Set effect parameter 1 or 2 (0–1).",
        params: &[TARGET, SLOT, req("index", ParamType::Int { min: 1, max: 2 }, "parameter"), req("value", UNIT, "value")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot, i) = (a.target("target")?, a.index("slot")?, a.index("index")?.min(1));
            let v = a.number("value")? as f32;
            fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            s.set_fx(fx_target(t), slot, |f| f.params[i] = v);
            Ok(fx_state(s, t, slot))
        },
    },
    CommandSpec {
        id: "fx.slot.mix.set",
        label: "Effect mix",
        help: "Set a slot's dry/wet mix (0–1).",
        params: &[TARGET, SLOT, req("value", UNIT, "mix")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            let v = a.number("value")? as f32;
            fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            s.set_fx(fx_target(t), slot, |f| f.mix = v);
            Ok(fx_state(s, t, slot))
        },
    },
    // ------------------------------------------------------------------ hosted plugins (CLAP)
    CommandSpec {
        id: "fx.plugin.scan",
        label: "Scan for plugins",
        help: "Find CLAP effect plugins in the standard CLAP folders, CLAP_PATH and the plugin folders (a confined session only scans inside its read roots). `path` adds a folder first; `force` loads every plugin again instead of using the scan cache.",
        params: &[opt("path", ParamType::Path, "plugin folder to add"), opt("force", ParamType::Bool, "ignore the scan cache")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            // A scan loads plugin code from folders no path check covers: not without roots.
            if s.access.is_refused() {
                return Err(en!("automation path rejected: {describe}", describe = s.access.describe()));
            }
            if let Some(p) = a.opt_path("path") {
                crate::plugins::add_folder(s, p)?;
            }
            crate::plugins::rescan(s, a.bool_or("force", false));
            Ok(crate::plugins::list_json(s))
        },
    },
    CommandSpec {
        id: "fx.plugin.list",
        label: "Plugins",
        help: "The CLAP plugins found by the last scan, the ones that could not be used (with the reason), and the plugin folders.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(crate::plugins::list_json(s)),
    },
    CommandSpec {
        id: "fx.plugin.load",
        label: "Load plugin",
        help: "Put a CLAP effect plugin (by its plugin id, see fx.plugin.list) in an effect slot, replacing its built-in effect. If it fails to load, the slot keeps the assignment, is switched off and the error says why.",
        params: &[TARGET, SLOT, req("plugin", ParamType::Text, "CLAP plugin id")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            crate::plugins::assign(s, fx_target(t), slot, a.text("plugin")?)?;
            Ok(crate::plugins::slot_json(s, fx_target(t), slot))
        },
    },
    CommandSpec {
        id: "fx.plugin.unload",
        label: "Unload plugin",
        help: "Remove the plugin from an effect slot; the slot returns to its built-in effect.",
        params: &[TARGET, SLOT],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            if !crate::plugins::unassign(s, fx_target(t), slot) {
                return Err(en!("the slot holds no plugin"));
            }
            Ok(fx_state(s, t, slot))
        },
    },
    CommandSpec {
        id: "fx.plugin.param.set",
        label: "Plugin parameter",
        help: "Set a plugin parameter by its id (see fx.plugin.state), in the plugin's own range; the value is clamped to it.",
        params: &[
            TARGET,
            SLOT,
            req("param", ParamType::Int { min: 0, max: u32::MAX as i64 }, "parameter id"),
            req("value", ParamType::Number { min: -1.0e12, max: 1.0e12 }, "value"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            let id = u32::try_from(a.int("param")?).map_err(|_| en!("bad parameter id"))?;
            let v = crate::plugins::set_param(s, fx_target(t), slot, id, a.number("value")?)?;
            Ok(json!({"param": id, "value": v}))
        },
    },
    CommandSpec {
        id: "fx.plugin.retry",
        label: "Retry plugin",
        help: "Clear a plugin's failure (it is bypassed after a processing error) and run it again.",
        params: &[TARGET, SLOT],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            crate::plugins::retry(s, fx_target(t), slot)?;
            Ok(crate::plugins::slot_json(s, fx_target(t), slot))
        },
    },
    CommandSpec {
        id: "fx.plugin.state",
        label: "Plugin state",
        help: "The plugin in an effect slot: id, name, whether it loaded, its fault, latency and parameters (null without a plugin).",
        params: &[TARGET, SLOT],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| {
            let (t, slot) = (a.target("target")?, a.index("slot")?);
            fx_slot(s, t, slot).ok_or(en!("no such effect slot"))?;
            Ok(crate::plugins::slot_json(s, fx_target(t), slot))
        },
    },
    // ------------------------------------------------------------------ sampler
    CommandSpec {
        id: "sampler.pad.trigger",
        label: "Trigger sample",
        help: "Play a sampler pad from the start.",
        params: &[SAMPLER_PAD],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::SamplerTrigger(a.index("pad")?));
            ok()
        },
    },
    CommandSpec {
        id: "sampler.pad.stop",
        label: "Stop sample",
        help: "Stop a sampler pad.",
        params: &[SAMPLER_PAD],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::SamplerStop(a.index("pad")?));
            ok()
        },
    },
    CommandSpec {
        id: "sampler.pad.load",
        label: "Load sample",
        help: "Load an audio file into a sampler pad.",
        params: &[SAMPLER_PAD, req("path", ParamType::Path, "audio file")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let p = a.index("pad")?;
            s.load_sample(p, &a.path("path")?);
            let pad = s.pads.get(p).ok_or(en!("no such pad"))?;
            if pad.path.is_none() && !pad.loading {
                return Err(en!("sample load failed: {status}", status = s.status));
            }
            Ok(json!({"pad": p + 1, "name": pad.name, "loading": pad.loading}))
        },
    },
    CommandSpec {
        id: "sampler.volume.set",
        label: "Sampler volume",
        help: "Set the sampler's volume (0–1).",
        params: &[req("value", UNIT, "volume")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.set_sampler_volume(a.number("value")? as f32);
            ok()
        },
    },
    // ------------------------------------------------------------------ library
    CommandSpec {
        id: "library.search",
        label: "Search library",
        help: "Search the library (title, artist, album, genre, comment); the browser shows the result.",
        params: &[
            opt("text", ParamType::Text, "words to search for (empty: everything)"),
            opt("limit", ParamType::Int { min: 1, max: 100_000 }, "most rows returned (default 200)"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.browser.query.text = a.opt_text("text").unwrap_or("").to_string();
            s.refresh_browser();
            let limit = a.opt_int("limit").and_then(|l| usize::try_from(l).ok()).unwrap_or(200);
            let rows: Vec<Value> = s.browser.rows.iter().take(limit).map(inspect::track).collect();
            Ok(json!({"count": s.browser.rows.len(), "rows": rows}))
        },
    },
    CommandSpec {
        id: "library.browse",
        label: "Move selection",
        help: "Move the browser selection by `delta` rows.",
        params: &[req("delta", ParamType::Int { min: -100_000, max: 100_000 }, "rows to move")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.refresh_browser_if_dirty();
            let delta = i32::try_from(a.int("delta")?).map_err(|e| e.to_string())?;
            s.browse_move(delta);
            let sel = s.browser.selected.and_then(|i| s.browser.rows.get(i));
            Ok(json!({"selected": s.browser.selected.map(|i| i + 1), "track": sel.map(inspect::track)}))
        },
    },
    CommandSpec {
        id: "library.track",
        label: "Track details",
        help: "One library track by id.",
        params: &[req("track_id", TRACK_ID, "library track id")],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| {
            let id = a.int("track_id")?;
            let row = s.library.lock().track(id).map_err(|e| e.to_string())?;
            row.map(|r| inspect::track(&r)).ok_or_else(|| en!("no track with id {id}", id = id))
        },
    },
    CommandSpec {
        id: "library.state",
        label: "Library state",
        help: "Track count, folders, scan progress, browser rows, playlists, queue and automix.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            s.refresh_browser_if_dirty();
            Ok(inspect::library(s))
        },
    },
    CommandSpec {
        id: "library.scan",
        label: "Scan folder",
        help: "Add a folder to the library and scan it (all library folders when `path` is left out). \
               Offline sessions wait for the scan unless `wait` is false.",
        params: &[
            opt("path", ParamType::Path, "folder to add and scan"),
            opt("wait", ParamType::Bool, "wait for the scan to finish (offline sessions; default true)"),
            opt("timeout_secs", ParamType::Number { min: 0.0, max: 3600.0 }, "longest wait (default 600)"),
        ],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            match a.opt_path("path") {
                Some(p) => {
                    let p = s.access.read(&p)?;
                    if !p.is_dir() {
                        return Err(en!("{path} is not a folder", path = p.display()));
                    }
                    s.add_library_folder(p);
                }
                None => s.rescan_all(),
            }
            let mut finished = false;
            if s.is_offline() && a.bool_or("wait", true) {
                let timeout = Duration::from_secs_f64(a.opt_number("timeout_secs").unwrap_or(600.0));
                finished = s.wait_for_scan(timeout);
                s.refresh_browser();
            }
            Ok(json!({"finished": finished, "scanning": s.browser.scanner.is_some(), "track_count": s.browser.track_count}))
        },
    },
    CommandSpec {
        id: "library.import",
        label: "Import library",
        help: "Import tracks, playlists and cues from a Rekordbox XML, iTunes XML, M3U playlist or Serato folder (a live session imports in the background and reports in the status line).",
        params: &[
            req("kind", ParamType::Choice(&IMPORT_KINDS), "what to import"),
            req("path", ParamType::Path, "file or folder to import"),
        ],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let kind = match a.text("kind")? {
                "rekordbox" => ImportKind::RekordboxXml,
                "itunes" => ImportKind::ItunesXml,
                "m3u" => ImportKind::M3u,
                _ => ImportKind::SeratoFolder,
            };
            let path = s.access.read(&a.path("path")?)?;
            if !s.is_offline() {
                // A live session imports in the background and says so in the status line.
                let pending = crate::import::start(s, kind, path);
                return Ok(json!({"started": true, "pending": pending}));
            }
            let r = djcraft_library::import::run_import(&s.library, kind, &path).map_err(|e| e.to_string())?;
            s.browser.dirty = true;
            s.refresh_browser();
            Ok(json!({
                "tracks_added": r.tracks_added,
                "tracks_present": r.tracks_present,
                "missing_files": r.missing_files,
                "playlists_created": r.playlists_created,
                "cues_imported": r.cues_imported,
            }))
        },
    },
    // ------------------------------------------------------------------ queue and automix
    CommandSpec {
        id: "queue.add",
        label: "Add to queue",
        help: "Add a library track to the end of the queue (`next`: to the front).",
        params: &[req("track_id", TRACK_ID, "library track id"), opt("next", ParamType::Bool, "play next")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let id = a.int("track_id")?;
            if s.library.lock().track(id).ok().flatten().is_none() {
                return Err(en!("no track with id {id}", id = id));
            }
            s.queue_add(id, a.bool_or("next", false));
            s.refresh_queue();
            Ok(json!({"queue_length": s.queue.rows.len()}))
        },
    },
    CommandSpec {
        id: "queue.add.selected",
        label: "Queue selected track",
        help: "Add the track selected in the browser to the queue.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            if s.browser.selected.and_then(|i| s.browser.rows.get(i)).is_none() {
                return Err(en!("no track is selected in the library"));
            }
            s.queue_add_selected();
            s.refresh_queue();
            Ok(json!({"queue_length": s.queue.rows.len()}))
        },
    },
    CommandSpec {
        id: "queue.remove",
        label: "Remove from queue",
        help: "Remove queue entry `index` (1 = first).",
        params: &[req("index", ParamType::Int { min: 1, max: 1_000_000 }, "queue position")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let i = a.index("index")?;
            s.refresh_queue();
            if i >= s.queue.rows.len() {
                return Err(en!("the queue has {rows} entries", rows = s.queue.rows.len()));
            }
            s.queue_remove(i);
            Ok(json!({"queue_length": s.queue.rows.len()}))
        },
    },
    CommandSpec {
        id: "queue.clear",
        label: "Clear queue",
        help: "Empty the queue.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.queue_clear();
            ok()
        },
    },
    CommandSpec {
        id: "queue.load",
        label: "Load from queue",
        help: "Load queue entry `index` into a deck and take it off the queue.",
        params: &[req("index", ParamType::Int { min: 1, max: 1_000_000 }, "queue position"), DECK],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let (i, d) = (a.index("index")?, a.deck("deck")?);
            s.refresh_queue();
            if i >= s.queue.rows.len() {
                return Err(en!("the queue has {rows} entries", rows = s.queue.rows.len()));
            }
            s.queue_load_to_deck(i, d);
            load_outcome(s, d)
        },
    },
    CommandSpec {
        id: "queue.list",
        label: "Queue",
        help: "The queued tracks in order.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            s.refresh_queue();
            Ok(json!({"rows": s.queue.rows.iter().map(inspect::track).collect::<Vec<_>>()}))
        },
    },
    CommandSpec {
        id: "automix.toggle",
        label: "Automix",
        help: "Let DjCraft mix the queue on decks A and B.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let on = toggle_or(a.opt_bool("on"), s.config.automix.enabled);
            if on != s.config.automix.enabled {
                s.toggle_automix();
            }
            Ok(json!({"automix": on}))
        },
    },
    CommandSpec {
        id: "automix.skip",
        label: "Automix: next track",
        help: "Mix into the next queued track now.",
        params: &[],
        effect: Effect::Changes,
        enabled: |s| if s.config.automix.enabled { Ok(()) } else { Err(en!("automix is off")) },
        run: |s, _| {
            s.automix_skip();
            ok()
        },
    },
    // ------------------------------------------------------------------ recording and streaming
    CommandSpec {
        id: "record.toggle",
        label: "Record",
        help: "Start or stop recording the master to a WAV file (`path`, or a new file in the recordings folder).",
        params: &[opt("path", ParamType::Path, "WAV file to record to")],
        effect: Effect::Files,
        enabled: |s| {
            if s.is_offline() {
                Err(en!("an offline session renders with render.start instead of recording"))
            } else {
                Ok(())
            }
        },
        run: |s, a| {
            if s.engine.is_recording() {
                let saved = s.stop_recording();
                Ok(json!({"recording": false, "saved": saved.map(|p| p.display().to_string())}))
            } else {
                let path = s.start_recording(a.opt_path("path"))?;
                Ok(json!({"recording": true, "path": path.display().to_string()}))
            }
        },
    },
    CommandSpec {
        id: "broadcast.toggle",
        label: "Go live",
        help: "Start or stop streaming the master to the server in the broadcast settings.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let live = s.broadcast.broadcaster.is_some();
            let on = toggle_or(a.opt_bool("on"), live);
            if on && !live {
                crate::broadcast::start(s);
                if s.broadcast.broadcaster.is_none() {
                    return Err(s.status.clone());
                }
            } else if !on && live {
                crate::broadcast::stop(s);
                s.set_status(en!("Broadcast stopped"));
            }
            Ok(json!({"live": s.broadcast.broadcaster.is_some()}))
        },
    },
    // ---- live streaming: status, settings, title ----
    CommandSpec {
        id: "broadcast.status",
        label: "Broadcast status",
        help: "Live stream state (idle, connecting, reconnecting, live, error), counters, the last error and the settings (without the password).",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(crate::broadcast::inspect(s)),
    },
    CommandSpec {
        id: "broadcast.configure",
        label: "Broadcast settings",
        help: "Change the live stream settings given (others stay) and save them. Refused while live. Returns the settings and whether they are ready to connect.",
        params: &[
            opt("host", ParamType::Text, "server host name or address"),
            opt("port", ParamType::Int { min: 1, max: 65_535 }, "server port"),
            opt("tls", ParamType::Bool, "connect with TLS (https)"),
            opt("mount", ParamType::Text, "mount point, such as /live"),
            opt("user", ParamType::Text, "source user name"),
            opt("password", ParamType::Text, "source password"),
            opt("name", ParamType::Text, "stream name"),
            opt("description", ParamType::Text, "stream description"),
            opt("genre", ParamType::Text, "genre"),
            opt("url", ParamType::Text, "the stream's web site"),
            opt("format", ParamType::Choice(&crate::broadcast::CODEC_IDS), "vorbis, opus or mp3"),
            opt("bitrate", ParamType::Int { min: 32, max: 512 }, "kbit/s (moved to the nearest one the format offers)"),
            opt("public", ParamType::Bool, "allow listing in public directories"),
            opt("send_metadata", ParamType::Bool, "send the on-air track's title"),
        ],
        effect: Effect::Changes,
        enabled: |s| {
            if s.broadcast.broadcaster.is_some() {
                Err(en!("disconnect before changing the broadcast settings"))
            } else {
                Ok(())
            }
        },
        run: |s, a| crate::broadcast::configure(s, a),
    },
    CommandSpec {
        id: "broadcast.now_playing",
        label: "Stream title",
        help: "Set the \"now playing\" title sent to listeners instead of the on-air deck's; leave `text` out or empty to follow the decks again.",
        params: &[opt("text", ParamType::Text, "the title, such as \"Artist - Title\"")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            crate::broadcast::set_title_override(s, a.opt_text("text"));
            crate::broadcast::tick(s);
            Ok(json!({"title_override": s.broadcast.title_override, "now_playing": s.broadcast.last_song}))
        },
    },
    // ------------------------------------------------------------------ video decks
    CommandSpec {
        id: "video.state",
        label: "Video mixer state",
        help: "The video mixer settings, what is on screen (layers per deck) and every deck's movie: codec, size, whether its pictures decode and why not.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(crate::video::inspect(s)),
    },
    CommandSpec {
        id: "video.transition.set",
        label: "Video transition",
        help: "How the picture changes from side A to side B: cut, fade, wipe_left, wipe_right, add (additive dissolve), beat_cut (cut on the next beat of the incoming deck) or pattern (a greyscale pattern sweeps, see video.pattern.set).",
        params: &[req("transition", ParamType::Choice(&crate::video::TRANSITION_NAMES), "the transition")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let t = crate::video::transition_from_name(a.text("transition")?).ok_or(en!("unknown transition"))?;
            s.config.video.transition = t;
            s.save_config();
            Ok(json!({"transition": crate::video::transition_name(t)}))
        },
    },
    CommandSpec {
        id: "video.transition.next",
        label: "Next video transition",
        help: "Select the next video transition (cut, fade, wipe left, wipe right, add, cut on the beat, pattern, then cut again).",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            let t = s.config.video.transition.next();
            s.config.video.transition = t;
            s.set_status(en!("Video transition: {name}", name = t.name()));
            s.save_config();
            Ok(json!({"transition": crate::video::transition_name(t)}))
        },
    },
    CommandSpec {
        id: "video.link",
        label: "Video follows crossfader",
        help: "Whether the video mix follows the audio crossfader (on) or the video fader (off).",
        params: &[ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let on = toggle_or(a.opt_bool("on"), s.config.video.link);
            s.config.video.link = on;
            s.set_status(if on { en!("Video mix follows the crossfader") } else { en!("Video mix uses the video fader") });
            s.save_config();
            Ok(json!({"link": on}))
        },
    },
    CommandSpec {
        id: "video.fader.set",
        label: "Video fader",
        help: "The video fader, 0 (side A) to 1 (side B); it sets the mix when video.link is off.",
        params: &[req("value", UNIT, "fader position")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.video.fader = a.number("value")? as f32;
            Ok(json!({"fader": s.video.fader, "link": s.config.video.link}))
        },
    },
    CommandSpec {
        id: "video.caption",
        label: "Video caption",
        help: "Show the artist and title of the deck on screen as a caption on the output.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.config.video.caption = toggle_or(a.opt_bool("on"), s.config.video.caption);
            s.save_config();
            Ok(json!({"caption": s.config.video.caption}))
        },
    },
    CommandSpec {
        id: "video.delay.set",
        label: "Picture delay",
        help: "Delay the pictures against the sound, in milliseconds (negative shows them earlier), to match a projector's latency.",
        params: &[req("ms", ParamType::Number { min: -500.0, max: 500.0 }, "delay in milliseconds")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.config.video.av_offset_ms = a.number("ms")? as f32;
            s.save_config();
            Ok(json!({"delay_ms": s.config.video.av_offset_ms}))
        },
    },
    CommandSpec {
        id: "video.decode_size.set",
        label: "Video decode size",
        help: "Decode pictures at most 720 or 1080 lines high (larger videos are scaled down); open movies reopen at the new size.",
        params: &[req("height", ParamType::Choice(&crate::video::DECODE_SIZES), "720 or 1080")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let h: u32 = a.text("height")?.parse().map_err(|_| en!("height must be 720 or 1080"))?;
            if s.config.video.max_height != h {
                s.config.video.max_height = h;
                s.save_config();
                crate::video::reopen(s);
            }
            Ok(json!({"decode_height": h}))
        },
    },
    CommandSpec {
        id: "video.output.show",
        label: "Video output window",
        help: "Open or close the video output window (desktop app only).",
        params: &[opt("show", ParamType::Bool, "open or close; leave out to toggle")],
        effect: Effect::Changes,
        enabled: has_window,
        run: |s, a| {
            let show = toggle_or(a.opt_bool("show"), s.video.output_open);
            s.video.output_open = show;
            s.video.output_fullscreen = show && s.config.video.fullscreen;
            Ok(json!({"shown": show, "fullscreen": s.video.output_fullscreen}))
        },
    },
    CommandSpec {
        id: "video.output.fullscreen",
        label: "Video output full screen",
        help: "Show the video output window full screen on the screen it is on (desktop app only; opens the window).",
        params: &[ON],
        effect: Effect::Changes,
        enabled: has_window,
        run: |s, a| {
            let on = toggle_or(a.opt_bool("on"), s.video.output_fullscreen);
            s.video.output_open = s.video.output_open || on;
            s.video.output_fullscreen = on;
            s.config.video.fullscreen = on;
            s.save_config();
            Ok(json!({"shown": s.video.output_open, "fullscreen": on}))
        },
    },
    // ------------------------------------------------------------------ session
    CommandSpec {
        id: "session.state",
        label: "Session state",
        help: "Every deck, the mixer, the engine and the library at once (no screenshot).",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            s.refresh_browser_if_dirty();
            Ok(inspect::session(s))
        },
    },
    CommandSpec {
        id: "engine.stats",
        label: "Engine statistics",
        help: "Sample rate, audio device, load, xruns, recording and streaming.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(inspect::engine(s)),
    },
    CommandSpec {
        id: "session.advance",
        label: "Advance time",
        help: "Render `seconds` of the mix (offline sessions), into the render file when one is open.",
        params: &[req("seconds", ParamType::Number { min: 0.0, max: 3600.0 }, "audio time to render")],
        effect: Effect::Changes,
        enabled: offline_only,
        run: |s, a| {
            let frames = s.advance(a.number("seconds")?)?;
            Ok(json!({"frames": frames, "seconds": frames as f64 / f64::from(s.sample_rate())}))
        },
    },
    CommandSpec {
        id: "render.start",
        label: "Render to file",
        help: "Write what session.advance renders to a WAV file (offline sessions).",
        params: &[req("path", ParamType::Path, "WAV file to write")],
        effect: Effect::Files,
        enabled: offline_only,
        run: |s, a| {
            let path = s.start_render(&a.path("path")?)?;
            Ok(json!({"path": path.display().to_string()}))
        },
    },
    CommandSpec {
        id: "render.stop",
        label: "Finish render",
        help: "Close the render file; returns its length and peak.",
        params: &[],
        effect: Effect::Files,
        enabled: offline_only,
        run: |s, _| {
            let summary = s.finish_render()?.ok_or(en!("no render is running"))?;
            serde_json::to_value(summary).map_err(|e| e.to_string())
        },
    },    // ------------------------------------------------------------------ stems
    CommandSpec {
        id: "deck.stem.gain",
        label: "Stem level",
        help: "Set a stem's fader level (`value` 0–1) or move it by `delta`. Stems are a \
               signal-processing approximation (docs/STEMS.md).",
        params: &[
            DECK,
            STEM,
            opt("value", UNIT, "level 0–1"),
            opt("delta", ParamType::Number { min: -1.0, max: 1.0 }, "change of level"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let stem = stem_arg(a)?;
            let current = s.decks[d].stems.gain[stem.index()];
            let v = match (a.opt_number("value"), a.opt_number("delta")) {
                (Some(v), _) => v as f32,
                (None, Some(delta)) => current + delta as f32,
                (None, None) => return Err(en!("give `value` or `delta`")),
            };
            s.set_stem_gain(d, stem, v);
            Ok(json!({"stem": stem.id(), "gain": s.decks[d].stems.gain[stem.index()]}))
        },
    },
    CommandSpec {
        id: "deck.stem.mute",
        label: "Mute stem",
        help: "Mute or unmute a stem (toggles unless `on` is given).",
        params: &[DECK, STEM, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let stem = stem_arg(a)?;
            let on = toggle_or(a.opt_bool("on"), s.decks[d].stems.mute[stem.index()]);
            s.set_stem_mute(d, stem, on);
            Ok(json!({"stem": stem.id(), "mute": on}))
        },
    },
    CommandSpec {
        id: "deck.stem.solo",
        label: "Solo stem",
        help: "Solo a stem (toggles unless `on` is given); any solo silences the others.",
        params: &[DECK, STEM, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let stem = stem_arg(a)?;
            let on = toggle_or(a.opt_bool("on"), s.decks[d].stems.solo[stem.index()]);
            s.set_stem_solo(d, stem, on);
            Ok(json!({"stem": stem.id(), "solo": on}))
        },
    },
    CommandSpec {
        id: "deck.stem.acapella",
        label: "Acapella",
        help: "Vocals only; again for the full mix.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.stem_shortcut(d, djcraft_engine::StemShortcut::Acapella);
            Ok(crate::stems::inspect(s, d))
        },
    },
    CommandSpec {
        id: "deck.stem.instrumental",
        label: "Instrumental",
        help: "Everything but the vocals; again for the full mix.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.stem_shortcut(d, djcraft_engine::StemShortcut::Instrumental);
            Ok(crate::stems::inspect(s, d))
        },
    },
    CommandSpec {
        id: "deck.stem.reset",
        label: "Unmute all stems",
        help: "Clear every stem mute and solo (fader levels stay).",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.stem_shortcut(d, djcraft_engine::StemShortcut::Reset);
            Ok(crate::stems::inspect(s, d))
        },
    },
    CommandSpec {
        id: "deck.stem.state",
        label: "Stem state",
        help: "Separation status and the stem controls of a deck.",
        params: &[DECK],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| Ok(crate::stems::inspect(s, a.deck("deck")?)),
    },
    CommandSpec {
        id: "stems.enable",
        label: "Stem separation",
        help: "Separate loaded tracks into stems (toggles unless `on` is given); applies to the next load.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let on = toggle_or(a.opt_bool("on"), s.config.stems.enabled);
            s.config.stems.enabled = on;
            s.save_config();
            Ok(json!({"enabled": on}))
        },
    },
    // ------------------------------------------------------------------ HID controllers
    CommandSpec {
        id: "hid.state",
        label: "HID state",
        help: "HID controller support: whether this operating system has it, the connection, the active mapping with its bindings, and any learn or LED search in progress.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(crate::hid::inspect(s)),
    },
    CommandSpec {
        id: "hid.devices",
        label: "HID devices",
        help: "List the HID interfaces that are attached (path, ids, product, usage page and usage). Fails with the reason where HID controllers are not supported (Windows and macOS: not yet) or the list cannot be read; an empty list means nothing is attached.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            s.refresh_hid_devices()?;
            Ok(crate::hid::devices_json(s))
        },
    },
    CommandSpec {
        id: "hid.open",
        label: "Open HID device",
        help: "Connect to a HID device by its `path` from hid.devices: a saved mapping for it is loaded, otherwise an empty mapping is started to learn. The connection is made in the background; hid.state shows when it is up.",
        params: &[req("device", ParamType::Text, "device path from hid.devices")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let wanted = a.text("device")?;
            let device = s
                .refresh_hid_devices()?
                .iter()
                .find(|d| d.path == wanted)
                .cloned()
                .ok_or(en!("no attached HID device has that path (see hid.devices)"))?;
            s.hid_select_device(&device);
            Ok(crate::hid::inspect(s))
        },
    },
    CommandSpec {
        id: "hid.close",
        label: "Close HID device",
        help: "Disconnect the HID controller (its LEDs are switched off) and do not reconnect until a device or mapping is chosen again.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.close_hid();
            Ok(crate::hid::inspect(s))
        },
    },
    CommandSpec {
        id: "hid.enable",
        label: "HID controllers",
        help: "Switch HID controller support on or off (toggles unless `on` is given); off disconnects the controller.",
        params: &[ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let on = toggle_or(a.opt_bool("on"), s.config.hid_enabled);
            s.set_hid_enabled(on);
            Ok(json!({"enabled": on}))
        },
    },
    CommandSpec {
        id: "hid.mapping.list",
        label: "HID mappings",
        help: "The HID mappings (*.hid.toml) in the mappings folder.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            s.scan_hid_mappings();
            Ok(crate::hid::mappings_json(s))
        },
    },
    CommandSpec {
        id: "hid.mapping.load",
        label: "Load HID mapping",
        help: "Read a HID mapping file, make it the active one and connect to the device it is for. A mapping that asks for feature reports is refused.",
        params: &[req("path", ParamType::Path, "mapping file (.hid.toml)")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            s.load_hid_mapping(&a.path("path")?)?;
            Ok(crate::hid::inspect(s))
        },
    },
    CommandSpec {
        id: "hid.mapping.save",
        label: "Save HID mapping",
        help: "Write the active mapping to `path`; without it, to its own file in the mappings folder, where it is found again when its device is plugged in.",
        params: &[opt("path", ParamType::Path, "file to write (an export when outside the mappings folder)")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let path = a.opt_path("path");
            let written = s.save_hid_mapping(path.as_deref())?;
            Ok(json!({"path": written.display().to_string()}))
        },
    },
    CommandSpec {
        id: "hid.learn.start",
        label: "HID learn",
        help: "Learn which control of the connected device runs an action: call it, then move the control (press a button; sweep a fader; turn an encoder or jog). The result is bound in the active mapping; hid.state shows progress and the outcome in `message`. `action`, `deck`, `index` and `value` are as in mapping files.",
        params: &[
            req("action", ParamType::Text, "action name, e.g. play, hot_cue, jog, volume"),
            opt("deck", ParamType::Deck, "deck, for deck actions"),
            opt("index", ParamType::Int { min: 1, max: 64 }, "hot cue, pad, FX slot or sampler pad number"),
            opt("value", ParamType::Number { min: -1000.0, max: 1000.0 }, "beats for loops and jumps"),
            opt("numbered", ParamType::Bool, "the first byte of every report is a report id"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            if let Some(n) = a.opt_bool("numbered") {
                s.hid.numbered = n;
            }
            let deck = a.opt_deck("deck").map(|d| d + 1);
            let index = a.opt_int("index").and_then(|i| usize::try_from(i).ok());
            let hint = s.start_hid_learn(a.text("action")?, deck, index, a.opt_number("value"))?;
            Ok(json!({"learning": true, "hint": hint}))
        },
    },
    CommandSpec {
        id: "hid.learn.cancel",
        label: "Cancel HID learn",
        help: "Stop learning a control.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.cancel_hid_learn();
            ok()
        },
    },
    CommandSpec {
        id: "hid.led.start",
        label: "Find a LED",
        help: "Start the LED finder: light one bit of an output report at a time (hid.led.step) until the right LED shows, then bind it with hid.led.accept. Only for devices that accept output reports.",
        params: &[
            req("state", ParamType::Choice(&crate::hid::STATE_NAMES), "the application state the LED shows"),
            opt("deck", ParamType::Deck, "deck, for deck states (default 1)"),
            opt("index", ParamType::Int { min: 1, max: 64 }, "hot cue, FX slot or pad number for indexed states"),
            opt("report", ParamType::Int { min: 0, max: 255 }, "output report id (default 0: unnumbered)"),
            opt("length", ParamType::Int { min: 1, max: 1024 }, "report length in bytes, id included (default 8)"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let state = crate::hid::state_by_name(a.text("state")?).ok_or(en!("unknown state"))?;
            let to_usize = |v: i64| usize::try_from(v).unwrap_or(1);
            s.start_led_finder(
                state,
                a.opt_deck("deck").map_or(1, |d| d + 1),
                a.opt_int("index").map_or(1, to_usize),
                a.opt_int("report").and_then(|r| u8::try_from(r).ok()).unwrap_or(0),
                a.opt_int("length").map_or(8, to_usize),
            )?;
            Ok(crate::hid::inspect(s)["led_search"].clone())
        },
    },
    CommandSpec {
        id: "hid.led.step",
        label: "Next LED candidate",
        help: "Move the LED finder to another bit and light it (next, previous, or the first bit of the next byte).",
        params: &[opt("move", ParamType::Choice(&["next", "previous", "next_byte"]), "next (default), previous or next_byte")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.step_led_finder(a.opt_text("move").unwrap_or("next"))?;
            Ok(crate::hid::inspect(s)["led_search"].clone())
        },
    },
    CommandSpec {
        id: "hid.led.accept",
        label: "Bind the lit LED",
        help: "The LED that is lit belongs to the state: bind it in the active mapping.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.accept_led_finder()?;
            ok()
        },
    },
    CommandSpec {
        id: "hid.led.stop",
        label: "Stop the LED finder",
        help: "Stop the LED search and switch its LED off.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.stop_led_finder();
            ok()
        },
    },
    CommandSpec {
        id: "hid.led.test",
        label: "LED test",
        help: "Light every bound output of the active mapping for one second.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.start_hid_led_test()?;
            ok()
        },
    },
    CommandSpec {
        id: "hid.binding.set",
        label: "Change a HID control",
        help: "Change a control of the active mapping by its number in hid.state: `invert` for a button that is active-low, `steps_per_turn` for the counter steps of one jog turn.",
        params: &[
            req("number", ParamType::Int { min: 1, max: 4096 }, "control number, from 1"),
            opt("invert", ParamType::Bool, "button is active-low"),
            opt("steps_per_turn", ParamType::Int { min: 1, max: 65535 }, "jog steps per turn"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let number = usize::try_from(a.int("number")?).map_err(|_| en!("bad number"))?;
            let steps = a.opt_int("steps_per_turn").and_then(|v| u32::try_from(v).ok());
            s.set_hid_binding(number.saturating_sub(1), a.opt_bool("invert"), steps)?;
            ok()
        },
    },
    CommandSpec {
        id: "hid.binding.remove",
        label: "Remove a HID binding",
        help: "Remove a control (`input`) or an LED (`output`) from the active mapping by its number in hid.state (counting from 1).",
        params: &[
            req("list", ParamType::Choice(&["input", "output"]), "input or output"),
            req("number", ParamType::Int { min: 1, max: 4096 }, "binding number, from 1"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let number = usize::try_from(a.int("number")?).map_err(|_| en!("bad number"))?;
            s.remove_hid_binding(a.text("list")? == "input", number.saturating_sub(1))?;
            ok()
        },
    },
];
