//! The interface language as a setting and as commands (AGENTS.md rule 16).
//!
//! `language` in the settings file is `auto` (follow the system language) or a language code of
//! [`djcraft_i18n::languages`]. `language.set` changes it and takes effect at once: the next text
//! drawn or printed is in the new language. `language.list` says which languages this build
//! offers (English alone when it was built without the craft-i18n catalogs).
//!
//! Only text for people changes language: command ids, results, settings keys and log lines stay
//! as they are, and session messages stay English where they are made ([`djcraft_i18n::en!`]).

use crate::registry::{always, req, CommandSpec, Effect, ParamType};
use crate::Session;
use djcraft_i18n::en;
use serde_json::{json, Value};

/// Use the language setting; one that is no longer offered (a build without its catalog) falls
/// back to the system language.
pub fn apply(setting: &str) {
    if let Err(e) = djcraft_i18n::set_language(setting) {
        log::warn!("language setting: {e}; following the system language");
        djcraft_i18n::set_language(djcraft_i18n::AUTO).ok();
    }
}

/// The language state, for `language.list` and `language.set`.
pub fn state(s: &Session) -> Value {
    let languages: Vec<Value> = djcraft_i18n::languages()
        .into_iter()
        .map(|(code, name)| json!({"code": code, "name": name}))
        .collect();
    json!({
        "setting": s.config.language,
        "current": djcraft_i18n::language(),
        "system": djcraft_i18n::system_language(),
        "languages": languages,
    })
}

/// Change the language setting, use it and save the settings file.
pub fn set(s: &mut Session, setting: &str) -> Result<Value, String> {
    let setting = setting.trim();
    let setting = if setting.is_empty() { djcraft_i18n::AUTO } else { setting };
    if !djcraft_i18n::is_language(setting) {
        let known: Vec<&str> = djcraft_i18n::languages().into_iter().map(|(code, _)| code).collect();
        return Err(en!(
            "unknown language `{language}`; use auto or one of: {known}",
            language = setting.chars().take(32).collect::<String>(),
            known = known.join(", ")
        ));
    }
    djcraft_i18n::set_language(setting)?;
    s.config.language = setting.to_ascii_lowercase();
    s.save_config();
    Ok(state(s))
}

pub static COMMANDS: &[CommandSpec<Session>] = &[
    CommandSpec {
        id: "language.set",
        label: "Interface language",
        help: "Show the interface in another language, or follow the system language (auto). Takes effect at once.",
        params: &[req("language", ParamType::Text, "auto, or a language code from language.list")],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| set(s, a.text("language")?),
    },
    CommandSpec {
        id: "language.list",
        label: "Interface languages",
        help: "The languages the interface can be shown in, the setting and the language in use.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| Ok(state(s)),
    },
];
