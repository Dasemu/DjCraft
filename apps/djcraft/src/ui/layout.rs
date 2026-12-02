//! Adaptive layout: how the window's space is shared, as functions of the available size and
//! the theme's size tokens (`theme::Tokens`), so the panels draw what fits instead of assuming
//! one window size.
//!
//! - The supported window is [`MIN_WINDOW_W`]×[`MIN_WINDOW_H`] points up to 4K. Below it the decks
//!   area scrolls rather than clips (`ui::central_area`).
//! - Decks and mixer share the width by priority ([`columns`]): each deck keeps
//!   `size.deck_min_w`, the mixer keeps its narrowest strips, then the mixer grows to its own width
//!   (`size.mixer_2` / `size.mixer_4`) and the decks take the rest.
//! - The library takes the height its splitter asked for, within what leaves the decks their
//!   minimum ([`library_height`]).
//! - In a deck ([`deck_plan`]) the rows under the transport collapse when the panel is short, in
//!   the order of [`Section::COLLAPSE_ORDER`]; collapsed rows stay one click (or key) away on the
//!   deck's section tabs. The waveform takes the height the rows leave.
//!
//! Everything here is in points: the interface scale (egui's zoom) multiplies it all.

use super::theme::Tokens;
use djcraft_engine::NUM_DECKS;
use djcraft_session::config::{UI_SCALE_MAX, UI_SCALE_MIN, UI_SCALE_STEP};

/// Narrowest supported window, in points.
pub const MIN_WINDOW_W: f32 = 1024.0;
/// Shortest supported window, in points.
pub const MIN_WINDOW_H: f32 = 640.0;
/// Smallest window, in points, in which four decks fit without the decks area scrolling.
pub const MIN_WINDOW_FOUR_DECKS: (f32, f32) = (1280.0, 800.0);

/// The smallest window (points) that shows `decks` decks without scrolling.
pub fn min_window(decks: usize) -> (f32, f32) {
    if decks == 4 {
        MIN_WINDOW_FOUR_DECKS
    } else {
        (MIN_WINDOW_W, MIN_WINDOW_H)
    }
}

/// The interface scale to use for a setting (out-of-range or broken values from a hand-edited
/// settings file are brought into the supported range).
pub fn clamp_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX)
    } else {
        1.0
    }
}

/// The scale one step up (`steps` > 0) or down from `scale`, on the grid of
/// `UI_SCALE_STEP`, within the supported range.
pub fn step_scale(scale: f32, steps: i32) -> f32 {
    let grid = (clamp_scale(scale) / UI_SCALE_STEP).round();
    let next = (grid + steps as f32) * UI_SCALE_STEP;
    // Two decimals, so the saved setting reads 1.1 and not 1.1000001.
    clamp_scale((next * 100.0).round() / 100.0)
}

/// Horizontal gap the decks area leaves between and around its three columns.
fn column_gaps(t: &Tokens) -> f32 {
    4.0 * t.space_item_x
}

/// Width of a panel frame's border and margin on both sides.
pub fn frame_overhead(t: &Tokens) -> f32 {
    2.0 * (f32::from(t.margin_panel) + t.stroke_thin)
}

/// Widths of one deck column and of the mixer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    pub deck_w: f32,
    pub mixer_w: f32,
}

/// Narrowest mixer for `decks` channel strips.
pub fn mixer_min_w(decks: usize, t: &Tokens) -> f32 {
    let n = decks.max(1) as f32;
    n * t.mixer_strip_min + (n - 1.0) * t.space_md + frame_overhead(t)
}

/// How the decks area's `width` is shared: decks keep their minimum, the mixer its narrowest
/// strips; the mixer then grows to its preferred width and the decks take what is left.
pub fn columns(width: f32, decks: usize, t: &Tokens) -> Columns {
    let preferred = if decks == 4 { t.mixer_4 } else { t.mixer_2 };
    let mixer_min = mixer_min_w(decks, t).min(preferred);
    let avail = (width - column_gaps(t)).max(0.0);
    let mixer_w = (avail - 2.0 * t.deck_min_w).clamp(mixer_min, preferred.max(mixer_min));
    let deck_w = ((avail - mixer_w) / 2.0).max(t.deck_min_w);
    Columns { deck_w, mixer_w }
}

