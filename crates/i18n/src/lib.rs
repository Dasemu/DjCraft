#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! DjCraft's interface text, through the suite's translation system (suite rule 16).
//!
//! Text in code is English, and the English is the key: the catalogs of
//! [storytold/craft-i18n](https://github.com/storytold/craft-i18n) (`locales/<locale>/djcraft.tsv`
//! and the shared `common.tsv`) map it to the chosen language. `build.rs` embeds them from
//! `CRAFT_I18N_DIR` with `craft-i18n-build`; without that variable (CI, a plain checkout) nothing is
//! embedded and every lookup returns the English. Lookup, fallback (`pt-br` → `pt` → English),
//! plural rules and language names are the `craft-i18n` crate's (craft-libs). A missing translation
//! shows in English and never fails anything.
//!
//! This crate is in the lowest layer and has no UI dependency, so the session, the CLI and the
//! window all write text the same way:
//!
//! - [`tr`]: a fixed string (`tr("Settings")`). [`trc`]: the same with a context, when one English
//!   word needs two translations.
//! - [`trf!`]: a sentence with named placeholders, translated, then filled
//!   (`trf!("Loaded to deck {deck}", deck = letter)`). Translators may move the placeholders.
//! - [`trn`]: a count, with the language's plural forms (`trn(n, "{n} track", "{n} tracks")`);
//!   [`trnf!`] when the sentence has more placeholders.
//! - [`label`]: a registered command's label, by id (an `@id` row) or by its English label.
//! - [`en!`]: a sentence that stays English where it is made, because automation clients read it
//!   too (command errors, the status line): it is written into the key list as an `@msg`
//!   template, and the window shows it translated with [`msg`].
//! - [`enn!`]: the same for a count, with English singular and plural forms (`@msgplural`).
//! - [`later`]: marks a literal that is looked up later through a variable (`tr(name)`), so the
//!   key list ([`keys`]) still finds it.
//!
//! Command ids, JSON keys and values, log lines, settings keys and file formats are never
//! translated.

pub mod keys;

use craft_i18n::{I18n, Lang};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

/// The catalog name in craft-i18n: `locales/<locale>/djcraft.tsv`.
pub const APP_CATALOG: &str = "djcraft";

/// The value of the language setting that follows the system language.
pub const AUTO: &str = "auto";

/// The embedded catalogs. Offered: every locale with DjCraft's own catalog, except right-to-left
/// ones (the window does not mirror its layout yet); those still serve as fallbacks.
static I18N: LazyLock<I18n> = LazyLock::new(|| {
    let offered: Vec<&str> = CRAFT_I18N_OFFERED
        .iter()
        .copied()
        .filter(|code| craft_i18n::direction(code) != craft_i18n::Direction::Rtl)
        .collect();
    let (i18n, problems) = I18n::new(CRAFT_I18N, &offered);
    for problem in problems {
        log::warn!("translation catalog: {problem}");
    }
    i18n
});

/// The languages the interface can be shown in, English first ([`I18n::languages`]).
static LANGUAGES: LazyLock<Vec<Lang>> = LazyLock::new(|| I18N.languages());

/// The chosen language: an index into [`LANGUAGES`]. One language per process; 0 is English.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Catalogs and language that replace the process-wide ones on this thread only (tests).
    static ON_THREAD: Cell<Option<(&'static I18n, Lang)>> = const { Cell::new(None) };
}

/// The catalogs and language lookups use now.
fn current() -> (&'static I18n, Lang) {
    if let Some(over) = ON_THREAD.with(Cell::get) {
        return over;
    }
    let lang = LANGUAGES.get(CURRENT.load(Ordering::Relaxed)).copied().unwrap_or(Lang::EN);
    (&I18N, lang)
}

/// `source` in the current language, or `source` itself.
pub fn tr(source: &str) -> &str {
    let (i18n, lang) = current();
    if lang == Lang::EN {
        return source;
    }
    i18n.t(lang, source)
}

/// `source` with a disambiguating `context` (a word such as `deck` or `menu`); falls back to the
/// plain row, then the English.
pub fn trc<'a>(context: &str, source: &'a str) -> &'a str {
    let (i18n, lang) = current();
    if lang == Lang::EN {
        return source;
    }
    i18n.tc(lang, context, source)
}

/// A registered command's label: its `@id` row (by command id), else the label's plain row, else
/// the English label.
pub fn label<'a>(id: &str, english: &'a str) -> &'a str {
    let (i18n, lang) = current();
    if lang == Lang::EN {
        return english;
    }
    i18n.tid(lang, id, english)
}

