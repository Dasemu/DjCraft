//! `docs/automation.md` lists the registry; this keeps the two equal.

use djcraft_session::{commands, registry};
use std::collections::HashSet;
use std::path::Path;

/// The generated text of the session command block.
fn block() -> String {
    let n = commands::all().count();
    format!(
        "{n} session commands (`djcraft-cli commands` prints the current list). This table is\ngenerated from the registry; `DJCRAFT_UPDATE_DOCS=1 cargo test -p djcraft-session docs` rewrites it.\n\n{}",
        registry::markdown_table(commands::all())
    )
}

#[test]
fn the_command_table_in_the_docs_is_the_registry() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/automation.md");
    // A Windows checkout may hold the file with CRLF line endings; the generated text has LF.
    let doc = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    let updated =
        registry::replace_block(&doc, "commands:session", &block()).expect("markers in automation.md");
    if std::env::var_os("DJCRAFT_UPDATE_DOCS").is_some() {
        std::fs::write(&path, &updated).unwrap();
        return;
    }
    assert_eq!(
        doc, updated,
        "docs/automation.md does not list the registered commands; run with DJCRAFT_UPDATE_DOCS=1 to rewrite it"
    );
}

#[test]
fn command_ids_are_unique_and_every_command_says_what_it_does() {
    let mut seen = HashSet::new();
    for c in commands::all() {
        assert!(seen.insert(c.id), "{} is registered twice", c.id);
        assert!(
            c.id.contains('.') && c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch == '.' || ch == '_'),
            "{}",
            c.id
        );
        assert!(!c.help.is_empty() && !c.label.is_empty(), "{}", c.id);
    }
}