/// Smallest decks area (width, height) that needs no scrolling, for decks that need at least
/// `deck_min` points of height (`size.deck_min_h`, or more as measured by [`LayoutView::deck_need`]).
pub fn min_decks_area(decks: usize, t: &Tokens, deck_min: f32) -> (f32, f32) {
    let rows = if decks == 4 { 2.0 } else { 1.0 };
    let deck_min = deck_min.max(t.deck_min_h);
    let w = 2.0 * t.deck_min_w
        + mixer_min_w(decks, t).min(if decks == 4 { t.mixer_4 } else { t.mixer_2 })
        + column_gaps(t);
    let h = (rows * deck_min + (rows - 1.0) * t.space_md).max(mixer_min_h(decks, t, MixerMode::Short));
    (w, h)
}

/// The library's height: what its splitter asked for (`wanted`), at least `size.library_min`, and
/// no more than leaves the decks their minimum in `avail_h` (the height between the bars).
pub fn library_height(avail_h: f32, wanted: f32, decks: usize, t: &Tokens, deck_min: f32) -> f32 {
    let wanted = if wanted.is_finite() { wanted } else { t.library_h };
    let (_, decks_h) = min_decks_area(decks, t, deck_min);
    let most = (avail_h - decks_h - 2.0 * f32::from(t.margin_panel)).max(t.library_min);
    wanted.clamp(t.library_min, most)
}

/// The rows of a deck under its transport row, most important first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Pads,
    Loops,
    Grid,
    Fx,
    Stems,
}

impl Section {
    /// Priority order: a short deck shows the first rows that fit.
    pub const ALL: [Section; 5] = [Section::Pads, Section::Loops, Section::Grid, Section::Fx, Section::Stems];
    /// The order rows collapse in as the deck gets shorter (the reverse of the priority).
    #[cfg(test)]
    pub const COLLAPSE_ORDER: [Section; 5] =
        [Section::Stems, Section::Fx, Section::Grid, Section::Loops, Section::Pads];

    pub fn index(self) -> usize {
        self as usize
    }

    /// The id automation uses (`ui.deck.section`).
    pub fn id(self) -> &'static str {
        match self {
            Section::Pads => "pads",
            Section::Loops => "loops",
            Section::Grid => "grid",
            Section::Fx => "fx",
            Section::Stems => "stems",
        }
    }

    pub fn from_id(id: &str) -> Option<Section> {
        Section::ALL.into_iter().find(|s| s.id() == id)
    }
}

/// What a deck panel has to lay out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeckInput {
    /// The panel's outer height and width.
    pub height: f32,
    pub width: f32,
    /// Height of the header and the video preview (measured at the last frame).
    pub top_h: f32,
    /// Height of the transport row (measured).
    pub transport_h: f32,
    /// Height of the section tabs row (measured).
    pub tabs_h: f32,
    /// Which sections have something to show (FX and grid follow their toggles, stems need a
    /// track with stems on), by `Section::index`.
    pub wanted: [bool; 5],
    /// Height of each section's row (measured, or estimated before it was first drawn).
    pub row_h: [f32; 5],
    /// The section the user asked to see (a tab, or the FX / GRID toggle just turned on): it
    /// comes first after the transport.
    pub pinned: Option<Section>,
}

/// How a deck panel is laid out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeckPlan {
    /// Compact sizes (short panels: the 4-deck view, short windows).
    pub compact: bool,
    pub wave_h: f32,
    pub overview_h: f32,
    /// Height of the control area under the overview (jog, rows, tempo column).
    pub controls_h: f32,
    pub jog: f32,
    /// Width of the middle column (transport and section rows).
    pub rows_w: f32,
    /// Which sections are drawn, by `Section::index`.
    pub shown: [bool; 5],
    /// The section tabs are drawn: some wanted section did not fit.
    pub tabs: bool,
    /// The shortest panel this deck's content fits (waveform at its floor, the transport, the
    /// tabs and one row, the tempo column): below it the decks area scrolls.
    pub min_h: f32,
}

