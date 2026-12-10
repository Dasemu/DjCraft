//! AGENTS.md rule 16: interface text goes through the translation system. This scan fails when a
//! string literal with letters reaches a text-drawing call under `ui/` and in `midi_feedback.rs`
//! (a label, button, tooltip,
//! heading, window title, painted text or one of `widgets`' controls) without a lookup
//! (`tr`, `trf!`, `trn`, `trc`, `label`, `msg`) around it, including literals in `format!`.
//! Modelled on the colour-literal scan in `theme.rs` and the dispatch scan in `dispatch.rs`.
//!
//! [`ALLOWED`] lists the literals that are not words, each with its reason.

use std::path::{Path, PathBuf};

/// Calls whose arguments are drawn as text.
const TEXT_CALLS: [&str; 30] = [
    ".label(",
    ".button(",
    ".small_button(",
    ".selectable_label(",
    ".selectable_value(",
    ".checkbox(",
    ".radio_value(",
    ".radio(",
    ".on_hover_text(",
    ".on_hover_text_at_pointer(",
    ".on_disabled_hover_text(",
    ".heading(",
    ".monospace(",
    ".hyperlink_to(",
    ".collapsing(",
    ".menu_button(",
    ".selected_text(",
    ".text(",
    ".suffix(",
    ".prefix(",
    ".hint_text(",
    "RichText::new(",
    "Button::new(",
    "Label::new(",
    "Checkbox::new(",
    "SelectableLabel::new(",
    "CollapsingHeader::new(",
    "ComboBox::from_label(",
    "Window::new(",
    "widgets::",
];

/// Lookups: literals inside these are translated.
const LOOKUPS: [&str; 8] = ["tr(", "trf!(", "trn(", "trnf!(", "trc(", "label(", "msg(", "later("];

/// Literals drawn as they are in every language: (literal, why).
pub const ALLOWED: [(&str, &str); 14] = [
    ("A", "deck letter (decks are named A to D in every language)"),
    ("B", "deck letter"),
    ("C", "deck letter"),
    ("D", "deck letter"),
    ("dB", "unit symbol (decibel)"),
    ("Hz", "unit symbol (hertz)"),
    ("BPM", "unit symbol (beats per minute)"),
    ("%", "unit symbol"),
    ("ms", "unit symbol (millisecond)"),
    ("s", "unit symbol (second)"),
    ("DjCraft", "the product name"),
    ("x", "multiplication sign in ratios (2x)"),
    ("https://github.com/FerroApps/DjCraft", "web address"),
    ("github.com/FerroApps/DjCraft", "web address"),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Bytes of the string literal `s` starts with, quotes included.
fn literal_len(s: &str) -> usize {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return i + 1,
            _ => escaped = false,
        }
    }
    s.len()
}

/// The argument text of a call whose `(` was just consumed: up to the matching `)`.
fn args(tail: &str) -> &str {
    let mut depth = 0usize;
    let mut i = 0;
    while i < tail.len() {
        let rest = &tail[i..];
        if rest.starts_with('"') {
            i += literal_len(rest);
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return &tail[..i],
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        i += c.len_utf8();
    }
    tail
}

/// Whether the literal's text is words: letters left after taking out `{…}` placeholders and
/// format specs, and not on [`ALLOWED`].
fn is_words(text: &str) -> bool {
    let mut bare = String::new();
    let mut depth = 0;
    let mut escaped = false;
    for c in text.chars() {
        // Escapes (`\n`, `\t`) are not letters.
        if std::mem::take(&mut escaped) {
            continue;
        }
        match c {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let trimmed = bare.trim_matches(|c: char| !c.is_alphanumeric());
    trimmed.chars().any(char::is_alphabetic) && !ALLOWED.iter().any(|(a, _)| *a == trimmed || *a == text)
}

/// Untranslated literals in the argument text `a` of a text call.
fn untranslated(a: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        let rest = &a[i..];
        let at_word_start =
            i == 0 || !a[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.');
        if at_word_start {
            if let Some(l) = LOOKUPS.iter().find(|l| rest.starts_with(**l)) {
                let inner = args(&rest[l.len()..]);
                i += l.len() + inner.len() + 1;
                continue;
            }
        }
        // A closure argument (`|ui| { … }`) is code: its own text calls are scanned on their own.
        if rest.starts_with('|') && (i == 0 || a[..i].trim_end().ends_with(',')) {
            break;
        }
        if rest.starts_with('"') {
            let len = literal_len(rest);
            let text = &rest[1..len.saturating_sub(1)];
            let before = a[..i].trim_end();
            // A comparison (`mode == "auto"`) or a map key is data, not text.
            let compared = before.ends_with("==") || before.ends_with("!=");
            if !compared && is_words(text) {
                out.push(text.to_string());
            }
            i += len;
            continue;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn problems(file: &str, text: &str) -> Vec<String> {
    let code = text.split("#[cfg(test)]").next().unwrap_or(text);
    // Line comments out, kept as blank text so offsets still map to lines.
    let code: String = code
        .lines()
        .map(|l| match l.find("//") {
            Some(at) if !l[..at].contains('"') => &l[..at],
            _ => l,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = Vec::new();
    for call in TEXT_CALLS {
        for (at, _) in code.match_indices(call) {
            let mut rest = &code[at + call.len()..];
            if !call.ends_with('(') {
                // `widgets::name(`: skip the function name.
                let name = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
                match rest[name..].strip_prefix('(') {
                    Some(r) => rest = r,
                    None => continue,
                }
            }
            let a = args(rest);
            for lit in untranslated(a) {
                let line = code[..at].lines().count().max(1);
                out.push(format!("{file}:{line}: {call}… draws \"{lit}\" without tr()/trf!"));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn text_reaches_the_screen_through_the_translation_lookup() {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    let mut files = Vec::new();
    rust_files(&ui, &mut files);
    // The MIDI window's feedback section is drawn outside `ui/`.
    files.push(ui.with_file_name("midi_feedback.rs"));
    assert!(files.len() > 10, "source scan found no files");
    let mut all = Vec::new();
    for f in &files {
        if f.ends_with("text_scan.rs") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        let name = f.strip_prefix(&ui).unwrap_or(f).display().to_string();
        all.extend(problems(&name, &text));
    }
    assert!(
        all.is_empty(),
        "{} untranslated interface strings (wrap them in djcraft_i18n::tr or trf!):\n{}",
        all.len(),
        all.join("\n")
    );
}

#[test]
fn the_scan_catches_bare_literals_and_passes_lookups() {
    let src = r#"
        ui.label("Gain");
        ui.label(tr("Gain"));
        ui.button(RichText::new("Play").small());
        ui.selectable_label(mode == "auto", tr("Automatic"));
        ui.label(format!("{} tracks", n));
        ui.label(format!("{:.1} dB", gain));
        ui.label(trf!("{n} tracks", n = n));
        widgets::knob(ui, &mut v, 0.0, 1.0, 0.5, "Vol", 28.0);
        ui.label("A");
        ui.label("🎧");
        ui.on_hover_text(if on { "On" } else { tr("Off") });
    "#;
    let found = problems("x.rs", src);
    let words: Vec<&str> = found.iter().filter_map(|p| p.split('"').nth(1)).collect();
    for want in ["Gain", "Play", "{} tracks", "Vol", "On"] {
        assert!(words.contains(&want), "missed {want}: {found:?}");
    }
    for fine in ["Automatic", "{:.1} dB", "A", "🎧", "Off", "auto"] {
        assert!(!words.contains(&fine), "flagged {fine}: {found:?}");
    }
}
