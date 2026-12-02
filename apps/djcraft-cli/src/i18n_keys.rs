//! The command-line tool's section of the English key list (`i18n/en/djcraft.tsv`, see
//! [`djcraft_i18n::keys`]): the literals at its lookup calls and clap's help texts, less what the
//! `djcraft` section (the desktop app's test) already lists. Fails when it is stale;
//! `DJCRAFT_UPDATE_DOCS=1 cargo test -p djcraft-cli` rewrites it (after the app's section).

use clap::CommandFactory;
use djcraft_i18n::keys::{self, Key};
use std::collections::BTreeSet;
use std::path::Path;

const SECTION: &str = "djcraft-cli";

#[test]
fn the_cli_section_of_the_english_key_list_is_current() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).unwrap_or(Path::new("."));
    let mut ours = keys::scan_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &["i18n_keys.rs"]);
    let mut help = Vec::new();
    crate::help_keys(&crate::Cli::command(), &mut help);
    assert!(help.len() > 10, "clap's help texts were not found");
    ours.extend(help.iter().map(|h| Key::plain(h)));
    let path = keys::template_path(root);
    let elsewhere = keys::keys_outside(&std::fs::read_to_string(&path).unwrap_or_default(), SECTION);
    let ours: BTreeSet<Key> = ours.into_iter().filter(|k| !elsewhere.contains(k)).collect();
    if let Err(e) = keys::check_section(&path, SECTION, &ours) {
        panic!("{e}");
    }
}

/// Help texts are looked up: with a catalog that translates one, `--help` shows it.
#[test]
fn help_text_goes_through_the_lookup() {
    // clap drops the trailing full stop of a one-sentence doc comment.
    let about = "List or search tracks in the library";
    let catalog = format!("@id\tlanguage.name\tPrueba\n\t{about}\tLista o busca pistas.\n");
    let english = crate::Cli::command();
    assert!(english.get_subcommands().any(|c| c.get_about().is_some_and(|a| a.to_string() == about)));
    assert!(djcraft_i18n::use_catalog_on_this_thread("es", &catalog).is_some());
    let shown = crate::localized(crate::Cli::command());
    djcraft_i18n::use_process_catalogs_on_this_thread();
    assert!(shown
        .get_subcommands()
        .any(|c| c.get_about().is_some_and(|a| a.to_string() == "Lista o busca pistas.")));
}