impl DeckPlan {
    pub fn shows(&self, s: Section) -> bool {
        self.shown[s.index()]
    }
}

/// Lays out one deck panel: picks the sections that fit (in priority order, the pinned one
/// first), gives the waveform the height they leave between its minimum and, once the controls
/// reach `size.controls_max`, everything beyond, and sizes the jog wheel to what is left.
pub fn deck_plan(inp: &DeckInput, t: &Tokens) -> DeckPlan {
    let compact = inp.height < t.deck_compact_h;
    let inner_h = (inp.height - frame_overhead(t)).max(0.0);
    let inner_w = (inp.width - frame_overhead(t)).max(0.0);
    let overview_h = if compact { t.overview_compact_h } else { t.overview_h };
    let wave_min = if compact { t.wave_compact } else { t.wave_min };
    let wave_pref =
        if compact { t.wave_compact } else { (inp.height * t.wave_share).clamp(t.wave_min, t.wave_max) };
    // The header (measured with its item gap), the overview and the gap above the controls, and
    // egui's item gap after the waveform and the overview.
    let fixed = inp.top_h + overview_h + t.space_sm + 2.0 * t.space_item_y;
    let room = (inner_h - fixed - wave_min).max(0.0);

    let gap = t.space_sm + t.space_item_y;
    let order: Vec<Section> = inp
        .pinned
        .into_iter()
        .chain(Section::ALL.into_iter().filter(|s| Some(*s) != inp.pinned))
        .filter(|s| inp.wanted[s.index()])
        .collect();
    // The rows that fit, in order, stopping at the first that does not: rows collapse strictly in
    // the reverse of the priority order (the pinned row first of all).
    // The first row (the pinned one, else pads) always shows: a deck never has only its
    // transport.
    let pick = |budget: f32| {
        let mut shown = [false; 5];
        let mut used = inp.transport_h;
        for (i, s) in order.iter().enumerate() {
            let cost = inp.row_h[s.index()] + gap;
            if i > 0 && used + cost > budget {
                break;
            }
            used += cost;
            shown[s.index()] = true;
        }
        (shown, used)
    };
    let (mut shown, mut used) = pick(room);
    let all = order.iter().all(|s| shown[s.index()]);
    let tabs = !all;
    if tabs {
        (shown, used) = pick(room - inp.tabs_h - gap);
        used += inp.tabs_h + gap;
    }

    // The tempo column (readout, fader, range, key) needs its own height beside the rows.
    let used = used.max(tempo_column_min(t));
    let spare = inner_h - fixed;
    let (wave_h, controls_h) = if spare - wave_pref >= used {
        let controls = (spare - wave_pref).min(t.controls_max.max(used));
        (spare - controls, controls)
    } else {
        // Short of room even for the transport and the tabs: the waveform gives way down to half
        // its compact height.
        let wave = (spare - used).max(wave_min.min(spare - used).max(0.5 * t.wave_compact));
        (wave, (spare - wave).max(0.0))
    };

    // The jog wheel: as tall as the controls allow (compact: its compact size), within its
    // range, leaving `size.deck_rows_w` beside it; never taller than the control area, and never
    // so wide the rows get less than the tempo column's width.
    let by_height = if compact { t.jog_compact } else { controls_h - t.space_lg };
    let by_width = inner_w - t.deck_rows_w;
    let hard = (inner_w - 2.0 * t.tempo_w - 3.0 * t.space_md).max(0.0);
    // On a narrow deck the jog gives way below its minimum, to a quarter of the width.
    let floor = t.jog_min.min(0.25 * inner_w);
    let jog = by_height.min(t.jog_max).min(by_width).max(floor).min(controls_h).min(hard).max(0.0);
    let rows_w = (inner_w - jog - t.tempo_w - t.space_md - 2.0 * t.space_item_x).max(t.tempo_w);
    let first = order.first().map_or(0.0, |s| inp.row_h[s.index()] + gap);
    let least = (inp.transport_h + first + if order.len() > 1 { inp.tabs_h + gap } else { 0.0 })
        .max(tempo_column_min(t));
    // (One spacing step of slack for rounding and the rows' own item gaps.)
    let min_h = frame_overhead(t) + fixed + 0.5 * t.wave_compact + least + t.space_md;
    DeckPlan { compact, wave_h, overview_h, controls_h, jog, rows_w, shown, tabs, min_h }
}

