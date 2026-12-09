//! The theme file: TOML, partial files allowed, applied over a named built-in base theme.
//!
//! ```toml
//! schema = "djcraft-theme"   # optional, checked when present
//! schema_version = 1
//! name = "Night shift"
//! base = "dark"              # built-in theme the unspecified tokens come from
//! mode = "dark"              # "dark" or "light" egui base styling (default: the base's)
//!
//! [surface]
//! background = "#08090c"
//! [deck]
//! a = "#56b4e9"
//! ```
//!
//! Hostile input: the file is size-capped, group nesting is two levels and every value is
//! validated, so a broken file is an error message and never a panic.

use super::theme::{Kind, Tokens, TOKEN_TABLE};

/// Largest theme file that is read, in bytes.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Most entries a file may hold (the token table has fewer than 100).
const MAX_ENTRIES: usize = 512;
/// Longest theme name kept, in characters.
const MAX_NAME_CHARS: usize = 48;
pub const SCHEMA: &str = "djcraft-theme";
pub const SCHEMA_VERSION: i64 = 1;

/// A built-in theme.
pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    pub tokens: Tokens,
}

const CLUB: &str = include_str!("themes/club.toml");
const LIGHT: &str = include_str!("themes/light.toml");
const COLOUR_BLIND: &str = include_str!("themes/colour-blind.toml");

/// The built-in themes: the default dark look, a darker high-contrast club theme, a light theme
/// and a colour-blind-safe theme.
pub fn builtins() -> Vec<Builtin> {
    let mut out = vec![Builtin { id: "dark", name: "Dark", tokens: Tokens::dark() }];
    for (id, name, text) in [
        ("club", "Club (high contrast)", CLUB),
        ("light", "Light", LIGHT),
        ("colour-blind", "Colour-blind safe", COLOUR_BLIND),
    ] {
        match parse(text, |b| (b == "dark").then(Tokens::dark)) {
            Ok(doc) => out.push(Builtin { id, name, tokens: doc.tokens }),
            Err(e) => log::error!("built-in theme {id} is invalid: {e}"),
        }
    }
    out
}

/// Built-in theme by id.
pub fn builtin(id: &str) -> Option<Tokens> {
    builtins().into_iter().find(|b| b.id == id).map(|b| b.tokens)
}

/// A parsed theme file.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeDoc {
    pub name: String,
    pub base: String,
    pub tokens: Tokens,
    /// Non-fatal findings, such as unknown token names (the rest of the file still applies).
    pub warnings: Vec<String>,
}

/// Tokens that follow another token when a file sets the other but not them, so overriding
/// `status.good` also recolours the loop shading, the meter and the live badge.
const FOLLOWS: &[(&str, &str)] = &[
    ("deck.a", "accent.solid"),
    ("line.control_edge", "line.border"),
    ("text.strong", "text.normal"),
    ("knob.body", "surface.raised"),
    ("knob.track", "surface.raised"),
    ("knob.pointer", "text.strong"),
    ("focus.ring", "text.strong"),
    ("wave.slip_line", "wave.beat_line"),
    ("wave.loop", "status.good"),
    ("meter.low", "status.good"),
    ("meter.mid", "status.warn"),
    ("meter.high", "status.bad"),
    ("dvs.relative", "accent.solid"),
    ("dvs.absolute", "status.good"),
    ("dvs.through", "status.warn"),
    ("dvs.signal", "status.good"),
    ("dvs.lost", "status.bad"),
    ("broadcast.idle", "surface.raised"),
    ("broadcast.connecting", "status.warn"),
    ("broadcast.live", "status.good"),
    ("broadcast.error", "status.bad"),
    ("record.active", "status.bad"),
    ("automix.active", "status.good"),
];

/// The suite's size and type token names (`craft-design-sizes` in storytold/craft-libs, the
/// `base.` prefix left out) that a DjCraft theme file may use for the matching DjCraft token, so
/// numbers copied from a suite size set land in the right place.
pub const SUITE_ALIASES: &[(&str, &str)] = &[
    ("typography.caption.size", "type.small"),
    ("typography.body.size", "type.body"),
    ("typography.label.size", "type.button"),
    ("typography.heading.size", "type.heading"),
    ("typography.mono.size", "type.mono"),
    ("typography.title.size", "font.title"),
    ("typography.display.size", "font.display"),
    ("space.gap.inline", "space.item_x"),
    ("space.gap.row", "space.item_y"),
    ("space.pad.control", "space.button_x"),
    ("size.control.sm", "control.height"),
    ("radius.control", "radius.md"),
    ("radius.window", "radius.lg"),
];