/// A count's wording in the current language, `{n}` filled in. `one` and `other` are the English
/// forms and, together, the key of the `@plural` row. Other placeholders stay for [`fill`].
pub fn trn(n: u64, one: &str, other: &str) -> String {
    let (i18n, lang) = current();
    i18n.trn(lang, n, one, other)
}

/// A filled-in English message (made with [`en!`]) in the current language: its `@msg` row or
/// template, else its plain row, else the English as it is.
pub fn msg(english: &str) -> String {
    let (i18n, lang) = current();
    if lang == Lang::EN {
        return english.to_string();
    }
    let shown = i18n.message(lang, english);
    if shown == english {
        i18n.t(lang, english).to_string()
    } else {
        shown
    }
}

/// A literal looked up later through a variable (`tr(name)`): returns it unchanged and puts it in
/// the key list.
pub const fn later(source: &'static str) -> &'static str {
    source
}

/// Fills `{name}` placeholders of an already translated template. Values with right-to-left text
/// are isolated so they can't reorder the sentence ([`craft_i18n::fmt`]).
pub fn fill(template: &str, args: &[(&str, String)]) -> String {
    let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    craft_i18n::fmt(template, &args)
}

/// Fills `{name}` placeholders without any direction marks, for English text that is also read by
/// programs ([`en!`]).
pub fn fill_plain(template: &str, args: &[(&str, String)]) -> String {
    let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    craft_i18n::fmt_plain(template, &args)
}

/// A sentence with named placeholders, translated and filled:
/// `trf!("Loaded to deck {deck}", deck = letter)`. Values are anything `Display`; format numbers
/// before passing them (`bpm = format!("{b:.1}")`).
#[macro_export]
macro_rules! trf {
    ($template:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::fill($crate::tr($template), &[$((stringify!($name), ($value).to_string())),*])
    };
}

/// A count's wording ([`trn`]) with more named placeholders:
/// `trnf!(n, "{n} track found in {folder}", "{n} tracks found in {folder}", folder = name)`.
#[macro_export]
macro_rules! trnf {
    ($n:expr, $one:literal, $other:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::fill(&$crate::trn($n as u64, $one, $other), &[$((stringify!($name), ($value).to_string())),*])
    };
}

/// A sentence that stays English where it is made (command errors, status text an automation
/// client also reads), with named placeholders filled. The key list records the template as an
/// `@msg` row, so the window can show it translated with [`msg`].
#[macro_export]
macro_rules! en {
    ($template:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::fill_plain($template, &[$((stringify!($name), ($value).to_string())),*])
    };
}

/// [`en!`] for a count: the English `one` or `other` form by `n`, `{n}` and the other placeholders
/// filled. The key list records the pair as an `@msgplural` row, so [`msg`] shows it with the
/// language's plural forms: `enn!(n, "Removed {n} missing track", "Removed {n} missing tracks")`.
#[macro_export]
macro_rules! enn {
    ($n:expr, $one:literal, $other:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        let n = $n as u64;
        $crate::fill_plain(
            if n == 1 { $one } else { $other },
            &[("n", n.to_string()) $(, (stringify!($name), ($value).to_string()))*],
        )
    }};
}

/// Chooses the interface language: [`AUTO`] (the system language), or a language code from
/// [`languages`]. An unknown code is an error and changes nothing. Takes effect at once: the next
/// lookup uses it.
pub fn set_language(setting: &str) -> Result<(), String> {
    let lang = resolve(setting).ok_or_else(|| {
        let known: Vec<&str> = languages().iter().map(|(code, _)| *code).collect();
        en!(
            "Unknown language {language}; use auto or one of: {known}",
            language = setting.chars().take(32).collect::<String>(),
            known = known.join(", ")
        )
    })?;
    let index = LANGUAGES.iter().position(|l| *l == lang).unwrap_or(0);
    CURRENT.store(index, Ordering::Relaxed);
    Ok(())
}

/// Whether [`set_language`] accepts this setting.
pub fn is_language(setting: &str) -> bool {
    resolve(setting).is_some()
}

fn resolve(setting: &str) -> Option<Lang> {
    let setting = setting.trim();
    if setting.is_empty() || setting.eq_ignore_ascii_case(AUTO) {
        return Some(I18N.system_lang());
    }
    I18N.from_code(setting).filter(|l| LANGUAGES.contains(l))
}

