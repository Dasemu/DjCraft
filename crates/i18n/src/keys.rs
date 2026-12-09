//! The English key list: every source text DjCraft looks up, for craft-i18n's translators.
//!
//! craft-i18n has no English catalogs: the English is the key. A translator starts
//! `locales/<locale>/djcraft.tsv` from the rows an app's own `en/` template lists, commented out,
//! as craft-i18n's `tools/new_locale.py` writes a starter file (`#<context><TAB><English><TAB>`).
//! DjCraft keeps that template in `i18n/en/djcraft.tsv`; `craft-i18n-build` never embeds an `en`
//! folder. Tests in the app and the CLI regenerate it with `DJCRAFT_UPDATE_DOCS=1` and fail when
//! it is stale.
//!
//! [`scan`] finds the literal keys in Rust source: the first argument of `tr`, `trf!`, `later` and
//! `en!` (`@msg`), the context and text of `trc`, and the two forms of `trn` and `trnf!`
//! (`@plural`).
//! Test modules are skipped. Keys that are data rather than literals at a call (command labels,
//! parameter descriptions, CLI help) are added by the tests that own that data.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// One source text and its context (`""`, `@msg`, `@plural` or a word).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub context: String,
    pub source: String,
}

impl Key {
    pub fn plain(source: &str) -> Key {
        Key { context: String::new(), source: source.to_string() }
    }

    pub fn with(context: &str, source: &str) -> Key {
        Key { context: context.to_string(), source: source.to_string() }
    }
}

/// The marker calls [`scan`] reads: (name, what follows the name, context).
const MARKERS: [(&str, &str); 8] = [
    ("tr", "("),
    ("later", "("),
    ("trf", "!("),
    ("en", "!("),
    ("enn", "!("),
    ("trc", "("),
    ("trn", "("),
    ("trnf", "!("),
];