/// Height of the tempo column without its fader: readout, range button, key knob and gaps.
pub fn tempo_column_fixed(t: &Tokens) -> f32 {
    t.interact_h + t.control_height + t.knob_sm + t.font_small + t.space_sm + 3.0 * t.space_item_y
}

/// Shortest tempo column (its fader two handles tall).
pub fn tempo_column_min(t: &Tokens) -> f32 {
    tempo_column_fixed(t) + 2.0 * t.fader_handle
}

/// Estimated height of a wrapped row last measured `h` high at width `w_then`, now at `w_now`:
/// fewer lines when the row got wider (it shows again when it fits), the measurement otherwise.
pub fn rewrap(h: f32, w_then: f32, w_now: f32, line: f32) -> f32 {
    if w_then > 0.0 && w_now >= w_then * 1.01 && line > 0.0 {
        let lines = (h / line.max(1.0)).round().max(1.0);
        let now = (lines * w_then.max(1.0) / w_now.max(1.0)).ceil().max(1.0);
        h * now / lines
    } else {
        h
    }
}

/// How the mixer's channel strips are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerMode {
    /// Large knobs in one column.
    Full,
    /// Small knobs, two to a row where the strip is wide enough.
    Short,
}

/// Height a mixer needs besides its faders.
pub fn mixer_fixed_h(mode: MixerMode, two_columns: bool, t: &Tokens) -> f32 {
    let label = t.font_small + t.space_sm;
    let (knob, rows) = match mode {
        MixerMode::Full => (t.knob_lg, 5.0),
        MixerMode::Short => (t.knob_sm, if two_columns { 3.0 } else { 5.0 }),
    };
    let items = rows + 4.0;
    let strip =
        t.interact_h + rows * (knob + label) + t.control_height + t.interact_h + items * t.space_item_y;
    let footer = t.space_sm + t.crossfader_h + t.interact_h + 2.0 * t.space_item_y;
    strip + footer + frame_overhead(t)
}

/// Shortest mixer (short mode, shortest faders).
pub fn mixer_min_h(decks: usize, t: &Tokens, mode: MixerMode) -> f32 {
    let two = strip_two_columns(columns(f32::MAX / 4.0, decks, t).mixer_w, decks, t);
    mixer_fixed_h(mode, two, t) + t.fader_min
}

/// Whether a strip in a mixer `mixer_w` wide fits two small knobs side by side.
pub fn strip_two_columns(mixer_w: f32, decks: usize, t: &Tokens) -> bool {
    let n = decks.max(1) as f32;
    let strip = (mixer_w - frame_overhead(t) - (n - 1.0) * t.space_md) / n;
    strip >= 2.0 * t.knob_cell.max(t.knob_sm) + t.space_item_x
}

/// The mixer layout for a panel `height` high and `width` wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixerPlan {
    pub mode: MixerMode,
    pub knob: f32,
    pub two_columns: bool,
    pub fader_h: f32,
}

pub fn mixer_plan(height: f32, width: f32, decks: usize, t: &Tokens) -> MixerPlan {
    let full = mixer_fixed_h(MixerMode::Full, false, t);
    if height - full >= t.fader_min {
        return MixerPlan {
            mode: MixerMode::Full,
            knob: t.knob_lg,
            two_columns: false,
            fader_h: height - full,
        };
    }
    let two = strip_two_columns(width, decks, t);
    let short = mixer_fixed_h(MixerMode::Short, two, t);
    MixerPlan {
        mode: MixerMode::Short,
        knob: t.knob_sm,
        two_columns: two,
        fader_h: (height - short).max(t.fader_min),
    }
}

