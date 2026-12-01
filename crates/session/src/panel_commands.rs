//! Registered commands for the controls the window has beyond what a controller maps: waveform
//! scratching and nudging, panel layout, hot cue and saved loop styling, the beat grid editor,
//! the library browser (sort, filter, tabs, playlists, smart playlists, ratings, export), the
//! queue order, the stem cache and settings.
//!
//! They are separate from [`crate::commands`] only to keep that table readable; both are one
//! registry ([`crate::commands::all`]) and every panel control runs through it, so anything a
//! panel can do an automation client can do too.

use crate::registry::{always, opt, req, CommandSpec, Effect, ParamSpec, ParamType};
use crate::{inspect, settings, Session, SidebarTab};
use djcraft_engine::dvs::DvsMode;
use djcraft_engine::track::NUM_HOT_CUES;
use djcraft_engine::{Command, NUM_SAMPLER_PADS};
use djcraft_library::{SmartPlaylist, SortBy, TrackQuery};
use serde_json::{json, Value};
use std::time::Instant;

use crate::performance::NUM_SAVED_LOOPS;

const DECK: ParamSpec = req("deck", ParamType::Deck, "the deck");
const TRACK_ID: ParamType = ParamType::Int { min: 1, max: i64::MAX };
const ROW_ID: ParamType = ParamType::Int { min: 0, max: i64::MAX };
const HOT_CUE: ParamSpec =
    req("index", ParamType::Int { min: 1, max: NUM_HOT_CUES as i64 }, "hot cue number");
const LOOP_SLOT: ParamSpec =
    req("index", ParamType::Int { min: 1, max: NUM_SAVED_LOOPS as i64 }, "saved loop slot");
const SAMPLER_PAD: ParamSpec =
    req("pad", ParamType::Int { min: 1, max: NUM_SAMPLER_PADS as i64 }, "sampler pad number");
const ON: ParamSpec = opt("on", ParamType::Bool, "on or off; leave out to toggle");
/// Longest hot cue or saved loop label (characters).
pub const MAX_LABEL_CHARS: usize = 32;

const DVS_MODES: [&str; 3] = ["off", "relative", "through"];
const CURVES: [&str; 3] = ["equal_power", "linear", "sharp"];
/// Sort columns of `library.sort`.
pub const SORT_IDS: [&str; 10] =
    ["title", "artist", "album", "genre", "bpm", "key", "duration", "added", "rating", "play_count"];
/// Tabs of the library sidebar.
pub const TAB_IDS: [&str; 5] = ["playlists", "folders", "history", "sampler", "queue"];

fn ok() -> Result<Value, String> {
    Ok(json!({"ok": true}))
}

fn sort_by(id: &str) -> Option<SortBy> {
    Some(match id {
        "title" => SortBy::Title,
        "artist" => SortBy::Artist,
        "album" => SortBy::Album,
        "genre" => SortBy::Genre,
        "bpm" => SortBy::Bpm,
        "key" => SortBy::Key,
        "duration" => SortBy::Duration,
        "added" => SortBy::Added,
        "rating" => SortBy::Rating,
        "play_count" => SortBy::PlayCount,
        _ => return None,
    })
}

pub fn sort_id(s: SortBy) -> &'static str {
    SORT_IDS.iter().copied().find(|id| sort_by(id) == Some(s)).unwrap_or("title")
}

fn tab_of(id: &str) -> Option<SidebarTab> {
    Some(match id {
        "playlists" => SidebarTab::Playlists,
        "folders" => SidebarTab::Folders,
        "history" => SidebarTab::History,
        "sampler" => SidebarTab::Sampler,
        "queue" => SidebarTab::Queue,
        _ => return None,
    })
}

fn tab_id(t: SidebarTab) -> &'static str {
    match t {
        SidebarTab::Playlists => "playlists",
        SidebarTab::Folders => "folders",
        SidebarTab::History => "history",
        SidebarTab::Sampler => "sampler",
        SidebarTab::Queue => "queue",
    }
}

fn label_arg(a: &crate::registry::Args) -> Result<Option<String>, String> {
    match a.opt_text("label") {
        Some(l) if l.chars().count() > MAX_LABEL_CHARS => {
            Err(format!("`label` is at most {MAX_LABEL_CHARS} characters"))
        }
        Some(l) => Ok(Some(l.to_string())),
        None => Ok(None),
    }
}

