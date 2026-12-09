//! Per-stem effects in a session: which stems each FX slot of a deck processes and a filter on
//! every stem (see `docs/STEMS.md` and `djcraft_engine::stemfx` for how the engine does it).
//!
//! State lives in [`crate::stems::StemControls`] (routing and filters reset on track load like
//! mutes and solos). Everything is a `deck.stem.*` command ([`COMMANDS`]), so panels, MIDI and
//! automation do the same thing.

use crate::registry::{opt, req, CommandSpec, Effect, ParamSpec, ParamType};
use crate::Session;
use djcraft_engine::{Command, Stem, NUM_FX_SLOTS};
use djcraft_i18n::en;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

/// Routing bits meaning "the whole deck signal".
pub const ALL: u8 = 0b1111;

const DECK: ParamSpec = req("deck", ParamType::Deck, "the deck");
const SLOT: ParamSpec = req("slot", ParamType::Int { min: 1, max: NUM_FX_SLOTS as i64 }, "FX slot");
const STEM: ParamSpec =
    req("stem", ParamType::Choice(&crate::stems::STEM_IDS), "vocals, drums, bass or other");

/// Stem ids in a routing, in stem order (`["all"]` for the whole signal).
pub fn routing_ids(bits: u8) -> Vec<&'static str> {
    if bits & ALL == ALL || bits & ALL == 0 {
        return vec!["all"];
    }
    Stem::ALL.iter().filter(|s| bits & (1 << s.index()) != 0).map(|s| s.id()).collect()
}

/// Parse `all` or a comma/space separated list of stem ids into routing bits.
pub fn parse_routing(text: &str) -> Result<u8, String> {
    let mut bits = 0u8;
    for word in text.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        if word.eq_ignore_ascii_case("all") {
            return Ok(ALL);
        }
        let stem = Stem::parse(&word.to_ascii_lowercase()).ok_or_else(|| en!("unknown stem"))?;
        bits |= 1 << stem.index();
    }
    // An empty selection means the whole signal.
    Ok(if bits == 0 { ALL } else { bits })
}

impl Session {
    /// Route FX slot `slot` of a deck to the stems in `bits` (0 or all four = the whole signal).
    pub fn set_stem_fx_routing(&mut self, deck: usize, slot: usize, bits: u8) {
        let bits = if bits & ALL == 0 { ALL } else { bits & ALL };
        let Some(r) = self.decks.get_mut(deck).and_then(|d| d.stems.fx_routing.get_mut(slot)) else {
            return;
        };
        *r = bits;
        self.send(Command::SetStemFxRouting(deck, slot as u8, bits));
    }

    /// Filter knob on one stem (−1 low-pass … 0 off … +1 high-pass).
    pub fn set_stem_filter(&mut self, deck: usize, stem: Stem, pos: f32) {
        let Some(d) = self.decks.get_mut(deck) else {
            return;
        };
        let p = if pos.is_finite() { pos.clamp(-1.0, 1.0) } else { 0.0 };
        d.stems.filter[stem.index()] = p;
        self.send(Command::SetStemFilter(deck, stem, p));
    }

    /// Every slot back to "all" and the stem filters off.
    pub fn reset_stem_fx(&mut self, deck: usize) {
        let Some(d) = self.decks.get_mut(deck) else {
            return;
        };
        d.stems.reset_fx();
        self.send(Command::ResetStemFx(deck));
    }

    /// The deck is rendering its stems apart right now (a routing or stem filter is in effect).
    pub fn stem_fx_engaged(&self, deck: usize) -> bool {
        self.engine.shared().decks.get(deck).is_some_and(|d| d.stems.fx.engaged.load(Ordering::Relaxed))
    }
}

/// Send a deck's routing and filters to a (fresh) engine.
pub fn push_state(s: &Session, deck: usize) {
    let Some(c) = s.decks.get(deck).map(|d| d.stems.clone()) else {
        return;
    };
    for (slot, bits) in c.fx_routing.iter().enumerate() {
        s.send(Command::SetStemFxRouting(deck, slot as u8, *bits));
    }
    for stem in Stem::ALL {
        s.send(Command::SetStemFilter(deck, stem, c.filter[stem.index()]));
    }
}

/// Stem effect state for `stems::inspect`.
pub fn inspect(s: &Session, deck: usize) -> Value {
    let Some(d) = s.decks.get(deck) else {
        return Value::Null;
    };
    let available = s.stems_available(deck);
    let routed =
        d.stems.fx_routing.iter().any(|b| *b & ALL != ALL) || d.stems.filter.iter().any(|p| *p != 0.0);
    let routing: Vec<Value> = d
        .stems
        .fx_routing
        .iter()
        .enumerate()
        .map(|(i, b)| json!({"slot": i + 1, "stems": routing_ids(*b)}))
        .collect();
    let filter: serde_json::Map<String, Value> =
        Stem::ALL.iter().map(|st| (st.id().to_string(), json!(d.stems.filter[st.index()]))).collect();
    json!({
        "active": available && routed,
        "engaged": s.stem_fx_engaged(deck),
        "routing": routing,
        "filter": filter,
        "note": (routed && !available).then(|| en!(
            "Stem routing is inactive until the stems are ready; the effects process the whole deck signal."
        )),
    })
}