/// Every key the marker calls in `source` (Rust code) name, outside test modules.
pub fn scan(source: &str) -> BTreeSet<Key> {
    // A Windows checkout may have CRLF line endings; rustc reads them as LF.
    let code = without_tests(&normalise(source));
    let mut keys = BTreeSet::new();
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = code.get(i..).unwrap_or("");
        // Skip comments and literals that are not marker arguments.
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with('"') {
            i += literal_len(rest).unwrap_or(1);
            continue;
        }
        let boundary =
            i == 0 || code.get(..i).and_then(|b| b.chars().last()).is_some_and(|c| !is_ident(c) && c != '.');
        if boundary {
            if let Some((name, tail)) = MARKERS.iter().find_map(|(n, open)| {
                let after = rest.strip_prefix(n)?;
                after.strip_prefix(open).map(|tail| (*n, tail))
            }) {
                let args = call_args(tail);
                let literals: Vec<String> = top_level_literals(args);
                let starts_with_literal = args.trim_start().starts_with('"');
                match name {
                    "tr" | "later" | "trf" if starts_with_literal => {
                        if let Some(s) = literals.first() {
                            keys.insert(Key::plain(s));
                        }
                    }
                    "en" if starts_with_literal => {
                        if let Some(s) = literals.first() {
                            keys.insert(Key::with("@msg", s));
                        }
                    }
                    "trc" if starts_with_literal => {
                        if let [context, s, ..] = literals.as_slice() {
                            keys.insert(Key::with(context, s));
                        }
                    }
                    "enn" => {
                        if let [one, other, ..] = literals.as_slice() {
                            keys.insert(Key::with("@msgplural", &format!("{one}|{other}")));
                        }
                    }
                    "trnf" => {
                        if let [one, other, ..] = literals.as_slice() {
                            keys.insert(Key::with("@plural", &format!("{one}|{other}")));
                        }
                    }
                    "trn" => {
                        if let [.., one, other] = literals.as_slice() {
                            keys.insert(Key::with("@plural", &format!("{one}|{other}")));
                        }
                    }
                    _ => {}
                }
                i += name.len();
                continue;
            }
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    keys
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The text of a call's arguments: from just after `(` to its matching `)`.
fn call_args(tail: &str) -> &str {
    let mut depth = 0usize;
    let mut i = 0;
    while i < tail.len() {
        let rest = tail.get(i..).unwrap_or("");
        if rest.starts_with('"') {
            i += literal_len(rest).unwrap_or(1);
            continue;
        }
        match rest.chars().next() {
            Some('(' | '[' | '{') => depth += 1,
            Some(')' | ']' | '}') => {
                if depth == 0 {
                    return tail.get(..i).unwrap_or("");
                }
                depth -= 1;
            }
            _ => {}
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    tail
}

/// The string literals among a call's arguments (not inside nested calls), unescaped.
fn top_level_literals(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < args.len() {
        let rest = args.get(i..).unwrap_or("");
        if rest.starts_with('"') {
            let len = literal_len(rest).unwrap_or(rest.len());
            if depth == 0 {
                out.push(unescape(rest.get(1..len.saturating_sub(1)).unwrap_or("")));
            }
            i += len.max(1);
            continue;
        }
        match rest.chars().next() {
            Some('(' | '[' | '{') => depth += 1,
            Some(')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    out
}

/// Bytes of the string literal `s` starts with, quotes included.
fn literal_len(s: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return Some(i + 1),
            _ => escaped = false,
        }
    }
    None
}

/// A Rust string literal's text: `\n`, `\t`, `\\`, `\"`, `\'`, `\u{…}` and line continuations.
fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('u') => {
                let hex: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            Some('\n') => {
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// `source` without `#[cfg(test)] mod … { … }` blocks.
fn without_tests(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find("#[cfg(test)]") {
        out.push_str(rest.get(..at).unwrap_or(""));
        let after = rest.get(at + "#[cfg(test)]".len()..).unwrap_or("");
        let trimmed = after.trim_start();
        let line = trimmed.lines().next().unwrap_or("");
        if trimmed.starts_with("mod ") && line.trim_end().ends_with('{') {
            let open = trimmed.find('{').unwrap_or(0);
            let body = trimmed.get(open + 1..).unwrap_or("");
            let end = call_args(body).len();
            rest = body.get(end + 1..).unwrap_or("");
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The template file: craft-i18n's catalog header, then one commented row per key,
/// `#<context><TAB><English><TAB>`, sorted as craft-i18n's starter files are. Lines end in `\n`
/// on every platform.
pub fn template(keys: &BTreeSet<Key>) -> String {
    // Text without a letter (a symbol, a number) needs no translation.
    let mut sorted: Vec<&Key> = keys.iter().filter(|k| k.source.chars().any(char::is_alphabetic)).collect();
    sorted.sort_by(|a, b| {
        (a.source.to_lowercase(), &a.source, &a.context).cmp(&(
            b.source.to_lowercase(),
            &b.source,
            &b.context,
        ))
    });
    let mut out = String::from(HEADER);
    for k in sorted {
        out.push('#');
        out.push_str(&craft_i18n::catalog::escape(&k.context));
        out.push('\t');
        out.push_str(&craft_i18n::catalog::escape(&k.source));
        out.push_str("\t\n");
    }
    out
}

/// Text with Windows line endings (a checkout with `core.autocrlf`) read as `\n`.
pub fn normalise(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The template's path in the repository: `i18n/en/djcraft.tsv`.
pub fn template_path(workspace: &Path) -> PathBuf {
    workspace.join("i18n").join("en").join(format!("{}.tsv", crate::APP_CATALOG))
}

fn markers(section: &str) -> (String, String) {
    (format!("# ---- begin {section} ----\n"), format!("# ---- end {section} ----\n"))
}

/// The commented rows of `keys`, sorted as craft-i18n's starter files are.
pub fn rows(keys: &BTreeSet<Key>) -> String {
    let body = template(keys);
    body.strip_prefix(HEADER).unwrap_or(&body).to_string()
}

/// The keys of the rows in `text` (commented or not), outside the named section.
pub fn keys_outside(text: &str, section: &str) -> BTreeSet<Key> {
    let text = normalise(text);
    let (begin, end) = markers(section);
    let outside = match (text.find(&begin), text.find(&end)) {
        (Some(a), Some(b)) if a < b => format!("{}{}", &text[..a], &text[b..]),
        _ => text,
    };
    let mut keys = BTreeSet::new();
    for line in outside.lines() {
        let row = line.strip_prefix('#').unwrap_or(line);
        let mut cols = row.split('\t');
        if let (Some(context), Some(source), Some(_)) = (cols.next(), cols.next(), cols.next()) {
            if !context.starts_with(' ') {
                let unescape = |s: &str| craft_i18n::catalog::unescape(s).unwrap_or_else(|_| s.to_string());
                keys.insert(Key { context: unescape(context), source: unescape(source) });
            }
        }
    }
    keys
}

/// `text` (the template, or `""` for none yet) with its named section holding `keys`. The header
/// comes first; sections follow in the order they were first written.
pub fn with_section(text: &str, section: &str, keys: &BTreeSet<Key>) -> String {
    let text = normalise(text);
    let (begin, end) = markers(section);
    let block = format!("{begin}{}{end}", rows(keys));
    let rest = text.strip_prefix(HEADER).unwrap_or(&text);
    let rest = match (rest.find(&begin), rest.find(&end)) {
        (Some(a), Some(b)) if a < b => format!("{}{block}{}", &rest[..a], &rest[b + end.len()..]),
        _ => format!("{rest}{block}"),
    };
    format!("{HEADER}{rest}")
}

/// Checks the template's named section against `keys`, or rewrites it when the environment
/// variable `DJCRAFT_UPDATE_DOCS` is set (as for the generated docs tables).
pub fn check_section(path: &Path, section: &str, keys: &BTreeSet<Key>) -> Result<(), String> {
    let current = std::fs::read_to_string(path).unwrap_or_default();
    let wanted = with_section(&current, section, keys);
    if std::env::var_os("DJCRAFT_UPDATE_DOCS").is_some() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        if normalise(&current) != wanted {
            std::fs::write(path, &wanted).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        return Ok(());
    }
    if normalise(&current) == wanted {
        return Ok(());
    }
    let have = keys_outside(&current, "");
    let missing: Vec<String> = keys
        .iter()
        .filter(|k| k.source.chars().any(char::is_alphabetic) && !have.contains(k))
        .take(20)
        .map(|k| format!("{:?} {:?}", k.context, k.source))
        .collect();
    Err(format!(
        "{} is stale (section {section}); regenerate it with DJCRAFT_UPDATE_DOCS=1 cargo test. Missing keys (first 20):\n{}",
        path.display(),
        missing.join("\n")
    ))
}

/// Every key the marker calls in the Rust files under `dir` name, skipping `tests` folders and
/// files whose name ends in `tests.rs` or is in `skip` (test-only modules).
pub fn scan_dir(dir: &Path, skip: &[&str]) -> BTreeSet<Key> {
    let mut keys = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return keys };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if name != "tests" {
                keys.extend(scan_dir(&path, skip));
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") && !skip.contains(&name) {
            if let Ok(text) = std::fs::read_to_string(&path) {
                keys.extend(scan(&text));
            }
        }
    }
    keys
}

const HEADER: &str = "\
# English (en) source texts of DjCraft's interface: the keys of locales/<locale>/djcraft.tsv in
# storytold/craft-i18n. Generated; do not edit (DJCRAFT_UPDATE_DOCS=1 cargo test regenerates it).
# To translate, copy the rows into locales/<locale>/djcraft.tsv there, under the catalog header of
# its docs/catalog-format.md, delete a row's leading # and type the translation after the last TAB.
# Columns, separated by a TAB:  context <TAB> English source text <TAB> translation
#   context  usually empty. `@plural`, `@id` and `@msg` mean something to the apps; any other
#            word is a label that tells apart two meanings of the same English.
#   escapes  \\n  \\t  \\\\  inside a column. `{name}` placeholders must appear in both columns (in any
#            order), and a trailing \"…\" in one needs one in the other.
#   @plural  English `one|other`; the translation lists this language's plural forms, `|`-separated.
#   @msg     a message template: `{name}` matches any text there.
#   @msgplural  a message template's English `one|other`; `{n}` picks this language's form.
#   Lines starting with # and blank lines are ignored. A missing entry shows in English.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_finds_every_marker_and_skips_tests_and_methods() {
        let src = r#"
            fn f() {
                ui.label(tr("Gain"));
                let s = trf!("Loaded to deck {deck}", deck = d);
                let e = djcraft_i18n::en!("No track on deck {deck}", deck = d);
                let n = trn(items.len() as u64, "{n} track", "{n} tracks");
                let m = trnf!(k, "{n} file in {f}", "{n} files in {f}", f = "x");
                let r = enn!(k, "Removed {n} track", "Removed {n} tracks");
                let c = trc("deck", "Play");
                const NAMES: [&str; 1] = [later("Smooth")];
                let x = self.tr("not a key");
                let y = attr("not a key");
                let z = tr(name); // tr("in a comment")
                let w = tr("Line one \
                    continues");
            }
            #[cfg(test)]
            mod tests {
                fn t() { tr("test only"); }
            }
        "#;
        let keys = scan(src);
        let want = [
            Key::plain("Gain"),
            Key::plain("Loaded to deck {deck}"),
            Key::with("@msg", "No track on deck {deck}"),
            Key::with("@plural", "{n} track|{n} tracks"),
            Key::with("@plural", "{n} file in {f}|{n} files in {f}"),
            Key::with("@msgplural", "Removed {n} track|Removed {n} tracks"),
            Key::with("deck", "Play"),
            Key::plain("Smooth"),
            Key::plain("Line one continues"),
        ];
        for k in &want {
            assert!(keys.contains(k), "missing {k:?} in {keys:?}");
        }
        assert_eq!(keys.len(), want.len(), "{keys:?}");
        // The same source with Windows line endings gives the same keys.
        assert_eq!(scan(&src.replace('\n', "\r\n")), keys);
    }

    #[test]
    fn sections_are_replaced_in_place_and_read_back() {
        let a: BTreeSet<Key> = [Key::plain("Play"), Key::with("@msg", "Loaded {n}")].into();
        let b: BTreeSet<Key> = [Key::plain("analysed {done}/{total}")].into();
        let text = with_section("", "app", &a);
        let text = with_section(&text, "cli", &b);
        // Rewriting a section keeps the other one and changes nothing when the keys are the same.
        assert_eq!(with_section(&text, "app", &a), text);
        assert_eq!(keys_outside(&text, "cli"), a);
        assert_eq!(keys_outside(&text, "app"), b);
        let more: BTreeSet<Key> = [Key::plain("Pause")].into();
        let changed = with_section(&text, "app", &more);
        assert_ne!(changed, text);
        assert_eq!(keys_outside(&changed, "app"), b);
        // Windows line endings in a checkout read the same.
        assert_eq!(with_section(&text.replace('\n', "\r\n"), "app", &a), text);
    }

    #[test]
    fn template_rows_are_commented_and_escaped() {
        let keys: BTreeSet<Key> = [Key::plain("Line\nbreak"), Key::with("@msg", "Error: {e}")].into();
        let t = template(&keys);
        assert!(t.contains("#@msg\tError: {e}\t\n"));
        assert!(t.contains("#\tLine\\nbreak\t\n"));
        assert!(!t.contains('\r'));
    }
}
