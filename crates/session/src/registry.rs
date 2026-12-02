//! The command registry machinery: command and parameter descriptions, parameter checking and
//! dispatch.
//!
//! A command has a stable id (`deck.play`), a label, a description of its parameters (name,
//! type, range, whether required), an `enabled` check and a `run` function. [`execute`] checks
//! the parameters against the description before `run` sees them, so a missing, wrong-typed,
//! out-of-range or unknown parameter is an error, never a panic. The registry is generic over the
//! context it runs on: the session's commands run on a [`crate::Session`], the desktop app adds a
//! few window commands that run on the app.

use djcraft_engine::NUM_DECKS;
use djcraft_i18n::en;
use serde_json::{json, Map, Value};
use std::fmt;
use std::path::PathBuf;

/// Longest string parameter accepted (bytes).
pub const MAX_STRING: usize = 4096;
/// Longest JSON parameter accepted (bytes of its text form).
pub const MAX_JSON: usize = 65_536;

/// What a command does, for clients that decide what to approve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Only reads state.
    Query,
    /// Changes the session (decks, mixer, library selection, …).
    Changes,
    /// Reads or writes files named by its parameters, or changes the library database.
    Files,
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Effect::Query => "query",
            Effect::Changes => "changes",
            Effect::Files => "files",
        }
    }
}

/// Type and range of a parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamType {
    /// A deck: 1–4 or a letter `"A"`–`"D"`.
    Deck,
    /// A deck (as [`ParamType::Deck`]) or `"master"`.
    FxTarget,
    /// An integer in `min..=max`.
    Int {
        min: i64,
        max: i64,
    },
    /// A number in `min..=max`.
    Number {
        min: f64,
        max: f64,
    },
    Bool,
    /// Text of at most [`MAX_STRING`] bytes.
    Text,
    /// One of these words.
    Choice(&'static [&'static str]),
    /// A file or folder path (checked against the session's file access when used).
    Path,
    /// Any JSON value of at most [`MAX_JSON`] bytes, which the command checks itself (settings
    /// values, a smart playlist definition).
    Json,
}

impl ParamType {
    /// Short human description (`integer 1–8`, `number -1–1`, …).
    pub fn describe(&self) -> String {
        match self {
            ParamType::Deck => {
                en!("deck 1–{count} or A–{last}", count = NUM_DECKS, last = crate::deck_letter(NUM_DECKS - 1))
            }
            ParamType::FxTarget => en!(
                "deck 1–{count}, A–{last}, or \"master\"",
                count = NUM_DECKS,
                last = crate::deck_letter(NUM_DECKS - 1)
            ),
            ParamType::Int { min, max } => en!("integer {min}–{max}", min = min, max = max),
            ParamType::Number { min, max } => en!("number {min}–{max}", min = min, max = max),
            ParamType::Bool => en!("boolean"),
            ParamType::Text => en!("text"),
            ParamType::Choice(c) => en!("one of {choices}", choices = c.join(", ")),
            ParamType::Path => en!("path"),
            ParamType::Json => en!("JSON value"),
        }
    }

    /// JSON schema of a value of this type.
    pub fn schema(&self, doc: &str) -> Value {
        let desc = format!("{doc} ({})", self.describe());
        match self {
            ParamType::Deck | ParamType::FxTarget => json!({
                "anyOf": [{"type": "integer"}, {"type": "string"}],
                "description": desc,
            }),
            ParamType::Int { min, max } => {
                json!({"type": "integer", "minimum": min, "maximum": max, "description": desc})
            }
            ParamType::Number { min, max } => {
                json!({"type": "number", "minimum": min, "maximum": max, "description": desc})
            }
            ParamType::Bool => json!({"type": "boolean", "description": desc}),
            ParamType::Text | ParamType::Path => json!({"type": "string", "description": desc}),
            ParamType::Choice(c) => json!({"type": "string", "enum": c, "description": desc}),
            ParamType::Json => json!({"description": desc}),
        }
    }
}