/// The code of the language in use (`en`, `es`, `pt-br`).
pub fn language() -> &'static str {
    let (i18n, lang) = current();
    i18n.code(lang)
}

/// The code of the language the system asks for, of those offered (`en` when none fits).
pub fn system_language() -> &'static str {
    I18N.code(I18N.system_lang())
}

/// Every language the interface can be shown in, English first: (code, name in that language).
/// English alone in a build without catalogs.
pub fn languages() -> Vec<(&'static str, &'static str)> {
    LANGUAGES.iter().map(|&l| (I18N.code(l), I18N.name(l))).collect()
}

/// For tests: look up in catalogs given as text on this thread only, in `code`, as if they were
/// embedded as craft-i18n's `locales/<code>/djcraft.tsv`. The catalogs are leaked (a test's
/// lifetime). `None` when `code` is not a language they define.
pub fn use_catalog_on_this_thread(code: &str, app_catalog: &str) -> Option<()> {
    let catalogs = vec![(code.to_string(), String::new(), app_catalog.to_string())];
    let (i18n, _) = I18n::from_owned(catalogs, &[code]);
    let i18n: &'static I18n = Box::leak(Box::new(i18n));
    let lang = i18n.from_code(code)?;
    ON_THREAD.with(|c| c.set(Some((i18n, lang))));
    Some(())
}

/// For tests: undo [`use_catalog_on_this_thread`].
pub fn use_process_catalogs_on_this_thread() {
    ON_THREAD.with(|c| c.set(None));
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOG: &str = "@id\tlanguage.name\tEspañol\n\
        \tSettings\tAjustes\n\
        \tLoaded to deck {deck}\tCargada en el plato {deck}\n\
        @plural\t{n} track|{n} tracks\t{n} pista|{n} pistas\n\
        @msg\tDeck {deck} has no track\tEl plato {deck} no tiene pista\n\
        @id\tdeck.play\tReproducir\n\
        @msgplural\tRemoved {n} missing track|Removed {n} missing tracks\tQuitada {n} pista que falta|Quitadas {n} pistas que faltan\n";

    #[test]
    fn english_is_the_key_and_the_fallback() {
        use_process_catalogs_on_this_thread();
        assert_eq!(tr("Settings"), "Settings");
        assert_eq!(trn(2, "{n} track", "{n} tracks"), "2 tracks");
        assert_eq!(en!("Deck {deck} has no track", deck = "A"), "Deck A has no track");
        assert_eq!(msg("Deck A has no track"), "Deck A has no track");
    }

    #[test]
    fn a_catalog_translates_every_kind_of_lookup() {
        assert!(use_catalog_on_this_thread("es", CATALOG).is_some());
        assert_eq!(tr("Settings"), "Ajustes");
        assert_eq!(trf!("Loaded to deck {deck}", deck = "B"), "Cargada en el plato B");
        assert_eq!(trn(1, "{n} track", "{n} tracks"), "1 pista");
        assert_eq!(trn(3, "{n} track", "{n} tracks"), "3 pistas");
        // A message made in English (as automation sees it) is shown translated.
        let english = en!("Deck {deck} has no track", deck = "C");
        assert_eq!(english, "Deck C has no track");
        assert_eq!(msg(&english), "El plato C no tiene pista");
        assert_eq!(msg("Settings"), "Ajustes");
        // A count made in English is shown with the language's plural form.
        let english = enn!(1, "Removed {n} missing track", "Removed {n} missing tracks");
        assert_eq!(english, "Removed 1 missing track");
        assert_eq!(msg(&english), "Quitada 1 pista que falta");
        assert_eq!(
            msg(&enn!(4, "Removed {n} missing track", "Removed {n} missing tracks")),
            "Quitadas 4 pistas que faltan"
        );
        assert_eq!(label("deck.play", "Play"), "Reproducir");
        // Untranslated text stays English.
        assert_eq!(tr("Mixer"), "Mixer");
        assert_eq!(language(), "es");
        use_process_catalogs_on_this_thread();
        assert_eq!(tr("Settings"), "Settings");
    }

    #[test]
    fn unknown_languages_are_refused_and_auto_is_accepted() {
        assert!(is_language(AUTO));
        assert!(is_language("en"));
        assert!(!is_language("xx-nonsense"));
        assert!(set_language("xx-nonsense").is_err());
        assert!(languages().first().is_some_and(|(code, _)| *code == "en"));
    }
}
