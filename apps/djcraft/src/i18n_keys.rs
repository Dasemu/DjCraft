//! The English key list craft-i18n's translators start from: `i18n/en/djcraft.tsv`
//! ([`djcraft_i18n::keys`]). This test owns its `djcraft` section, every source text of the
//! window, the session and the crates below it: the literals at lookup calls (`tr`, `trf!`, `trn`,
//! `en!`, …), the registry's command labels, descriptions and parameter descriptions, and the
//! names the panels look up from data (effect names, timecode formats, theme names, …). The
//! command-line tool's own texts are its section, kept by a test in `djcraft-cli`.
//!
//! It fails when the file is stale; `DJCRAFT_UPDATE_DOCS=1 cargo test` rewrites it.

use djcraft_i18n::keys::{self, Key};
use djcraft_session::{commands, CommandSpec};
use std::collections::BTreeSet;
use std::path::Path;

/// Test-only modules whose literals are examples, not interface text.
const SKIP: [&str; 3] = ["text_scan.rs", "command_coverage.rs", "control_tests.rs"];

fn workspace() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).unwrap_or(Path::new("."))
}

fn command_keys<C>(spec: &CommandSpec<C>, out: &mut BTreeSet<Key>) {
    out.insert(Key::plain(spec.label));
    out.insert(Key::plain(spec.help));
    for p in spec.params {
        out.insert(Key::plain(p.doc));
    }
}

/// Names the panels look up through a variable (`tr(kind.name())`).
fn data_keys(out: &mut BTreeSet<Key>) {
    use djcraft_dsp::effects::FxKind;
    use djcraft_dsp::timecode::TimecodeFormat;
    use djcraft_engine::dvs::DvsMode;
    use djcraft_library::{Field, SortBy};
    let mut add = |s: &str| {
        out.insert(Key::plain(s));
    };
    FxKind::ALL.iter().for_each(|k| add(k.name()));
    TimecodeFormat::ALL.iter().for_each(|f| add(f.label()));
    for m in DvsMode::ALL {
        add(m.label());
        add(m.short_label());
    }
    djcraft_engine::Stem::ALL.iter().for_each(|s| add(s.label()));
    for f in Field::ALL {
        add(f.label());
        f.operators().iter().for_each(|o| add(o.label()));
    }
    SortBy::ALL.iter().for_each(|s| add(s.label()));
    djcraft_midi::OutputState::ALL.iter().for_each(|s| add(s.label()));
    djcraft_video::mix::Transition::ALL.iter().for_each(|t| add(t.name()));
    djcraft_video::composite::KeyMode::ALL.iter().for_each(|m| add(m.name()));
    djcraft_video::composite::LumaPattern::ALL.iter().for_each(|p| add(p.name()));
    use djcraft_library::import::ImportKind;
    for k in [ImportKind::RekordboxXml, ImportKind::ItunesXml, ImportKind::SeratoFolder, ImportKind::M3u] {
        add(k.label());
    }
    use djcraft_broadcast::BroadcastState;
    for s in [
        BroadcastState::Idle,
        BroadcastState::Connecting,
        BroadcastState::Reconnecting,
        BroadcastState::Live,
        BroadcastState::Error,
    ] {
        add(s.label());
    }
    crate::ui::theme_format::builtins().iter().for_each(|b| add(b.name));
    crate::window_commands::LEARNABLES.iter().for_each(|l| add(l.label));
}

/// Every key of the window, the session and the crates below it.
fn app_keys() -> BTreeSet<Key> {
    let root = workspace();
    let mut out = keys::scan_dir(&root.join("apps/djcraft/src"), &SKIP);
    if let Ok(crates) = std::fs::read_dir(root.join("crates")) {
        for c in crates.flatten() {
            out.extend(keys::scan_dir(&c.path().join("src"), &SKIP));
        }
    }
    commands::all().for_each(|c| command_keys(c, &mut out));
    crate::ui_commands::all().for_each(|c| command_keys(c, &mut out));
    data_keys(&mut out);
    out
}

#[test]
fn the_english_key_list_is_current() {
    let keys = app_keys();
    for want in ["Settings", "Play"] {
        assert!(keys.contains(&Key::plain(want)), "{want} is missing from the keys");
    }
    let path = keys::template_path(workspace());
    if let Err(e) = keys::check_section(&path, "djcraft", &keys) {
        panic!("{e}");
    }
}

/// End to end in the real window code: with a catalog for another language, a panel's text,
/// a registered command's label and a status message made in English come out translated, and
/// text the catalog lacks stays English.
#[test]
fn a_catalog_reaches_the_panels_and_the_status_line() {
    let catalog = "@id\tlanguage.name\tPrueba\n\
        \tSettings\tAjustes\n\
        @plural\t{n} track|{n} tracks\t{n} pista|{n} pistas\n\
        @msg\tLoaded to deck {deck}\tCargada en el plato {deck}\n\
        @id\tdeck.play\tReproducir\n";
    assert!(djcraft_i18n::use_catalog_on_this_thread("es", catalog).is_some());
    assert_eq!(djcraft_i18n::tr("Settings"), "Ajustes");
    assert_eq!(djcraft_i18n::trn(3, "{n} track", "{n} tracks"), "3 pistas");
    let spec = commands::find("deck.play").map(|c| c.label).unwrap_or_default();
    assert_eq!(djcraft_i18n::label("deck.play", spec), "Reproducir");
    let status = djcraft_i18n::en!("Loaded to deck {deck}", deck = "B");
    assert_eq!(status, "Loaded to deck B", "the session keeps English for automation");
    assert_eq!(djcraft_i18n::msg(&status), "Cargada en el plato B");
    // Messages joined into one status line are translated one by one.
    let joined = [status.clone(), djcraft_i18n::en!("Loaded to deck {deck}", deck = "A")]
        .join(crate::themes::MESSAGE_SEPARATOR);
    assert_eq!(crate::ui::status_text(&joined), "Cargada en el plato B | Cargada en el plato A");
    assert_eq!(djcraft_i18n::tr("Mixer"), "Mixer");
    // The deck heading the panels draw goes through the lookup too.
    assert!(crate::ui::deck_name(1).ends_with('B'));
    djcraft_i18n::use_process_catalogs_on_this_thread();
}