/// One parameter of a command.
#[derive(Debug, Clone, Copy)]
pub struct ParamSpec {
    pub name: &'static str,
    pub ty: ParamType,
    pub required: bool,
    pub doc: &'static str,
}

/// A required parameter.
pub const fn req(name: &'static str, ty: ParamType, doc: &'static str) -> ParamSpec {
    ParamSpec { name, ty, required: true, doc }
}

/// An optional parameter.
pub const fn opt(name: &'static str, ty: ParamType, doc: &'static str) -> ParamSpec {
    ParamSpec { name, ty, required: false, doc }
}

/// A registered command running on a context `C`.
pub struct CommandSpec<C: 'static> {
    /// Stable id, `group.name` (`deck.play`).
    pub id: &'static str,
    /// Short label for menus and listings.
    pub label: &'static str,
    /// One sentence on what it does.
    pub help: &'static str,
    pub params: &'static [ParamSpec],
    pub effect: Effect,
    /// `Ok` when the command can run now, otherwise why not.
    pub enabled: fn(&C) -> Result<(), String>,
    pub run: fn(&mut C, &Args) -> Result<Value, String>,
}

/// Always enabled.
pub fn always<C>(_: &C) -> Result<(), String> {
    Ok(())
}

impl<C> CommandSpec<C> {
    /// Description for listings: id, label, help, effect, params, enabled and why not.
    pub fn describe(&self, ctx: &C) -> Value {
        let enabled = (self.enabled)(ctx);
        let params: Vec<Value> = self
            .params
            .iter()
            .map(|p| json!({"name": p.name, "type": p.ty.describe(), "required": p.required, "doc": p.doc}))
            .collect();
        json!({
            "id": self.id,
            "label": self.label,
            "help": self.help,
            "effect": self.effect.name(),
            "params": params,
            "enabled": enabled.is_ok(),
            "disabled_reason": enabled.err(),
        })
    }

    /// JSON schema (an object) of the parameters.
    pub fn schema(&self) -> Value {
        let mut props = Map::new();
        for p in self.params {
            props.insert(p.name.to_string(), p.ty.schema(p.doc));
        }
        let required: Vec<&str> = self.params.iter().filter(|p| p.required).map(|p| p.name).collect();
        let mut o = json!({"type": "object", "properties": props, "additionalProperties": false});
        if !required.is_empty() {
            o["required"] = json!(required);
        }
        o
    }
}

/// Why a command did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// No command has this id.
    Unknown(String),
    /// The parameters do not match the command's description.
    BadParams { id: String, message: String },
    /// The command cannot run now.
    Disabled { id: String, reason: String },
    /// It ran and failed.
    Failed { id: String, message: String },
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Unknown(id) => f.write_str(&en!("unknown command `{id}`", id = id)),
            CommandError::BadParams { id, message } => {
                f.write_str(&en!("bad parameters for `{id}`: {message}", id = id, message = message))
            }
            CommandError::Disabled { id, reason } => {
                f.write_str(&en!("`{id}` is not available now: {reason}", id = id, reason = reason))
            }
            CommandError::Failed { id, message } => {
                f.write_str(&en!("`{id}` failed: {message}", id = id, message = message))
            }
        }
    }
}

impl std::error::Error for CommandError {}

/// Checked parameters of one call.
#[derive(Debug, Clone, Default)]
pub struct Args {
    values: Map<String, Value>,
}

/// A deck index (0-based) or the master bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Deck(usize),
    Master,
}

fn parse_deck(v: &Value) -> Option<usize> {
    match v {
        Value::Number(n) => {
            let i = n.as_i64()?;
            (1..=NUM_DECKS as i64).contains(&i).then(|| (i - 1) as usize)
        }
        Value::String(s) => {
            let mut chars = s.trim().chars();
            let c = chars.next()?.to_ascii_uppercase();
            if chars.next().is_some() {
                return None;
            }
            let i = (c as u32).checked_sub('A' as u32)? as usize;
            (i < NUM_DECKS).then_some(i)
        }
        _ => None,
    }
}

