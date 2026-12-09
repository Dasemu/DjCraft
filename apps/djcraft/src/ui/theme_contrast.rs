//! WCAG 2.x contrast ratios and the audit of a theme's colour pairs (AGENTS.md rule 21: text
//! 4.5:1, controls and graphics 3:1).

use super::theme::Tokens;
use egui::Color32;

/// Minimum contrast of text against its background.
pub const TEXT_MIN: f32 = 4.5;
/// Minimum contrast of controls, borders and graphics against their background.
pub const CONTROL_MIN: f32 = 3.0;

fn channel(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.039_28 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance, 0 (black) to 1 (white). Alpha is ignored.
pub fn luminance(c: Color32) -> f32 {
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio of two colours, 1 to 21, in either order.
pub fn ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// One measured pair.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub what: String,
    pub ratio: f32,
    pub min: f32,
}

impl Check {
    pub fn passes(&self) -> bool {
        self.ratio >= self.min
    }
}

/// Measures every foreground/background pair the UI draws, text pairs against 4.5:1 and
/// controls, borders and graphics against 3:1.
pub fn audit(t: &Tokens) -> Vec<Check> {
    let mut out = Vec::new();
    let mut add = |what: &str, fg: Color32, bg: Color32, min: f32| {
        out.push(Check { what: what.to_string(), ratio: ratio(fg, bg), min });
    };
    // Text.
    for (n, bg) in [
        ("background", t.bg),
        ("panel", t.panel),
        ("raised", t.panel_light),
        ("sunken", t.well),
        ("striped", t.striped),
    ] {
        add(&format!("text on {n}"), t.text, bg, TEXT_MIN);
        add(&format!("muted text on {n}"), t.dim, bg, TEXT_MIN);
    }
    add("strong text on raised", t.text_strong, t.panel_light, TEXT_MIN);
    add("accent text on panel", t.accent, t.panel, TEXT_MIN);
    for (n, c) in [("good", t.good), ("warn", t.warn), ("bad", t.bad)] {
        add(&format!("{n} text on panel"), c, t.panel, TEXT_MIN);
    }
    add("selected text on selection", t.text, t.selected, TEXT_MIN);
    let label = |t: &Tokens, fill: Color32| super::theme::readable_on_with(t, fill);
    for (n, c) in [
        ("accent", t.accent),
        ("good", t.good),
        ("warn", t.warn),
        ("bad", t.bad),
        ("record", t.record_active),
        ("broadcast connecting", t.broadcast_connecting),
        ("broadcast live", t.broadcast_live),
        ("broadcast error", t.broadcast_error),
        ("timecode relative", t.dvs_relative),
        ("timecode absolute", t.dvs_absolute),
        ("timecode through", t.dvs_through),
    ] {
        add(&format!("label on {n} fill"), label(t, c), c, TEXT_MIN);
    }
    add("label on broadcast idle", t.text_strong, t.broadcast_idle, TEXT_MIN);
    for (i, c) in super::theme::hot_cue_colors_of(t).iter().enumerate() {
        add(&format!("label on lit pad {}", i + 1), label(t, *c), *c, TEXT_MIN);
    }
    for (n, c) in [("A", t.deck_a), ("B", t.deck_b), ("C", t.deck_c), ("D", t.deck_d)] {
        add(&format!("label on deck {n} tag"), label(t, c), c, TEXT_MIN);
    }
    // Controls and graphics.
    add("control edge on panel", t.control_edge, t.panel, CONTROL_MIN);
    add("border on panel", t.border, t.panel, CONTROL_MIN);
    add("accent on panel", t.accent, t.panel, CONTROL_MIN);
    add("focus ring on panel", t.focus_ring, t.panel, CONTROL_MIN);
    // Accessibility: the keyboard focus ring is drawn just outside the focused control, on
    // whatever surface surrounds it.
    for (n, bg) in
        [("background", t.bg), ("raised", t.panel_light), ("sunken", t.well), ("striped", t.striped)]
    {
        add(&format!("focus ring on {n}"), t.focus_ring, bg, CONTROL_MIN);
    }
    add("knob pointer on knob", t.knob_pointer, t.knob_body, CONTROL_MIN);
    for (n, c) in [("A", t.deck_a), ("B", t.deck_b), ("C", t.deck_c), ("D", t.deck_d)] {
        add(&format!("deck {n} accent on panel"), c, t.panel, CONTROL_MIN);
    }
    for (i, c) in super::theme::hot_cue_colors_of(t).iter().enumerate() {
        add(&format!("pad {} on panel", i + 1), *c, t.panel, CONTROL_MIN);
    }
    for (n, c) in [("low", t.wave_low), ("mid", t.wave_mid), ("high", t.wave_high)] {
        add(&format!("waveform {n} on waveform background"), c, t.wave_bg, CONTROL_MIN);
    }
    add("cue marker on waveform", t.wave_cue, t.wave_bg, CONTROL_MIN);
    add("beat lines on waveform", t.wave_beat, t.wave_bg, CONTROL_MIN);
    for (n, c) in [("low", t.meter_low), ("mid", t.meter_mid), ("high", t.meter_high)] {
        add(&format!("meter {n} on meter well"), c, t.well, CONTROL_MIN);
    }
    for (n, c) in [
        ("relative", t.dvs_relative),
        ("absolute", t.dvs_absolute),
        ("through", t.dvs_through),
        ("signal", t.dvs_signal),
        ("lost", t.dvs_lost),
    ] {
        add(&format!("timecode {n} on panel"), c, t.panel, CONTROL_MIN);
    }
    out
}

/// The failing checks of `audit`.
pub fn failures(t: &Tokens) -> Vec<Check> {
    audit(t).into_iter().filter(|c| !c.passes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_matches_the_wcag_definition() {
        let (black, white) = (Color32::from_rgb(0, 0, 0), Color32::from_rgb(255, 255, 255));
        assert!((ratio(black, white) - 21.0).abs() < 0.01);
        assert!((ratio(white, white) - 1.0).abs() < 1e-6);
        // Symmetric, and a mid grey sits between the extremes.
        let grey = Color32::from_rgb(0x77, 0x77, 0x77);
        assert_eq!(ratio(grey, white), ratio(white, grey));
        assert!(ratio(grey, white) > 1.0 && ratio(grey, white) < ratio(black, white));
        // #767676 on white is the canonical 4.54:1.
        assert!((ratio(Color32::from_rgb(0x76, 0x76, 0x76), white) - 4.54).abs() < 0.02);
    }

    #[test]
    fn darker_pair_has_more_contrast_when_further_apart() {
        let bg = Color32::from_rgb(0x20, 0x20, 0x20);
        assert!(
            ratio(Color32::from_rgb(0xff, 0xff, 0xff), bg) > ratio(Color32::from_rgb(0x80, 0x80, 0x80), bg)
        );
    }

    /// Prints every measured pair per theme: `cargo test -p djcraft -- --nocapture print_contrast`.
    #[test]
    fn print_contrast_report() {
        for b in super::super::theme_format::builtins() {
            let all = audit(&b.tokens);
            let bad: Vec<_> = all.iter().filter(|c| !c.passes()).collect();
            println!("== {}: {} pairs, {} below the minimum", b.id, all.len(), bad.len());
            for c in all {
                println!(
                    "{:<7} {:>5.2} (min {:.1}) {}",
                    if c.passes() { "ok" } else { "FAIL" },
                    c.ratio,
                    c.min,
                    c.what
                );
            }
        }
    }

    #[test]
    fn every_builtin_theme_meets_the_minimums() {
        for b in super::super::theme_format::builtins() {
            let bad = failures(&b.tokens);
            assert!(bad.is_empty(), "{} has pairs below the minimum: {:?}", b.id, bad);
        }
    }

    #[test]
    fn the_audit_measures_the_pairs_it_claims_to() {
        // A pair that fails is reported (so the test above can catch it), and the audit covers
        // text, controls and graphics in every theme.
        let mut t = Tokens::dark();
        t.bad = t.panel;
        let bad = failures(&t);
        assert!(bad.iter().any(|c| c.what == "bad text on panel" && c.min == TEXT_MIN));
        for b in super::super::theme_format::builtins() {
            let all = audit(&b.tokens);
            assert!(all.iter().any(|c| c.min == TEXT_MIN) && all.iter().any(|c| c.min == CONTROL_MIN));
        }
    }
}