/// Run a library change and report a database error as the command's error.
fn db<T>(r: Result<T, impl std::fmt::Display>) -> Result<T, String> {
    r.map_err(|e| format!("library: {e}"))
}

/// The panel and settings commands.
pub static COMMANDS: &[CommandSpec<Session>] = &[
    // ------------------------------------------------------------------ deck (waveform, jog)
    CommandSpec {
        id: "deck.scratch",
        label: "Scratch speed",
        help: "While the platter or waveform is held (`deck.jog.touch`), play at `velocity` times normal speed (negative: backwards).",
        params: &[DECK, req("velocity", ParamType::Number { min: -20.0, max: 20.0 }, "playback rate")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.send(Command::ScratchVelocity(a.deck("deck")?, a.number("velocity")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.nudge",
        label: "Nudge",
        help: "Play at `rate` times the tempo for a moment (0.5–2), as a turn of the jog rim does; 1 releases.",
        params: &[DECK, req("rate", ParamType::Number { min: 0.5, max: 2.0 }, "tempo multiplier")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let rate = a.number("rate")?;
            let deck = s.decks.get_mut(d).ok_or("no such deck")?;
            if (rate - 1.0).abs() < 1e-9 {
                deck.jog_last_time = None;
                // A held bend button keeps the speed it set.
                if deck.bend_dir == 0 {
                    s.send(Command::SetBend(d, 1.0));
                }
            } else {
                deck.jog_last_time = Some(Instant::now());
                s.send(Command::SetBend(d, rate));
            }
            ok()
        },
    },
    CommandSpec {
        id: "deck.seek.relative",
        label: "Nudge position",
        help: "Move the playhead by `seconds` (negative: back).",
        params: &[DECK, req("seconds", ParamType::Number { min: -3600.0, max: 3600.0 }, "distance")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let sr = f64::from(s.sample_rate());
            s.send(Command::SeekRelative(a.deck("deck")?, a.number("seconds")? * sr));
            ok()
        },
    },
    CommandSpec {
        id: "deck.view",
        label: "Deck panel layout",
        help: "Show or hide the effects row and the beat grid editor row of a deck panel, and set how many seconds of waveform it shows.",
        params: &[
            DECK,
            opt("fx", ParamType::Bool, "show the effects row"),
            opt("grid", ParamType::Bool, "show the beat grid editor row"),
            opt("zoom_secs", ParamType::Number { min: 1.0, max: 60.0 }, "seconds of waveform in view"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let deck = s.decks.get_mut(d).ok_or("no such deck")?;
            if let Some(v) = a.opt_bool("fx") {
                deck.show_fx = v;
            }
            if let Some(v) = a.opt_bool("grid") {
                deck.perf.show_grid = v;
            }
            if let Some(z) = a.opt_number("zoom_secs") {
                deck.zoom_secs = z as f32;
            }
            Ok(json!({"fx": deck.show_fx, "grid": deck.perf.show_grid, "zoom_secs": deck.zoom_secs}))
        },
    },
    CommandSpec {
        id: "deck.dvs_mode.set",
        label: "Timecode mode",
        help: "Set the deck's timecode control mode: off (internal transport), relative (the record drives speed) or through (the input replaces the track).",
        params: &[DECK, req("mode", ParamType::Choice(&DVS_MODES), "off, relative or through")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let mode = match a.text("mode")? {
                "relative" => DvsMode::Relative,
                "through" => DvsMode::Through,
                _ => DvsMode::Off,
            };
            s.send(Command::SetDvsMode(a.deck("deck")?, mode));
            ok()
        },
    },
    // ------------------------------------------------------------------ cues, loops and the grid
    CommandSpec {
        id: "deck.hot_cue.style",
        label: "Hot cue label and colour",
        help: "Name a hot cue and/or give it a colour (0xRRGGBB as a number); `default_color` goes back to the pad's own colour.",
        params: &[
            DECK,
            HOT_CUE,
            opt("label", ParamType::Text, "label (at most 32 characters; empty clears it)"),
            opt("color", ParamType::Int { min: 0, max: 0xFF_FFFF }, "colour as 0xRRGGBB"),
            opt("default_color", ParamType::Bool, "use the pad's default colour"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (d, i) = (a.deck("deck")?, a.index("index")?);
            let label = label_arg(a)?;
            let meta = s
                .decks
                .get_mut(d)
                .and_then(|k| k.perf.cue_meta.get_mut(i))
                .ok_or("no such hot cue")?;
            if let Some(l) = label {
                meta.label = l;
            }
            if let Some(c) = a.opt_int("color") {
                meta.color = Some(c as u32);
            }
            if a.bool_or("default_color", false) {
                meta.color = None;
            }
            Ok(json!({"label": meta.label, "color": meta.color}))
        },
    },
    CommandSpec {
        id: "deck.saved_loop.save",
        label: "Save loop",
        help: "Save the active loop into a saved loop slot (keeping the slot's label).",
        params: &[DECK, LOOP_SLOT],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.save_loop_to_slot(a.deck("deck")?, a.index("index")?);
            ok()
        },
    },
    CommandSpec {
        id: "deck.saved_loop.delete",
        label: "Delete saved loop",
        help: "Empty a saved loop slot.",
        params: &[DECK, LOOP_SLOT],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.delete_saved_loop(a.deck("deck")?, a.index("index")?);
            ok()
        },
    },
    CommandSpec {
        id: "deck.saved_loop.label",
        label: "Label saved loop",
        help: "Name a saved loop (at most 32 characters).",
        params: &[DECK, LOOP_SLOT, req("label", ParamType::Text, "label")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (d, i) = (a.deck("deck")?, a.index("index")?);
            let label = label_arg(a)?.unwrap_or_default();
            match s.decks.get_mut(d).and_then(|k| k.perf.saved_loops.get_mut(i)) {
                Some(Some(l)) => {
                    l.label = label;
                    ok()
                }
                _ => Err("that saved loop slot is empty".into()),
            }
        },
    },
    CommandSpec {
        id: "deck.grid.tap",
        label: "Tap tempo",
        help: "Tap the beat: after a few taps the track's grid takes the tapped tempo.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.tap_tempo(d);
            Ok(json!({"taps": s.decks.get(d).map_or(0, |k| k.perf.tap.count())}))
        },
    },
    CommandSpec {
        id: "deck.grid.scale",
        label: "Scale grid tempo",
        help: "Multiply the beat grid tempo by `factor` (2 doubles, 0.5 halves).",
        params: &[DECK, req("factor", ParamType::Number { min: 0.25, max: 4.0 }, "multiplier")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.grid_edit(d, Command::ScaleBpm(d, a.number("factor")?));
            ok()
        },
    },
    CommandSpec {
        id: "deck.grid.anchor",
        label: "First beat here",
        help: "Put the beat grid's first beat at the playhead.",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.grid_edit(d, Command::SetGridAnchorHere(d));
            ok()
        },
    },
    CommandSpec {
        id: "deck.grid.shift",
        label: "Move grid",
        help: "Move the beat grid by `ms` milliseconds (negative: earlier).",
        params: &[DECK, req("ms", ParamType::Number { min: -1000.0, max: 1000.0 }, "distance")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            let frames = a.number("ms")? / 1000.0 * f64::from(s.sample_rate());
            s.grid_edit(d, Command::ShiftGrid(d, frames));
            ok()
        },
    },
    CommandSpec {
        id: "deck.grid.bpm.adjust",
        label: "Adjust grid tempo",
        help: "Add `delta` BPM to the beat grid tempo.",
        params: &[DECK, req("delta", ParamType::Number { min: -10.0, max: 10.0 }, "BPM to add")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let d = a.deck("deck")?;
            s.grid_edit(d, Command::AdjustBpm(d, a.number("delta")?));
            ok()
        },
    },
    // ------------------------------------------------------------------ mixer and sampler
    CommandSpec {
        id: "mixer.crossfader_curve.set",
        label: "Crossfader curve",
        help: "Choose how the crossfader blends: equal_power (smooth), linear or sharp (cut).",
        params: &[req("curve", ParamType::Choice(&CURVES), "equal_power, linear or sharp")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.config.crossfader_curve = a.text("curve")?.to_string();
            s.save_config();
            s.send(Command::SetCrossfaderCurve(s.config.crossfader_curve()));
            ok()
        },
    },
    CommandSpec {
        id: "mixer.clip.reset",
        label: "Reset clip light",
        help: "Clear the master clip indicator.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.engine.shared().master_clip.store(false, std::sync::atomic::Ordering::Relaxed);
            ok()
        },
    },
    CommandSpec {
        id: "sampler.pad.loop",
        label: "Sampler pad loop",
        help: "Make a sampler pad loop (toggles unless `on` is given).",
        params: &[SAMPLER_PAD, ON],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let i = a.index("pad")?;
            let pad = s.pads.get_mut(i).ok_or("no such pad")?;
            pad.looped = a.opt_bool("on").unwrap_or(!pad.looped);
            let on = pad.looped;
            s.send(Command::SamplerLoop(i, on));
            Ok(json!({"loop": on}))
        },
    },
    CommandSpec {
        id: "sampler.pad.volume",
        label: "Sampler pad volume",
        help: "Set one sampler pad's volume (0–1).",
        params: &[SAMPLER_PAD, req("value", ParamType::Number { min: 0.0, max: 1.0 }, "volume")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let i = a.index("pad")?;
            let v = a.number("value")? as f32;
            s.pads.get_mut(i).ok_or("no such pad")?.volume = v;
            s.send(Command::SamplerVolume(i, v));
            ok()
        },
    },
    CommandSpec {
        id: "fx.plugin.folder.remove",
        label: "Remove plugin folder",
        help: "Remove a folder you added from the plugin search (1 = the first), then scan again.",
        params: &[req("index", ParamType::Int { min: 1, max: 1000 }, "folder number")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            if s.access.is_refused() {
                return Err(format!("automation path rejected: {}", s.access.describe()));
            }
            let i = a.index("index")?;
            if i >= s.config.plugins.folders.len() {
                return Err("no such plugin folder; see fx.plugin.list".into());
            }
            crate::plugins::remove_folder(s, i);
            Ok(crate::plugins::list_json(s))
        },
    },
    // ------------------------------------------------------------------ library browser
    CommandSpec {
        id: "library.sort",
        label: "Sort the browser",
        help: "Sort the track table by a column.",
        params: &[
            req("by", ParamType::Choice(&SORT_IDS), "column"),
            opt("descending", ParamType::Bool, "reverse the order"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let by = sort_by(a.text("by")?).ok_or("unknown column")?;
            s.browser.query.sort = by;
            s.browser.query.descending = a.bool_or("descending", false);
            s.browser.dirty = true;
            s.refresh_browser();
            Ok(json!({"by": sort_id(by), "descending": s.browser.query.descending}))
        },
    },
    CommandSpec {
        id: "library.filter",
        label: "Filter the browser",
        help: "Choose what the track table lists: a playlist (0 = all tracks), a smart playlist (0 = none), a library folder (empty = all), and the key and tempo matches against the focused deck.",
        params: &[
            opt("playlist", ROW_ID, "playlist id; 0 for all tracks"),
            opt("smart", ROW_ID, "smart playlist id; 0 for none"),
            opt("folder", ParamType::Text, "library folder; empty for all"),
            opt("key_match", ParamType::Bool, "only keys that mix with the focused deck's"),
            opt("bpm_match", ParamType::Bool, "only tempos within 8% of the focused deck's"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            if let Some(p) = a.opt_int("playlist") {
                s.browser.query.playlist = (p > 0).then_some(p);
                if p > 0 {
                    s.browser.smart_selected = None;
                }
            }
            if let Some(sp) = a.opt_int("smart") {
                s.browser.smart_selected = (sp > 0).then_some(sp);
                if sp > 0 {
                    s.browser.query.playlist = None;
                }
            }
            if let Some(f) = a.opt_text("folder") {
                s.browser.query.folder = (!f.is_empty()).then(|| f.to_string());
            }
            let focused = s.focused_deck;
            if let Some(on) = a.opt_bool("key_match") {
                s.browser.query.compatible_key = if on { s.decks.get(focused).and_then(|d| d.key) } else { None };
            }
            if let Some(on) = a.opt_bool("bpm_match") {
                let bpm = s.engine.shared().decks.get(focused).map_or(0.0, |d| d.bpm.get());
                if on && bpm <= 0.0 {
                    return Err("the focused deck has no tempo to match".into());
                }
                s.browser.query.bpm_range = on.then_some((bpm * 0.92, bpm * 1.08));
            }
            s.browser.dirty = true;
            s.refresh_browser();
            Ok(json!({"count": s.browser.rows.len()}))
        },
    },
    CommandSpec {
        id: "library.select",
        label: "Select a row",
        help: "Select browser row `index` (1 = the first).",
        params: &[req("index", ParamType::Int { min: 1, max: 1_000_000 }, "row number")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.refresh_browser_if_dirty();
            let i = a.index("index")?;
            if i >= s.browser.rows.len() {
                return Err(format!("the browser has {} rows", s.browser.rows.len()));
            }
            s.browser.selected = Some(i);
            Ok(json!({"selected": i + 1, "track": s.browser.rows.get(i).map(inspect::track)}))
        },
    },
    CommandSpec {
        id: "library.tab",
        label: "Sidebar tab",
        help: "Show a tab of the library sidebar: playlists, folders, history, sampler or queue.",
        params: &[req("tab", ParamType::Choice(&TAB_IDS), "tab")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let tab = tab_of(a.text("tab")?).ok_or("unknown tab")?;
            s.browser.tab = tab;
            if tab == SidebarTab::History {
                s.browser.dirty = true;
            }
            if tab == SidebarTab::Playlists {
                // A smart playlist only feeds the table while this tab is shown.
                s.browser.dirty = true;
            }
            Ok(json!({"tab": tab_id(tab)}))
        },
    },
    CommandSpec {
        id: "library.playlist.create",
        label: "New playlist",
        help: "Create a playlist and show it.",
        params: &[req("name", ParamType::Text, "name")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let name = a.text("name")?.trim().to_string();
            if name.is_empty() {
                return Err("a playlist needs a name".into());
            }
            let id = db(s.library.lock().create_playlist(&name))?;
            s.browser.query.playlist = Some(id);
            s.browser.smart_selected = None;
            s.browser.dirty = true;
            Ok(json!({"playlist": id, "name": name}))
        },
    },
    CommandSpec {
        id: "library.playlist.rename",
        label: "Rename playlist",
        help: "Give a playlist another name.",
        params: &[req("playlist", TRACK_ID, "playlist id"), req("name", ParamType::Text, "new name")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let name = a.text("name")?.trim().to_string();
            if name.is_empty() {
                return Err("a playlist needs a name".into());
            }
            db(s.library.lock().rename_playlist(a.int("playlist")?, &name))?;
            s.browser.dirty = true;
            ok()
        },
    },
    CommandSpec {
        id: "library.playlist.delete",
        label: "Delete playlist",
        help: "Delete a playlist (its tracks stay in the library).",
        params: &[req("playlist", TRACK_ID, "playlist id")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let id = a.int("playlist")?;
            db(s.library.lock().delete_playlist(id))?;
            if s.browser.query.playlist == Some(id) {
                s.browser.query.playlist = None;
            }
            s.browser.dirty = true;
            ok()
        },
    },
    CommandSpec {
        id: "library.playlist.add",
        label: "Add to playlist",
        help: "Add a library track to a playlist.",
        params: &[req("playlist", TRACK_ID, "playlist id"), req("track_id", TRACK_ID, "library track id")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let (pl, id) = (a.int("playlist")?, a.int("track_id")?);
            db(s.library.lock().add_to_playlist(pl, id))?;
            s.browser.dirty = true;
            let name = s.browser.playlists.iter().find(|p| p.id == pl).map(|p| p.name.clone());
            s.set_status(format!("Added to {}", name.unwrap_or_else(|| "the playlist".into())));
            ok()
        },
    },
    CommandSpec {
        id: "library.playlist.remove",
        label: "Remove from playlist",
        help: "Take a track out of a playlist.",
        params: &[req("playlist", TRACK_ID, "playlist id"), req("track_id", TRACK_ID, "library track id")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            db(s.library.lock().remove_from_playlist(a.int("playlist")?, a.int("track_id")?))?;
            s.browser.dirty = true;
            ok()
        },
    },
    CommandSpec {
        id: "library.rating.set",
        label: "Rate a track",
        help: "Set a track's star rating (0 clears it).",
        params: &[req("track_id", TRACK_ID, "library track id"), req("rating", ParamType::Int { min: 0, max: 5 }, "stars")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            db(s.library.lock().set_rating(a.int("track_id")?, a.int("rating")? as u8))?;
            s.browser.dirty = true;
            ok()
        },
    },
    CommandSpec {
        id: "library.root.remove",
        label: "Remove library folder",
        help: "Remove a folder from the library (its files stay on disk); `path` is the folder as library.state lists it.",
        params: &[req("path", ParamType::Text, "library folder")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            db(s.library.lock().remove_root(&std::path::PathBuf::from(a.text("path")?)))?;
            s.browser.dirty = true;
            ok()
        },
    },
    CommandSpec {
        id: "library.scan.cancel",
        label: "Cancel scan",
        help: "Stop the running library scan or analysis.",
        params: &[],
        effect: Effect::Changes,
        enabled: |s| if s.browser.scanner.is_some() { Ok(()) } else { Err("no scan is running".into()) },
        run: |s, _| {
            if let Some(sc) = &s.browser.scanner {
                sc.cancel();
            }
            ok()
        },
    },
    CommandSpec {
        id: "library.export",
        label: "Export playlist",
        help: "Write a playlist (`playlist`) or smart playlist (`smart`) to an M3U8 file.",
        params: &[
            opt("playlist", TRACK_ID, "playlist id"),
            opt("smart", TRACK_ID, "smart playlist id"),
            req("path", ParamType::Path, "file to write"),
        ],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let (name, rows) = match (a.opt_int("playlist"), a.opt_int("smart")) {
                (Some(id), None) => {
                    let name = s.browser.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone());
                    let q = TrackQuery {
                        playlist: Some(id),
                        sort: SortBy::Added,
                        limit: 1_000_000,
                        ..Default::default()
                    };
                    (name.ok_or("no such playlist")?, db(s.library.lock().query(&q))?)
                }
                (None, Some(id)) => {
                    let sp = s.browser.smart_lists.iter().find(|p| p.id == id).cloned();
                    let sp = sp.ok_or("no such smart playlist")?;
                    let rows = db(s.library.lock().evaluate(&sp))?;
                    (sp.name, rows)
                }
                _ => return Err("give exactly one of `playlist` and `smart`".into()),
            };
            let dest = s.access.write(&a.path("path")?)?;
            djcraft_library::import::write_m3u8(&name, &rows, &dest).map_err(|e| format!("export failed: {e}"))?;
            s.set_status(format!("Exported {} tracks to {}", rows.len(), dest.display()));
            Ok(json!({"tracks": rows.len(), "path": dest.display().to_string()}))
        },
    },
    CommandSpec {
        id: "library.smart.save",
        label: "Save smart playlist",
        help: "Create a smart playlist (leave `id` out) or change one. `definition` is {match_all, rules: [{field, op, value, value2}], sort, descending, limit}.",
        params: &[
            opt("id", TRACK_ID, "smart playlist id; leave out to create one"),
            req("name", ParamType::Text, "name"),
            req("definition", ParamType::Json, "the rules"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let name = a.text("name")?.trim().to_string();
            if name.is_empty() {
                return Err("a smart playlist needs a name".into());
            }
            let mut sp: SmartPlaylist = serde_json::from_value(a.json("definition")?.clone())
                .map_err(|e| format!("`definition` is not a smart playlist: {e}"))?;
            if sp.rules.len() > 64 {
                return Err("a smart playlist has at most 64 rules".into());
            }
            sp.name = name;
            let id = match a.opt_int("id") {
                Some(id) => {
                    sp.id = id;
                    db(s.library.lock().update_smart_playlist(&sp))?;
                    id
                }
                None => {
                    sp.id = 0;
                    db(s.library.lock().create_smart_playlist(&sp))?
                }
            };
            s.browser.smart_selected = Some(id);
            s.browser.query.playlist = None;
            s.browser.tab = SidebarTab::Playlists;
            s.browser.dirty = true;
            Ok(json!({"smart": id}))
        },
    },
    CommandSpec {
        id: "library.smart.delete",
        label: "Delete smart playlist",
        help: "Delete a smart playlist.",
        params: &[req("id", TRACK_ID, "smart playlist id")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let id = a.int("id")?;
            db(s.library.lock().delete_smart_playlist(id))?;
            if s.browser.smart_selected == Some(id) {
                s.browser.smart_selected = None;
            }
            s.browser.dirty = true;
            ok()
        },
    },
    // ------------------------------------------------------------------ queue order
    CommandSpec {
        id: "queue.move",
        label: "Move queue entry",
        help: "Move queue entry `from` to position `to` (1 = first; a number past the end puts it last).",
        params: &[
            req("from", ParamType::Int { min: 1, max: 1_000_000 }, "entry"),
            req("to", ParamType::Int { min: 1, max: 1_000_000 }, "new position"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            s.queue_move(a.index("from")?, a.index("to")?);
            ok()
        },
    },
    CommandSpec {
        id: "queue.insert",
        label: "Insert into queue",
        help: "Insert a library track at queue position `index` (1 = first; a number past the end appends).",
        params: &[
            req("index", ParamType::Int { min: 1, max: 1_000_000 }, "position"),
            req("track_id", TRACK_ID, "library track id"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let id = a.int("track_id")?;
            if s.library.lock().track(id).ok().flatten().is_none() {
                return Err(format!("no track with id {id}"));
            }
            s.queue_insert(a.index("index")?, id);
            s.refresh_queue();
            ok()
        },
    },
    // ------------------------------------------------------------------ stems cache, settings
    CommandSpec {
        id: "audio.restart",
        label: "Apply audio settings",
        help: "Open the audio device again with the current audio settings; the decks' tracks are loaded again.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.save_config();
            s.restart_audio();
            Ok(json!({"device": s.stream.as_ref().map(|st| st.device_name.clone()), "error": s.audio_error}))
        },
    },
    CommandSpec {
        id: "dvs.devices.refresh",
        label: "Rescan audio inputs",
        help: "Look for audio input devices (for timecode control) again.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            crate::dvs::refresh_devices(s);
            let names: Vec<&str> = s.dvs.devices.iter().map(|d| d.name.as_str()).collect();
            Ok(json!({"devices": names}))
        },
    },
    CommandSpec {
        id: "dvs.input.reopen",
        label: "Reconnect audio input",
        help: "Close and open the timecode audio input again.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |s, _| {
            s.save_config();
            crate::dvs::reopen_input(s);
            Ok(json!({"error": s.dvs.error}))
        },
    },
    CommandSpec {
        id: "stems.cache.clear",
        label: "Clear stem cache",
        help: "Delete the separated tracks kept on disk (they are separated again when needed).",
        params: &[],
        effect: Effect::Files,
        enabled: always,
        run: |s, _| {
            if !s.persist_config || s.access.is_confined() {
                return Err("this session does not use the stem cache folder".into());
            }
            crate::stems::cache(s).clear().map_err(|e| format!("could not clear the stem cache: {e}"))?;
            s.set_status("Stem cache cleared");
            ok()
        },
    },
    CommandSpec {
        id: "settings.get",
        label: "Read settings",
        help: "One setting by its dotted name in the settings file (`audio.sample_rate`), or all of them; the broadcast password is hidden.",
        params: &[opt("key", ParamType::Text, "setting name; leave out for all")],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| settings::get(s, a.opt_text("key")),
    },
    CommandSpec {
        id: "settings.set",
        label: "Change a setting",
        help: "Change one setting by its dotted name and save it (`audio.sample_rate`, `tempo_range`, `broadcast.host`, `dvs.decks.0.rpm45`, …). Theme, MIDI and plugin folders have their own commands.",
        params: &[
            req("key", ParamType::Text, "setting name"),
            req("value", ParamType::Json, "new value"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let value = settings::set(s, a.text("key")?, a.json("value")?)?;
            Ok(json!({"key": a.text("key")?, "value": value}))
        },
    },
];