fn check_value(p: &ParamSpec, v: &Value) -> Result<(), String> {
    let name = p.name;
    let bad = || en!("`{name}` must be {kind}", name = name, kind = p.ty.describe());
    match p.ty {
        ParamType::Deck => parse_deck(v).map(|_| ()).ok_or_else(bad),
        ParamType::FxTarget => {
            if v.as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("master")) || parse_deck(v).is_some()
            {
                Ok(())
            } else {
                Err(bad())
            }
        }
        ParamType::Int { min, max } => match v.as_i64() {
            Some(i) if (min..=max).contains(&i) => Ok(()),
            _ => Err(bad()),
        },
        ParamType::Number { min, max } => match v.as_f64() {
            Some(x) if x.is_finite() && x >= min && x <= max => Ok(()),
            _ => Err(bad()),
        },
        ParamType::Bool => v.is_boolean().then_some(()).ok_or_else(bad),
        ParamType::Text => match v.as_str() {
            Some(s) if s.len() <= MAX_STRING => Ok(()),
            _ => Err(en!(
                "`{name}` must be text of at most {MAX_STRING} bytes",
                name = name,
                MAX_STRING = MAX_STRING
            )),
        },
        ParamType::Path => match v.as_str() {
            Some(s) if !s.is_empty() && s.len() <= MAX_STRING && !s.contains('\0') => Ok(()),
            _ => Err(en!(
                "`{name}` must be a non-empty path of at most {MAX_STRING} bytes",
                name = name,
                MAX_STRING = MAX_STRING
            )),
        },
        ParamType::Choice(c) => match v.as_str() {
            Some(s) if c.contains(&s) => Ok(()),
            _ => Err(bad()),
        },
        ParamType::Json => {
            if json_size(v) <= MAX_JSON {
                Ok(())
            } else {
                Err(en!(
                    "`{name}` must be at most {MAX_JSON} bytes of JSON",
                    name = name,
                    MAX_JSON = MAX_JSON
                ))
            }
        }
    }
}

/// Rough size of a JSON value's text form, without allocating it (stops counting early).
fn json_size(v: &Value) -> usize {
    match v {
        Value::Null | Value::Bool(_) => 5,
        Value::Number(_) => 24,
        Value::String(s) => s.len() + 2,
        Value::Array(a) => {
            let mut n = 2;
            for x in a {
                n += json_size(x) + 1;
                if n > MAX_JSON {
                    break;
                }
            }
            n
        }
        Value::Object(o) => {
            let mut n = 2;
            for (k, x) in o {
                n += k.len() + 3 + json_size(x);
                if n > MAX_JSON {
                    break;
                }
            }
            n
        }
    }
}

impl Args {
    /// Check `params` (an object, or null for none) against `specs`.
    pub fn check(specs: &[ParamSpec], params: &Value) -> Result<Args, String> {
        let values = match params {
            Value::Null => Map::new(),
            Value::Object(o) => o.clone(),
            _ => return Err(en!("parameters must be a JSON object")),
        };
        for (k, v) in &values {
            let Some(p) = specs.iter().find(|p| p.name == k) else {
                let k: String = k.chars().take(64).collect();
                let known: Vec<&str> = specs.iter().map(|p| p.name).collect();
                let known = if known.is_empty() { "none".to_string() } else { known.join(", ") };
                return Err(en!(
                    "unknown parameter `{name}`; its parameters are: {known}",
                    name = k,
                    known = known
                ));
            };
            if !v.is_null() {
                check_value(p, v)?;
            }
        }
        for p in specs.iter().filter(|p| p.required) {
            if values.get(p.name).is_none_or(Value::is_null) {
                return Err(en!(
                    "missing required parameter `{name}` ({describe})",
                    name = p.name,
                    describe = p.ty.describe()
                ));
            }
        }
        Ok(Args { values: values.into_iter().filter(|(_, v)| !v.is_null()).collect() })
    }