/// Whether `prefix.` starts a suite alias (a three-level name such as `typography.body.size`).
fn alias_group(prefix: &str) -> bool {
    SUITE_ALIASES.iter().any(|(a, _)| a.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.')))
}

/// Parses a theme file. `base_of` returns the tokens of a built-in theme by id.
pub fn parse(text: &str, base_of: impl Fn(&str) -> Option<Tokens>) -> Result<ThemeDoc, String> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("file is larger than {} KiB", MAX_FILE_BYTES / 1024));
    }
    let table: toml::Table =
        toml::from_str(text).map_err(|e| format!("not valid TOML: {}", first_line(&e.to_string())))?;

    if let Some(s) = table.get("schema") {
        if s.as_str() != Some(SCHEMA) {
            return Err(format!("`schema` must be \"{SCHEMA}\""));
        }
    }
    if let Some(v) = table.get("schema_version") {
        match v.as_integer() {
            Some(n) if n == SCHEMA_VERSION => {}
            Some(n) if n > SCHEMA_VERSION => {
                return Err(format!("theme file version {n} is newer than this DjCraft supports"))
            }
            _ => return Err("`schema_version` must be 1".into()),
        }
    }
    let base_id = match table.get("base") {
        None => "dark".to_string(),
        Some(v) => v.as_str().ok_or("`base` must be a string")?.to_string(),
    };
    let mut tokens = base_of(&base_id).ok_or_else(|| format!("unknown base theme `{}`", clip(&base_id)))?;
    let name = match table.get("name") {
        None => String::new(),
        Some(v) => v
            .as_str()
            .ok_or("`name` must be a string")?
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME_CHARS)
            .collect(),
    };
    let mode = match table.get("mode") {
        None => None,
        Some(v) => match v.as_str() {
            Some("dark") => Some(true),
            Some("light") => Some(false),
            _ => return Err("`mode` must be \"dark\" or \"light\"".into()),
        },
    };

    // Flatten `[group] key = value` to `group.key`.
    let mut entries: Vec<(String, &toml::Value)> = Vec::new();
    for (group, v) in &table {
        if matches!(group.as_str(), "schema" | "schema_version" | "base" | "name" | "mode") {
            continue;
        }
        let toml::Value::Table(inner) = v else {
            return Err(format!(
                "`{}` is not a token group; tokens go under tables like [surface]",
                clip(group)
            ));
        };
        for (key, value) in inner {
            if let toml::Value::Table(deeper) = value {
                // Only the suite's three-level names nest a second level.
                let prefix = format!("{group}.{key}");
                if !alias_group(&prefix) {
                    return Err(format!("`{}.{}`: token groups nest one level only", clip(group), clip(key)));
                }
                for (leaf, v) in deeper {
                    if v.is_table() {
                        return Err(format!("`{}.{}`: too deep", clip(&prefix), clip(leaf)));
                    }
                    entries.push((format!("{prefix}.{leaf}"), v));
                }
            } else {
                entries.push((format!("{group}.{key}"), value));
            }
            if entries.len() > MAX_ENTRIES {
                return Err("too many entries".into());
            }
        }
    }

    let mut warnings = Vec::new();
    let mut set: Vec<&str> = Vec::new();
    for (name, value) in &entries {
        let name = SUITE_ALIASES.iter().find(|(a, _)| a == name).map_or(name.as_str(), |(_, ours)| ours);
        match TOKEN_TABLE.iter().find(|t| t.name == name) {
            None => warnings.push(format!("ignored unknown token `{}`", clip(name))),
            Some(info) => {
                tokens.set(info.name, value)?;
                set.push(info.name);
            }
        }
    }
    for (token, source) in FOLLOWS {
        if !set.contains(token) && set.contains(source) {
            if let Some(v) = tokens.get(source) {
                tokens.set(token, &v)?;
                set.push(token);
            }
        }
    }
    if let Some(dark) = mode {
        tokens.dark = dark;
    }
    tokens.check_consistency()?;
    Ok(ThemeDoc { name, base: base_id, tokens, warnings })
}