/// Measurements of the last frame the layout uses (one frame late, settled by a repaint).
#[derive(Debug, Clone)]
pub struct LayoutView {
    /// Per deck: the header and preview height.
    pub top_h: [f32; NUM_DECKS],
    /// Per deck: transport row height.
    pub transport_h: [f32; NUM_DECKS],
    /// Per deck: section tabs height.
    pub tabs_h: [f32; NUM_DECKS],
    /// Per deck and section: (height, width it was measured at).
    pub rows: [[(f32, f32); 5]; NUM_DECKS],
    /// Per deck: the pinned section.
    pub pinned: [Option<Section>; NUM_DECKS],
    /// Per deck: width of the header's readouts (time, BPM, key).
    pub readouts_w: [f32; NUM_DECKS],
    /// Top bar: width of the left group and of the right group.
    pub top_left_w: f32,
    pub top_right_w: f32,
    /// The library height being dragged (saved when the drag ends).
    pub library_drag: Option<f32>,
    /// Per deck: the shortest panel its content fits (`DeckPlan::min_h`, last frame).
    pub deck_min_h: [f32; NUM_DECKS],
    /// The decks area was too small for its minimum and scrolls (last frame).
    pub decks_scrolled: bool,
    /// Library toolbar: width of the search group and of the file buttons.
    pub library_left_w: f32,
    pub library_right_w: f32,
}

impl Default for LayoutView {
    fn default() -> Self {
        LayoutView {
            top_h: [0.0; NUM_DECKS],
            transport_h: [0.0; NUM_DECKS],
            tabs_h: [0.0; NUM_DECKS],
            rows: [[(0.0, 0.0); 5]; NUM_DECKS],
            pinned: [None; NUM_DECKS],
            readouts_w: [0.0; NUM_DECKS],
            top_left_w: 0.0,
            top_right_w: 0.0,
            library_drag: None,
            deck_min_h: [0.0; NUM_DECKS],
            decks_scrolled: false,
            library_left_w: 0.0,
            library_right_w: 0.0,
        }
    }
}

impl LayoutView {
    /// The height the shortest visible deck needs (the largest of the decks' measured needs).
    pub fn deck_need(&self, decks: usize) -> f32 {
        self.deck_min_h.iter().take(decks).fold(0.0, |a, b| a.max(*b))
    }

    /// Height of `s` on deck `d` at row width `w`, or `estimate` when it was never drawn.
    pub fn row_h(&self, d: usize, s: Section, w: f32, estimate: f32, line: f32) -> f32 {
        match self.rows.get(d).map(|r| r[s.index()]) {
            Some((h, w_then)) if h > 0.0 => rewrap(h, w_then, w, line),
            _ => estimate,
        }
    }