    fn get(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }

    fn missing(name: &str) -> String {
        en!("missing parameter `{name}`", name = name)
    }

    /// Whether a parameter was given.
    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// A deck parameter, 0-based.
    pub fn deck(&self, name: &str) -> Result<usize, String> {
        self.get(name).and_then(parse_deck).ok_or_else(|| Self::missing(name))
    }

    pub fn opt_deck(&self, name: &str) -> Option<usize> {
        self.get(name).and_then(parse_deck)
    }

    pub fn target(&self, name: &str) -> Result<Target, String> {
        let v = self.get(name).ok_or_else(|| Self::missing(name))?;
        if v.as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("master")) {
            return Ok(Target::Master);
        }
        parse_deck(v).map(Target::Deck).ok_or_else(|| Self::missing(name))
    }

    pub fn int(&self, name: &str) -> Result<i64, String> {
        self.get(name).and_then(Value::as_i64).ok_or_else(|| Self::missing(name))
    }

    pub fn opt_int(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(Value::as_i64)
    }

    /// A 1-based index parameter as a 0-based index.
    pub fn index(&self, name: &str) -> Result<usize, String> {
        let i = self.int(name)?;
        usize::try_from(i - 1).map_err(|_| en!("`{name}` must be 1 or more", name = name))
    }

    pub fn number(&self, name: &str) -> Result<f64, String> {
        self.get(name).and_then(Value::as_f64).ok_or_else(|| Self::missing(name))
    }

    pub fn opt_number(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(Value::as_f64)
    }

    pub fn opt_bool(&self, name: &str) -> Option<bool> {
        self.get(name).and_then(Value::as_bool)
    }

    pub fn bool_or(&self, name: &str, default: bool) -> bool {
        self.opt_bool(name).unwrap_or(default)
    }

    pub fn text(&self, name: &str) -> Result<&str, String> {
        self.get(name).and_then(Value::as_str).ok_or_else(|| Self::missing(name))
    }

    pub fn opt_text(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Value::as_str)
    }

    pub fn path(&self, name: &str) -> Result<PathBuf, String> {
        self.text(name).map(PathBuf::from)
    }

    pub fn opt_path(&self, name: &str) -> Option<PathBuf> {
        self.opt_text(name).map(PathBuf::from)
    }

    /// A parameter of any JSON type ([`ParamType::Json`]).
    pub fn json(&self, name: &str) -> Result<&Value, String> {
        self.get(name).ok_or_else(|| Self::missing(name))
    }

    pub fn opt_json(&self, name: &str) -> Option<&Value> {
        self.get(name)
    }
}

/// Find a command by id.
pub fn find<'a, C>(specs: &'a [CommandSpec<C>], id: &str) -> Option<&'a CommandSpec<C>> {
    specs.iter().find(|c| c.id == id)
}

/// Check the parameters, check `enabled`, then run command `id` on `ctx`.
pub fn execute<C>(
    specs: &[CommandSpec<C>],
    ctx: &mut C,
    id: &str,
    params: &Value,
) -> Result<Value, CommandError> {
    let spec = find(specs, id).ok_or_else(|| CommandError::Unknown(id.chars().take(128).collect()))?;
    execute_spec(spec, ctx, params)
}

/// Check the parameters, check `enabled`, then run one command.
pub fn execute_spec<C>(spec: &CommandSpec<C>, ctx: &mut C, params: &Value) -> Result<Value, CommandError> {
    let args = Args::check(spec.params, params)
        .map_err(|message| CommandError::BadParams { id: spec.id.into(), message })?;
    (spec.enabled)(ctx).map_err(|reason| CommandError::Disabled { id: spec.id.into(), reason })?;
    (spec.run)(ctx, &args).map_err(|message| CommandError::Failed { id: spec.id.into(), message })
}