/// The whole theme as a file, every token with its description as a comment.
pub fn to_toml(name: &str, tokens: &Tokens) -> String {
    let mut out = String::new();
    out.push_str("# DjCraft theme. Keep only the tokens you change: the rest come from `base`.\n");
    out.push_str(&format!("schema = \"{SCHEMA}\"\nschema_version = {SCHEMA_VERSION}\n"));
    let name: String =
        name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').take(MAX_NAME_CHARS).collect();
    out.push_str(&format!("name = \"{name}\"\nbase = \"dark\"\n"));
    out.push_str(&format!("mode = \"{}\"\n", if tokens.dark { "dark" } else { "light" }));
    // One table per group, in the order groups first appear (a group's tokens are not all next
    // to each other in the table, and TOML allows a table once).
    let mut groups: Vec<&str> = Vec::new();
    for info in TOKEN_TABLE {
        if let Some((g, _)) = info.name.split_once('.') {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
    }
    for g in groups {
        out.push_str(&format!("\n[{g}]\n"));
        for info in TOKEN_TABLE.iter().filter(|i| i.name.split_once('.').is_some_and(|(x, _)| x == g)) {
            let Some((_, key)) = info.name.split_once('.') else { continue };
            let Some(value) = tokens.get(info.name) else { continue };
            let range = match info.kind {
                Kind::Colour | Kind::Family => String::new(),
                _ => format!(", {}-{}", info.range.0, info.range.1),
            };
            out.push_str(&format!("# {} (default {}{range})\n", info.doc, info.default));
            let text = match value {
                toml::Value::String(s) => format!("\"{s}\""),
                toml::Value::Float(f) => format!("{f:?}"),
                other => other.to_string(),
            };
            out.push_str(&format!("{key} = {text}\n"));
        }
    }
    out
}

fn first_line(s: &str) -> String {
    clip(s.lines().find(|l| !l.trim().is_empty()).unwrap_or(""))
}

fn clip(s: &str) -> String {
    s.chars().take(60).filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::parse_hex;

    fn dark_base(id: &str) -> Option<Tokens> {
        (id == "dark").then(Tokens::dark)
    }

    #[test]
    fn full_export_round_trips() {
        let mut t = Tokens::dark();
        t.accent = parse_hex("#123456").unwrap_or_default();
        t.radius_md = 9;
        t.font_title = 17.5;
        t.dark = false;
        let text = to_toml("Mine", &t);
        let doc = parse(&text, dark_base).expect("exported file parses");
        assert_eq!(doc.tokens, t);
        assert_eq!(doc.name, "Mine");
        assert!(doc.warnings.is_empty());
    }

    #[test]
    fn partial_file_overrides_only_what_it_names() {
        let doc = parse("name = \"x\"\n[surface]\nbackground = \"#000000\"\n", dark_base).expect("parses");
        let base = Tokens::dark();
        assert_ne!(doc.tokens.bg, base.bg);
        let mut expected = base.clone();
        expected.bg = parse_hex("#000000").unwrap_or_default();
        assert_eq!(doc.tokens, expected);
    }

    #[test]
    fn dotted_keys_and_numbers_parse() {
        let doc = parse("deck.b = \"#abc\"\nradius.md = 7\nfont.title = 20\n", dark_base).expect("parses");
        assert_eq!(doc.tokens.deck_b, parse_hex("#aabbcc").unwrap_or_default());
        assert_eq!(doc.tokens.radius_md, 7);
        assert_eq!(doc.tokens.font_title, 20.0);
    }

    #[test]
    fn overriding_a_status_colour_moves_the_tokens_that_follow_it() {
        let doc = parse("[status]\ngood = \"#00ff00\"\n", dark_base).expect("parses");
        assert_eq!(doc.tokens.meter_low, doc.tokens.good);
        assert_eq!(doc.tokens.broadcast_live, doc.tokens.good);
        // An explicit value wins over following.
        let doc =
            parse("[status]\ngood = \"#00ff00\"\n[meter]\nlow = \"#ff00ff\"\n", dark_base).expect("parses");
        assert_ne!(doc.tokens.meter_low, doc.tokens.good);
    }

    #[test]
    fn malformed_files_are_errors_not_panics() {
        let bad = [
            "this is not toml",
            "[surface]\nbackground = 5\n",
            "[surface]\nbackground = \"red\"\n",
            "[surface]\nbackground = \"#11223380\"\n",
            "[radius]\nmd = 999\n",
            "[radius]\nmd = -1\n",
            "[font]\ntitle = 1000.0\n",
            "[font]\ntitle = nan\n",
            "[font]\ntitle = \"big\"\n",
            "base = \"nope\"\n",
            "base = 3\n",
            "mode = \"purple\"\n",
            "schema = \"other\"\n",
            "schema_version = 2\n",
            "schema_version = \"x\"\n",
            "top = \"level\"\n",
            "[a.b.c]\nx = 1\n",
            "[surface.deep]\nx = 1\n",
        ];
        for text in bad {
            assert!(parse(text, dark_base).is_err(), "should be rejected: {text:?}");
        }
    }

    #[test]
    fn size_and_type_tokens_parse_and_round_trip() {
        let doc = parse(
            "[size]\npad_w = 52\njog_max = 260.5\n[type]\nbody = 14.0\nfamily_ui = \"monospace\"\n",
            dark_base,
        )
        .expect("parses");
        let base = Tokens::dark();
        assert!(doc.tokens.pad_w > base.pad_w && doc.tokens.jog_max > base.jog_max);
        assert!(doc.tokens.type_body > base.type_body);
        assert_eq!(doc.tokens.family_ui, egui::FontFamily::Monospace);
        let again = parse(&to_toml("x", &doc.tokens), dark_base).expect("the export parses");
        assert_eq!(again.tokens, doc.tokens);
    }

    #[test]
    fn suite_size_names_land_on_the_matching_tokens() {
        let doc = parse(
            "[typography.body]\nsize = 15\n[space.gap]\ninline = 9\n[radius]\ncontrol = 7\n",
            dark_base,
        )
        .expect("parses");
        assert!(doc.warnings.is_empty(), "{:?}", doc.warnings);
        assert_eq!(doc.tokens.type_body, 15.0);
        assert_eq!(doc.tokens.space_item_x, 9.0);
        assert_eq!(doc.tokens.radius_md, 7);
    }

    /// Absurd sizes are refused with a message (the window then keeps the previous theme), never
    /// applied and never a panic.
    #[test]
    fn hostile_sizes_are_refused() {
        let bad = [
            "[size]\njog_max = 1e9\n",
            "[size]\njog_max = -5\n",
            "[size]\nwave_share = nan\n",
            "[size]\nwave_share = inf\n",
            "[size]\nmixer_2 = 0\n",
            "[size]\njog_min = 300\njog_max = 100\n",
            "[size]\nwave_min = 300\nwave_max = 100\n",
            "[size]\nlibrary_min = 500\nlibrary_h = 200\n",
            "[type]\nbody = 0.001\n",
            "[type]\nheading = 9999\n",
            "[type]\nfamily_ui = \"Comic\"\n",
            "[type]\nfamily_mono = 3\n",
            "[typography.body]\nsize = 999\n",
            "[typography.nope]\nsize = 1\n",
            "[typography.body.deeper]\nsize = 1\n",
        ];
        for text in bad {
            assert!(parse(text, dark_base).is_err(), "should be refused: {text:?}");
        }
    }

    #[test]
    fn unknown_tokens_warn_but_apply_the_rest() {
        let doc =
            parse("[surface]\nbackground = \"#010101\"\nglitter = \"#ffffff\"\n", dark_base).expect("parses");
        assert_eq!(doc.warnings.len(), 1);
        assert_eq!(doc.tokens.bg, parse_hex("#010101").unwrap_or_default());
    }

    #[test]
    fn enormous_and_deeply_nested_input_is_refused_quickly() {
        let big = "#".repeat(MAX_FILE_BYTES as usize + 1);
        assert!(parse(&big, dark_base).is_err());
        let nested = format!("{}1{}", "[".repeat(20_000), "]".repeat(20_000));
        assert!(parse(&nested, dark_base).is_err());
        let many: String = (0..2000).map(|i| format!("k{i} = 1\n")).collect::<String>();
        assert!(parse(&format!("[g]\n{many}"), dark_base).is_err());
        let long_name = format!("name = \"{}\"\n", "é".repeat(10_000));
        let doc = parse(&long_name, dark_base).expect("long names are truncated");
        assert!(doc.name.chars().count() <= MAX_NAME_CHARS);
    }

    #[test]
    fn builtin_themes_exist_and_differ_from_the_default() {
        let all = builtins();
        let ids: Vec<_> = all.iter().map(|b| b.id).collect();
        assert_eq!(ids, ["dark", "club", "light", "colour-blind"]);
        for b in &all[1..] {
            assert_ne!(b.tokens, Tokens::dark(), "{} should differ from dark", b.id);
        }
        assert!(!all[2].tokens.dark, "the light theme uses light base styling");
    }

    /// `docs/THEMES.md` lists every token with its default, so the page cannot drift.
    #[test]
    fn docs_list_every_token() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/THEMES.md");
        let Ok(text) = std::fs::read_to_string(&path) else { panic!("docs/THEMES.md is missing") };
        for info in TOKEN_TABLE {
            let row = format!("| `{}` |", info.name);
            let line = text.lines().find(|l| l.starts_with(&row));
            assert!(
                line.is_some_and(|l| l.contains(&format!("`{}`", info.default))),
                "docs/THEMES.md: row for {} missing or stale",
                info.name
            );
        }
    }
}