    /// Records a measured row; true when it changed (the layout then needs another frame).
    pub fn measure(&mut self, d: usize, s: Section, h: f32, w: f32) -> bool {
        let Some(slot) = self.rows.get_mut(d).map(|r| &mut r[s.index()]) else { return false };
        let changed = (slot.0 - h).abs() > 0.5;
        *slot = (h, w);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Tokens {
        Tokens::dark()
    }

    #[test]
    fn columns_fill_the_width_and_give_way_by_priority() {
        let t = t();
        for decks in [2, 4] {
            let mut last: Option<Columns> = None;
            for w in (900..4000).step_by(50) {
                let w = w as f32;
                let c = columns(w, decks, &t);
                let used = 2.0 * c.deck_w + c.mixer_w + column_gaps(&t);
                assert!(c.deck_w >= t.deck_min_w && c.mixer_w >= mixer_min_w(decks, &t).min(t.mixer_4));
                if w >= min_decks_area(decks, &t, 0.0).0 {
                    assert!(used <= w + 0.5, "{decks} decks at {w}: {c:?} overflows");
                    assert!(used >= w - 1.0, "{decks} decks at {w}: {c:?} leaves dead space");
                }
                if let Some(l) = last {
                    assert!(
                        c.deck_w >= l.deck_w && c.mixer_w >= l.mixer_w,
                        "nothing shrinks as the window grows"
                    );
                }
                last = Some(c);
            }
            // A narrow window takes width from the mixer before the decks go below their minimum.
            let narrow = columns(MIN_WINDOW_W, decks, &t);
            let wide = columns(2000.0, decks, &t);
            assert!(narrow.mixer_w <= wide.mixer_w);
        }
    }

    #[test]
    fn library_keeps_its_minimum_and_leaves_the_decks_theirs() {
        let t = t();
        for decks in [2, 4] {
            let (_, decks_min) = min_decks_area(decks, &t, 0.0);
            for avail in [400.0, 560.0, 800.0, 1400.0, 2000.0] {
                for wanted in [0.0, 120.0, 300.0, 900.0, 5000.0, f32::NAN] {
                    let h = library_height(avail, wanted, decks, &t, 0.0);
                    assert!(h >= t.library_min, "{h}");
                    if avail - h - decks_min < -1.0 {
                        assert!((h - t.library_min).abs() < 0.01, "only the minimum when space is short");
                    }
                }
            }
            // At the minimum window the library leaves the decks their minimum height.
            let avail = min_window(decks).1 - 80.0;
            assert!(avail - library_height(avail, t.library_h, decks, &t, 0.0) >= decks_min - 1.0);
        }
    }

    fn input(height: f32, width: f32) -> DeckInput {
        let t = t();
        DeckInput {
            height,
            width,
            top_h: 26.0,
            transport_h: t.transport_h,
            tabs_h: t.control_height,
            wanted: [true; 5],
            row_h: [t.pad_h, t.control_height, 2.0 * t.control_height, 90.0, 44.0],
            pinned: None,
        }
    }

    #[test]
    fn rows_collapse_in_the_defined_order_and_the_tabs_appear_with_the_first() {
        let t = t();
        let mut seen_collapsed: Vec<Section> = Vec::new();
        let mut h = 900.0;
        while h > 160.0 {
            let p = deck_plan(&input(h, 650.0), &t);
            let collapsed: Vec<Section> =
                Section::COLLAPSE_ORDER.into_iter().filter(|s| !p.shows(*s)).collect();
            // What collapsed at a taller size stays collapsed, and the collapsed rows are always
            // the first ones of the collapse order.
            for s in &seen_collapsed {
                assert!(collapsed.contains(s), "{s:?} came back at {h}");
            }
            assert_eq!(collapsed, Section::COLLAPSE_ORDER[..collapsed.len()].to_vec(), "{h}");
            assert_eq!(p.tabs, !collapsed.is_empty(), "tabs exactly when something is collapsed ({h})");
            seen_collapsed = collapsed;
            h -= 10.0;
        }
        assert!(seen_collapsed.contains(&Section::Stems) && seen_collapsed.contains(&Section::Fx));
        // The first to go is the stem strip.
        let mut h = 900.0;
        loop {
            let p = deck_plan(&input(h, 650.0), &t);
            if p.tabs {
                assert!(!p.shows(Section::Stems), "stems collapse first");
                break;
            }
            h -= 5.0;
        }
    }

    #[test]
    fn a_pinned_section_is_shown_before_the_others() {
        let t = t();
        let mut i = input(300.0, 650.0);
        let p = deck_plan(&i, &t);
        assert!(p.tabs && !p.shows(Section::Fx));
        i.pinned = Some(Section::Fx);
        let p = deck_plan(&i, &t);
        assert!(p.shows(Section::Fx), "the pinned FX row shows");
    }

    #[test]
    fn the_waveform_takes_the_spare_height_and_the_plan_fits_the_panel() {
        let t = t();
        for h in (200..1400).step_by(20) {
            let h = h as f32;
            let i = input(h, 650.0);
            let p = deck_plan(&i, &t);
            let total = i.top_h + p.wave_h + p.overview_h + p.controls_h + t.space_sm + 2.0 * t.space_item_y;
            assert!(total <= h - frame_overhead(&t) + 0.5, "{h}: {p:?} does not fit");
            assert!(p.wave_h >= 0.5 * t.wave_compact - 0.01, "{h}: the waveform keeps a minimum");
            assert!(p.jog <= p.controls_h + 0.01, "the jog fits the control area");
        }
        let tall = deck_plan(&input(1300.0, 1200.0), &t);
        assert!(tall.wave_h > t.wave_max, "a tall deck gives the waveform more than its usual maximum");
    }

    #[test]
    fn the_jog_and_rows_share_the_width() {
        let t = t();
        for w in (250..1400).step_by(25) {
            let w = w as f32;
            let p = deck_plan(&input(620.0, w), &t);
            let used = p.jog + p.rows_w + t.tempo_w + t.space_md + 2.0 * t.space_item_x;
            assert!(used <= w - frame_overhead(&t) + 0.5 || p.rows_w <= t.tempo_w + 0.5, "{w}: {p:?}");
        }
    }

    #[test]
    fn a_wrapped_row_gets_shorter_when_wider() {
        assert_eq!(rewrap(44.0, 300.0, 200.0, 22.0), 44.0);
        assert!(rewrap(44.0, 200.0, 420.0, 22.0) < 44.0);
        assert!(rewrap(22.0, 200.0, 420.0, 22.0) >= 22.0 - 0.01);
    }

    #[test]
    fn the_mixer_shortens_its_knobs_before_its_faders_get_too_short() {
        let t = t();
        let tall = mixer_plan(620.0, t.mixer_2, 2, &t);
        assert_eq!(tall.mode, MixerMode::Full);
        let short = mixer_plan(380.0, t.mixer_4, 4, &t);
        assert_eq!(short.mode, MixerMode::Short);
        assert!(short.fader_h >= t.fader_min);
        assert!(mixer_fixed_h(MixerMode::Short, true, &t) < mixer_fixed_h(MixerMode::Full, false, &t));
    }

    #[test]
    fn scale_steps_stay_in_range_and_on_the_grid() {
        assert_eq!(step_scale(1.0, 1), 1.1);
        assert_eq!(step_scale(1.0, -1), 0.9);
        assert_eq!(step_scale(UI_SCALE_MAX, 1), UI_SCALE_MAX);
        assert_eq!(step_scale(UI_SCALE_MIN, -3), UI_SCALE_MIN);
        assert_eq!(clamp_scale(f32::NAN), 1.0);
        assert_eq!(clamp_scale(100.0), UI_SCALE_MAX);
    }

    /// The largest and smallest sizes a theme file may set still give a finite plan inside the
    /// panel (hostile themes cannot make the layout panic or overflow its numbers).
    #[test]
    fn extreme_token_values_give_finite_plans() {
        use super::super::theme::{Kind, TOKEN_TABLE};
        for pick_hi in [false, true] {
            let mut t = Tokens::dark();
            for info in TOKEN_TABLE.iter().filter(|i| i.kind == Kind::Length) {
                let v = if pick_hi { info.range.1 } else { info.range.0 };
                let _ = t.set(info.name, &toml::Value::Float(f64::from(v)));
            }
            for (w, h) in [(MIN_WINDOW_W, MIN_WINDOW_H), (3840.0, 2160.0), (10.0, 10.0)] {
                for decks in [2, 4] {
                    let c = columns(w, decks, &t);
                    assert!(c.deck_w.is_finite() && c.mixer_w.is_finite());
                    let lib = library_height(h, t.library_h, decks, &t, 0.0);
                    assert!(lib.is_finite());
                    let mut i = input(h / 2.0, c.deck_w);
                    i.row_h = [t.pad_h, t.control_height, 2.0 * t.control_height, 90.0, 44.0];
                    let p = deck_plan(&i, &t);
                    for v in [p.wave_h, p.controls_h, p.jog, p.rows_w] {
                        assert!(v.is_finite() && v >= 0.0, "{p:?}");
                    }
                    let m = mixer_plan(h / 2.0, c.mixer_w, decks, &t);
                    assert!(m.fader_h.is_finite() && m.fader_h > 0.0);
                }
            }
        }
    }
}