/// The commands as a Markdown table (id, what it does, parameters, effect), for
/// `docs/automation.md`; a test keeps the document equal to the registry.
pub fn markdown_table<'a, C: 'static>(specs: impl Iterator<Item = &'a CommandSpec<C>>) -> String {
    let mut out = String::from("| Id | What it does | Parameters | Effect |\n|---|---|---|---|\n");
    for c in specs {
        let params: Vec<String> = c
            .params
            .iter()
            .map(|p| {
                let one = format!("`{}` {}", p.name, p.ty.describe());
                if p.required {
                    one
                } else {
                    format!("[{one}]")
                }
            })
            .collect();
        let params = if params.is_empty() { "—".to_string() } else { params.join("; ") };
        out.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            c.id,
            c.help.replace('|', "\\|"),
            params.replace('|', "\\|"),
            c.effect.name()
        ));
    }
    out
}

/// `doc` with the text between `<!-- {name}:begin -->` and `<!-- {name}:end -->` replaced by
/// `body`; `None` when the document has no such pair of markers.
pub fn replace_block(doc: &str, name: &str, body: &str) -> Option<String> {
    let begin = format!("<!-- {name}:begin -->");
    let end = format!("<!-- {name}:end -->");
    let from = doc.find(&begin)? + begin.len();
    let to = from + doc.get(from..)?.find(&end)?;
    Some(format!("{}\n\n{}\n{}", &doc[..from], body.trim_end(), &doc[to..]))
}

/// Parse a command line `id {json}` (or `id` alone, or `id={json}`) into the id and params.
pub fn parse_invocation(text: &str) -> Result<(String, Value), String> {
    let text = text.trim();
    let split = text.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(text.len());
    let (id, rest) = text.split_at(split);
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
    if id.is_empty() {
        return Err(en!("empty command"));
    }
    let params = if rest.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(rest).map_err(|e| en!("`{id}`: parameters are not JSON: {e}", id = id, e = e))?
    };
    Ok((id.to_string(), params))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: &[ParamSpec] = &[
        req("deck", ParamType::Deck, "deck"),
        opt("value", ParamType::Number { min: 0.0, max: 1.0 }, "value"),
        opt("band", ParamType::Choice(&["low", "mid", "high"]), "band"),
    ];

    #[test]
    fn decks_accept_numbers_and_letters_only_in_range() {
        for ok in [json!(1), json!(4), json!("a"), json!("D"), json!(" b ")] {
            assert!(Args::check(SPECS, &json!({"deck": ok})).is_ok(), "{ok}");
        }
        for bad in
            [json!(0), json!(5), json!(-1), json!("E"), json!("AB"), json!(1.5), json!(true), json!([1])]
        {
            assert!(Args::check(SPECS, &json!({"deck": bad})).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_ranges_choices_unknowns_and_required() {
        assert!(Args::check(SPECS, &json!({"deck": 1, "value": 1.5})).is_err());
        assert!(Args::check(SPECS, &json!({"deck": 1, "band": "sub"})).is_err());
        assert!(Args::check(SPECS, &json!({"deck": 1, "nope": 1})).is_err());
        assert!(Args::check(SPECS, &json!({"value": 0.5})).is_err());
        assert!(Args::check(SPECS, &json!([1])).is_err());
        // Null means "not given".
        let a = Args::check(SPECS, &json!({"deck": 2, "value": null})).unwrap();
        assert_eq!(a.deck("deck"), Ok(1));
        assert!(!a.has("value"));
    }

    #[test]
    fn invocations_parse_with_or_without_params() {
        assert_eq!(parse_invocation("deck.play").unwrap(), ("deck.play".into(), Value::Null));
        assert_eq!(parse_invocation(r#"deck.play {"deck":2}"#).unwrap().1, json!({"deck": 2}));
        assert_eq!(parse_invocation(r#"deck.play={"deck":"B"}"#).unwrap().1, json!({"deck": "B"}));
        assert!(parse_invocation("deck.play {oops").is_err());
        assert!(parse_invocation("  ").is_err());
    }
}