/// Mapping-file fields of a stem effect action.
pub fn action_fields(a: djcraft_midi::Action) -> (String, Option<usize>, Option<usize>, Option<f64>) {
    use djcraft_midi::Action;
    let d = |x: usize| Some(x + 1);
    match a {
        Action::StemFilter { deck, stem } => ("stem_filter".into(), d(deck), Some(stem + 1), None),
        Action::StemFxRoute { deck, slot, stem } => {
            let name = djcraft_midi::action::STEM_NAMES.get(stem).copied().unwrap_or("other");
            (format!("stem_fx_{name}"), d(deck), Some(slot + 1), None)
        }
        Action::StemFxReset { deck } => ("stem_fx_reset".into(), d(deck), None, None),
        _ => ("none".into(), None, None, None),
    }
}

fn stem_arg(a: &crate::registry::Args) -> Result<Stem, String> {
    Stem::parse(a.text("stem")?).ok_or_else(|| en!("unknown stem"))
}

fn routing_json(s: &Session, deck: usize) -> Value {
    json!({"deck": deck + 1, "stem_fx": inspect(s, deck)})
}

/// The per-stem effect commands.
pub static COMMANDS: &[CommandSpec<Session>] = &[
    CommandSpec {
        id: "deck.stem.fx.route",
        label: "Stem effect routing",
        help: "Choose which stems an FX slot of a deck processes: `stems` is `all` or a list such as \
               `vocals,drums`; or give one `stem` to add it to (`on` true) or take it out of (`on` \
               false) the slot's stems; without `on` it toggles, and from `all` it selects just that stem. The other stems pass the slot dry and \
               tails ring out. Without stems (separation off, not ready or failed) the slot processes \
               the whole deck signal. Routing resets when a track loads.",
        params: &[
            DECK,
            SLOT,
            opt("stems", ParamType::Text, "`all` or a list of stems, for example `vocals,drums`"),
            opt("stem", ParamType::Choice(&crate::stems::STEM_IDS), "one stem to add or remove"),
            opt("on", ParamType::Bool, "add (true) or remove (false) `stem`; leave out to toggle"),
        ],
        effect: Effect::Changes,
        enabled: |_| Ok(()),
        run: |s, a| {
            let d = a.deck("deck")?;
            let slot = a.index("slot")?;
            let current = *s
                .decks
                .get(d)
                .and_then(|k| k.stems.fx_routing.get(slot))
                .ok_or(en!("no such effect slot"))?;
            let bits = match (a.opt_text("stems"), a.opt_text("stem")) {
                (Some(list), _) => parse_routing(list)?,
                (None, Some(name)) => {
                    let stem = Stem::parse(name).ok_or_else(|| en!("unknown stem"))?;
                    let bit = 1u8 << stem.index();
                    match a.opt_bool("on") {
                        Some(true) => current | bit,
                        Some(false) => current & !bit,
                        // Toggle: from "all" a stem selects just itself, then stems add and drop.
                        None if current & ALL == ALL => bit,
                        None => current ^ bit,
                    }
                }
                (None, None) => return Err(en!("give `stems` or `stem`")),
            };
            s.set_stem_fx_routing(d, slot, bits);
            Ok(routing_json(s, d))
        },
    },
    CommandSpec {
        id: "deck.stem.filter",
        label: "Stem filter",
        help: "Filter knob on one stem of a deck (`value` -1 low-pass … 0 off … 1 high-pass, or move \
               it by `delta`). It acts on that stem only and fades in and out without clicks. \
               Needs the stems; resets when a track loads.",
        params: &[
            DECK,
            STEM,
            opt("value", ParamType::Number { min: -1.0, max: 1.0 }, "knob position -1 to 1"),
            opt("delta", ParamType::Number { min: -2.0, max: 2.0 }, "change of the knob"),
        ],
        effect: Effect::Changes,
        enabled: |_| Ok(()),
        run: |s, a| {
            let d = a.deck("deck")?;
            let stem = stem_arg(a)?;
            let current = s.decks.get(d).map(|k| k.stems.filter[stem.index()]).unwrap_or(0.0);
            let v = match (a.opt_number("value"), a.opt_number("delta")) {
                (Some(v), _) => v as f32,
                (None, Some(delta)) => current + delta as f32,
                (None, None) => return Err(en!("give `value` or `delta`")),
            };
            s.set_stem_filter(d, stem, v);
            Ok(routing_json(s, d))
        },
    },
    CommandSpec {
        id: "deck.stem.fx.reset",
        label: "Reset stem effects",
        help: "Send every FX slot of a deck back to the whole signal and switch the stem filters \
               off (mutes, solos and levels stay).",
        params: &[DECK],
        effect: Effect::Changes,
        enabled: |_| Ok(()),
        run: |s, a| {
            let d = a.deck("deck")?;
            s.reset_stem_fx(d);
            Ok(routing_json(s, d))
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_text_round_trips_and_empty_means_all() {
        assert_eq!(parse_routing("vocals, drums").map(routing_ids), Ok(vec!["vocals", "drums"]));
        assert_eq!(parse_routing("").map(routing_ids), Ok(vec!["all"]));
        assert_eq!(parse_routing("bass all"), Ok(ALL));
        assert!(parse_routing("kazoo").is_err());
        assert_eq!(routing_ids(0b0100), vec!["bass"]);
    }
}
