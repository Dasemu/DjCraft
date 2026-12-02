//! Theme tokens: every colour and recurring size of the UI, the active-theme accessor and the
//! mapping onto egui's `Visuals`.
//!
//! New UI code fetches a colour or size with `theme::tokens().<name>` (for example
//! `theme::tokens().accent` or `theme::tokens().radius_md`) and never writes a colour literal
//! (a test scans `ui/` for them). The dark theme below is the default; the other built-in themes
//! and user themes are TOML files over it (see `theme_format` and `docs/THEMES.md`).
//!
//! Token names in the files follow the suite's `craft-design-theme` groups (`surface.*`, `text.*`,
//! `line.*`, `state.*`, `accent.*`, `status.*`) so a later move onto the shared theme crate is a
//! rename. The app-specific groups (`deck.*`, `pad.*`, `wave.*`, `meter.*`, `knob.*`, `jog.*`,
//! `dvs.*`, `broadcast.*`) have no suite counterpart.

use egui::{Color32, CornerRadius, Stroke, Visuals};
use std::sync::{OnceLock, PoisonError, RwLock};

/// Kind of a token, for the file format and the documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An opaque sRGB colour, written `"#rrggbb"`.
    Colour,
    /// A whole number of points (corner radii, margins).
    Int,
    /// A length in points (font sizes, spacing, control heights).
    Length,
    /// A font family: `"proportional"` or `"monospace"`.
    Family,
}

/// One entry of the token table: what the docs and the file format are generated from.
#[derive(Debug, Clone, Copy)]
pub struct TokenInfo {
    /// File name, `group.name`.
    pub name: &'static str,
    pub kind: Kind,
    /// Value in the default (dark) theme, as written in a file.
    pub default: &'static str,
    /// Allowed range for `Int` and `Length` tokens, `(0, 0)` for colours.
    pub range: (f32, f32),
    pub doc: &'static str,
}

macro_rules! define_tokens {
    (
        colours { $( $cf:ident : $cn:literal = $cv:literal, $cdoc:literal; )* }
        ints { $( $if_:ident : $in_:literal = $iv:literal, $idoc:literal; )* }
        lengths { $( $lf:ident : $ln:literal = $lv:literal [$llo:literal, $lhi:literal], $ldoc:literal; )* }
        families { $( $ff:ident : $fname:literal = $fv:literal, $fdoc:literal; )* }
    ) => {
        /// Every colour and size the UI draws with. `Default` is the dark theme.
        #[derive(Debug, Clone, PartialEq)]
        pub struct Tokens {
            /// Dark base (egui `Visuals::dark`) or light base (`Visuals::light`).
            pub dark: bool,
            $( #[doc = $cdoc] pub $cf: Color32, )*
            $( #[doc = $idoc] pub $if_: u8, )*
            $( #[doc = $ldoc] pub $lf: f32, )*
            $( #[doc = $fdoc] pub $ff: egui::FontFamily, )*
        }

        /// The token table, in documentation order.
        pub const TOKEN_TABLE: &[TokenInfo] = &[
            $( TokenInfo { name: $cn, kind: Kind::Colour, default: $cv, range: (0.0, 0.0), doc: $cdoc }, )*
            $( TokenInfo { name: $in_, kind: Kind::Int, default: stringify!($iv), range: (0.0, MAX_INT as f32), doc: $idoc }, )*
            $( TokenInfo { name: $ln, kind: Kind::Length, default: stringify!($lv), range: ($llo, $lhi), doc: $ldoc }, )*
            $( TokenInfo { name: $fname, kind: Kind::Family, default: $fv, range: (0.0, 0.0), doc: $fdoc }, )*
        ];

        impl Tokens {
            /// The default dark theme.
            pub fn dark() -> Tokens {
                Tokens {
                    dark: true,
                    $( $cf: parse_hex($cv).unwrap_or(Color32::PLACEHOLDER), )*
                    $( $if_: $iv, )*
                    $( $lf: $lv, )*
                    $( $ff: family_of($fv).unwrap_or(egui::FontFamily::Proportional), )*
                }
            }

            /// Sets one token by its file name from a TOML value; the error says what is wrong.
            pub fn set(&mut self, name: &str, value: &toml::Value) -> Result<(), String> {
                match name {
                    $( $cn => self.$cf = colour_value(name, value)?, )*
                    $( $in_ => self.$if_ = int_value(name, value)?, )*
                    $( $ln => self.$lf = length_value(name, value, $llo, $lhi)?, )*
                    $( $fname => self.$ff = family_value(name, value)?, )*
                    _ => return Err(format!("unknown token `{name}`")),
                }
                Ok(())
            }

            /// The token's value as written in a file.
            pub fn get(&self, name: &str) -> Option<toml::Value> {
                Some(match name {
                    $( $cn => toml::Value::String(hex(self.$cf)), )*
                    $( $in_ => toml::Value::Integer(i64::from(self.$if_)), )*
                    $( $ln => toml::Value::Float(f64::from(self.$lf)), )*
                    $( $fname => toml::Value::String(family_name(&self.$ff).to_string()), )*
                    _ => return None,
                })
            }
        }
    };
}

/// Largest value of an integer token.
pub const MAX_INT: u8 = 64;

define_tokens! {
    colours {
        bg: "surface.background" = "#121317", "Window background behind the panels.";
        panel: "surface.panel" = "#1b1d23", "Panels, windows and the browser.";
        panel_light: "surface.raised" = "#262931", "Raised controls: buttons, knob faces, fader handles.";
        well: "surface.sunken" = "#0c0d10", "Recessed tracks: meters, faders, text inputs.";
        striped: "surface.striped" = "#1f2128", "Alternate list rows.";
        border: "line.border" = "#60687c", "Panel and handle borders.";
        control_edge: "line.control_edge" = "#60687c", "Edge of buttons and other controls (drawn when `stroke.control` is above 0).";
        text: "text.normal" = "#e6e8ee", "Body text.";
        dim: "text.muted" = "#8a909e", "Secondary text and labels.";
        text_strong: "text.strong" = "#ffffff", "Text on neutral raised fills that must stand out.";
        on_accent: "text.on_accent" = "#000000", "Dark text for lit toggles, pads and bright fills (the UI picks whichever of this and `text.on_danger` contrasts more).";
        on_danger: "text.on_danger" = "#ffffff", "Light text for dark fills such as REC, CLIP and broadcast error (see `text.on_accent`).";
        accent: "accent.solid" = "#2fb7f5", "Accent: selection, active toggles, knob arcs, logo.";
        hover: "state.hover" = "#323640", "Hovered control fill.";
        selected: "state.selected" = "#1f4e6b", "Selected text and row fill.";
        good: "status.good" = "#4cd964", "Good or active: loop, live, signal present.";
        warn: "status.warn" = "#f5c12f", "Warning, cue, hint.";
        bad: "status.bad" = "#f63d39", "Error, recording, signal lost.";
        deck_a: "deck.a" = "#2fb7f5", "Deck A accent.";
        deck_b: "deck.b" = "#ff7a2f", "Deck B accent.";
        deck_c: "deck.c" = "#5fd97a", "Deck C accent.";
        deck_d: "deck.d" = "#d95fe0", "Deck D accent.";
        pad_1: "pad.1" = "#e53935", "Hot cue pad 1.";
        pad_2: "pad.2" = "#ff8f00", "Hot cue pad 2.";
        pad_3: "pad.3" = "#fdd835", "Hot cue pad 3.";
        pad_4: "pad.4" = "#43a047", "Hot cue pad 4.";
        pad_5: "pad.5" = "#00acc1", "Hot cue pad 5.";
        pad_6: "pad.6" = "#1e88e5", "Hot cue pad 6.";
        pad_7: "pad.7" = "#a62ac6", "Hot cue pad 7.";
        pad_8: "pad.8" = "#ec407a", "Hot cue pad 8.";
        wave_bg: "wave.background" = "#0b0c10", "Waveform background.";
        wave_low: "wave.low" = "#2a5cd6", "Waveform low band.";
        wave_mid: "wave.mid" = "#e88a2e", "Waveform mid band.";
        wave_high: "wave.high" = "#f2f4f8", "Waveform high band.";
        wave_beat: "wave.beat_line" = "#ffffff", "Beat grid lines (drawn translucent).";
        wave_slip: "wave.slip_line" = "#ffffff", "Slip position line (drawn translucent).";
        wave_scrim: "wave.scrim" = "#000000", "Shading beyond the end of the track and behind cue names (drawn translucent).";
        wave_cue: "wave.cue_marker" = "#ffd600", "Main cue marker.";
        wave_loop: "wave.loop" = "#4cd964", "Loop region and saved loop shading (drawn translucent).";
        meter_low: "meter.low" = "#4cd964", "Level meter, normal range.";
        meter_mid: "meter.mid" = "#f5c12f", "Level meter, hot range.";
        meter_high: "meter.high" = "#e53935", "Level meter, clipping range.";
        knob_body: "knob.body" = "#262931", "Knob face.";
        knob_track: "knob.track" = "#262931", "Knob arc behind the value arc.";
        knob_hover: "knob.hover" = "#3a3e48", "Hovered knob face.";
        knob_pointer: "knob.pointer" = "#ffffff", "Knob pointer line.";
        jog_rim: "jog.rim" = "#202229", "Jog wheel outer disc.";
        jog_platter: "jog.platter" = "#15161b", "Jog wheel inner platter.";
        filter: "mixer.filter" = "#d95fe0", "Mixer filter knob arc.";
        focus_ring: "focus.ring" = "#ffffff", "Outline of the hovered or selected pad and control.";
        dvs_relative: "dvs.relative" = "#2fb7f5", "Timecode control in relative mode.";
        dvs_absolute: "dvs.absolute" = "#3ddc97", "Timecode control in absolute mode (following the needle position).";
        dvs_through: "dvs.through" = "#f5c12f", "Timecode control passing the input through.";
        dvs_signal: "dvs.signal" = "#4cd964", "Timecode signal present.";
        dvs_lost: "dvs.lost" = "#e53935", "Timecode signal lost.";
        broadcast_idle: "broadcast.idle" = "#262931", "Broadcast badge, not streaming.";
        broadcast_connecting: "broadcast.connecting" = "#f5c12f", "Broadcast badge, connecting.";
        broadcast_live: "broadcast.live" = "#4cd964", "Broadcast badge, live.";
        broadcast_error: "broadcast.error" = "#e53935", "Broadcast badge, error.";
        record_active: "record.active" = "#e53935", "Record button while recording.";
        automix_active: "automix.active" = "#4cd964", "Automix status while enabled.";
        video_bg: "video.background" = "#000000", "Video output and preview behind and around the picture (letterboxing).";
        video_caption: "video.caption" = "#ffffff", "Artist and title caption on the video output (on a translucent `video.background` band).";
    }
    ints {
        radius_xs: "radius.xs" = 2, "Corner radius of small chips and meter wells.";
        radius_sm: "radius.sm" = 3, "Corner radius of faders and overview waveform.";
        radius_md: "radius.md" = 4, "Corner radius of controls, pads and the waveform.";
        radius_lg: "radius.lg" = 6, "Corner radius of panels and windows.";
        margin_panel: "margin.panel" = 6, "Inner margin of panels.";
        margin_tight: "margin.tight" = 4, "Inner margin of small frames.";
        margin_bar_x: "margin.bar_x" = 10, "Horizontal inner margin of the top and status bars.";
        margin_bar_y: "margin.bar_y" = 4, "Vertical inner margin of the top bar.";
        margin_status_y: "margin.status_y" = 2, "Vertical inner margin of the status bar.";
    }
    lengths {
        font_tiny: "font.tiny" = 9.0 [6.0, 48.0], "Marker labels.";
        font_small: "font.small" = 10.0 [6.0, 48.0], "Knob labels, fader legends, small menus.";
        font_body: "font.body" = 11.0 [6.0, 48.0], "Pad and toggle labels, list captions.";
        font_list: "font.list" = 12.0 [6.0, 48.0], "List rows.";
        font_label: "font.label" = 13.0 [6.0, 48.0], "Deck name, transport button labels.";
        font_title: "font.title" = 14.0 [6.0, 48.0], "Track title.";
        font_readout: "font.readout" = 16.0 [6.0, 48.0], "Time and tempo readouts.";
        font_display: "font.display" = 22.0 [6.0, 64.0], "Logo.";
        font_hero: "font.hero" = 24.0 [6.0, 64.0], "About box title.";
        space_item_x: "space.item_x" = 6.0 [0.0, 32.0], "Horizontal gap between widgets.";
        space_item_y: "space.item_y" = 4.0 [0.0, 32.0], "Vertical gap between widgets.";
        space_button_x: "space.button_x" = 8.0 [0.0, 32.0], "Horizontal button padding.";
        space_button_y: "space.button_y" = 4.0 [0.0, 32.0], "Vertical button padding.";
        control_height: "control.height" = 22.0 [12.0, 64.0], "Height of toggles and loop buttons.";
        stroke_control: "stroke.control" = 0.0 [0.0, 4.0], "Width of the control edge (0 draws none).";
        // Sizes and type: the type scale of egui's own text styles, spacing steps, strokes,
        // control, panel and waveform sizes. The layout (`ui::layout`) reads them; the interface
        // scale multiplies them all (egui's zoom).
        type_small: "type.small" = 9.0 [6.0, 32.0], "Small text (`.small()`): captions, chips, small menus.";
        type_body: "type.body" = 12.5 [8.0, 32.0], "Body text of labels, lists and windows.";
        type_button: "type.button" = 12.5 [8.0, 32.0], "Text of plain buttons.";
        type_mono: "type.mono" = 12.0 [8.0, 32.0], "Monospace text (`.monospace()`): numbers and readouts.";
        type_heading: "type.heading" = 18.0 [10.0, 48.0], "Window and section headings.";
        space_xs: "space.xs" = 2.0 [0.0, 16.0], "Spacing step: hairline gaps inside dense strips.";
        space_tight: "space.tight" = 3.0 [0.0, 16.0], "Spacing step: between the buttons of dense rows (stems, grid editor).";
        space_sm: "space.sm" = 4.0 [0.0, 24.0], "Spacing step: between the rows of a deck.";
        space_md: "space.md" = 6.0 [0.0, 32.0], "Spacing step: between groups in a row, between decks.";
        space_lg: "space.lg" = 10.0 [0.0, 48.0], "Spacing step: between sections of the top bar.";
        space_xl: "space.xl" = 12.0 [0.0, 64.0], "Spacing step: around the logo.";
        stroke_thin: "stroke.thin" = 1.0 [0.5, 4.0], "Hairline: borders, the tempo centre line.";
        stroke_medium: "stroke.medium" = 2.0 [0.5, 6.0], "Standard line: the focused deck's border, markers, the knob pointer.";
        stroke_thick: "stroke.thick" = 3.0 [0.5, 8.0], "Heavy line: knob arcs, the platter marker.";
        interact_w: "size.interact_w" = 40.0 [16.0, 96.0], "Smallest width of egui's sliders and similar controls.";
        interact_h: "size.interact_h" = 18.0 [12.0, 48.0], "Smallest height of a row of plain controls.";
        transport_w: "size.transport_w" = 64.0 [32.0, 160.0], "CUE and play button width.";
        transport_h: "size.transport_h" = 34.0 [20.0, 80.0], "Transport button height.";
        transport_compact_w: "size.transport_compact_w" = 50.0 [28.0, 160.0], "Transport button width on compact decks (4-deck view, short windows).";
        transport_compact_h: "size.transport_compact_h" = 30.0 [18.0, 80.0], "Transport button height on compact decks.";
        sync_w: "size.sync_w" = 56.0 [28.0, 160.0], "SYNC button width.";
        pad_w: "size.pad_w" = 46.0 [20.0, 120.0], "Performance pad width.";
        pad_h: "size.pad_h" = 30.0 [18.0, 80.0], "Performance pad height.";
        pad_compact_w: "size.pad_compact_w" = 36.0 [18.0, 120.0], "Pad width on compact decks.";
        pad_compact_h: "size.pad_compact_h" = 24.0 [16.0, 80.0], "Pad height on compact decks.";
        pad_mode_w: "size.pad_mode_w" = 64.0 [32.0, 200.0], "Pad mode selector width.";
        pad_mode_compact_w: "size.pad_mode_compact_w" = 52.0 [32.0, 200.0], "Pad mode selector width on compact decks.";
        loop_w: "size.loop_w" = 78.0 [40.0, 200.0], "Auto loop button width.";
        knob_xs: "size.knob_xs" = 24.0 [16.0, 64.0], "Smallest knob (effect parameters).";
        knob_sm: "size.knob_sm" = 26.0 [16.0, 64.0], "Small knob (key shift, short mixer).";
        knob_md: "size.knob_md" = 28.0 [16.0, 64.0], "Medium knob (top bar, effects).";
        knob_lg: "size.knob_lg" = 34.0 [16.0, 80.0], "Large knob (mixer channel).";
        knob_cell: "size.knob_cell" = 34.0 [16.0, 96.0], "Smallest width a knob with its label takes.";
        jog_min: "size.jog_min" = 96.0 [48.0, 400.0], "Smallest jog wheel.";
        jog_max: "size.jog_max" = 220.0 [48.0, 600.0], "Largest jog wheel.";
        jog_compact: "size.jog_compact" = 110.0 [48.0, 400.0], "Jog wheel on compact decks.";
        tempo_w: "size.tempo_w" = 40.0 [32.0, 120.0], "Tempo column width (readout, fader, range, key).";
        tempo_fader_w: "size.tempo_fader_w" = 40.0 [16.0, 120.0], "Tempo fader width.";
        fader_w: "size.fader_w" = 26.0 [12.0, 64.0], "Channel fader width.";
        fader_handle: "size.fader_handle" = 14.0 [6.0, 40.0], "Fader handle height (the tempo fader's is two points less).";
        fader_min: "size.fader_min" = 80.0 [40.0, 400.0], "Shortest channel fader.";
        meter_w: "size.meter_w" = 12.0 [4.0, 40.0], "Channel meter width.";
        meter_h: "size.meter_h" = 14.0 [6.0, 40.0], "Master meter height.";
        master_meter_w: "size.master_meter_w" = 160.0 [40.0, 400.0], "Master meter width (it narrows in a narrow window).";
        crossfader_h: "size.crossfader_h" = 30.0 [16.0, 80.0], "Crossfader height.";
        wave_min: "size.wave_min" = 96.0 [32.0, 400.0], "Shortest scrolling waveform on a full-size deck.";
        wave_max: "size.wave_max" = 170.0 [48.0, 1200.0], "Tallest scrolling waveform before the controls stop growing (see `size.controls_max`).";
        wave_share: "size.wave_share" = 0.24 [0.1, 0.6], "Share of the deck height the scrolling waveform takes (between `size.wave_min` and `size.wave_max`).";
        wave_compact: "size.wave_compact" = 64.0 [24.0, 400.0], "Scrolling waveform on a compact deck.";
        overview_h: "size.overview_h" = 26.0 [10.0, 80.0], "Track overview height.";
        overview_compact_h: "size.overview_compact_h" = 18.0 [10.0, 80.0], "Track overview height on a compact deck.";
        deck_compact_h: "size.deck_compact_h" = 420.0 [200.0, 1000.0], "Decks shorter than this use the compact sizes.";
        deck_rows_w: "size.deck_rows_w" = 580.0 [200.0, 1200.0], "Width kept beside the jog wheel for the button rows and the tempo column.";
        controls_max: "size.controls_max" = 400.0 [120.0, 2000.0], "Tallest deck control area; height beyond it goes to the waveform.";
        deck_min_w: "size.deck_min_w" = 300.0 [200.0, 800.0], "Narrowest deck (the mixer gives up width first).";
        deck_min_h: "size.deck_min_h" = 240.0 [120.0, 800.0], "Shortest deck; below it the decks area scrolls.";
        mixer_2: "size.mixer_2" = 236.0 [140.0, 600.0], "Mixer width with two decks.";
        mixer_4: "size.mixer_4" = 360.0 [200.0, 800.0], "Mixer width with four decks.";
        mixer_strip_min: "size.mixer_strip_min" = 76.0 [48.0, 200.0], "Narrowest mixer channel strip.";
        sidebar_w: "size.sidebar_w" = 230.0 [120.0, 480.0], "Library sidebar width.";
        library_h: "size.library_h" = 300.0 [100.0, 1200.0], "Library height until you resize it.";
        library_min: "size.library_min" = 140.0 [80.0, 600.0], "Shortest library.";
        slider_sm: "size.slider_sm" = 34.0 [16.0, 200.0], "Short slider (stem volumes on a narrow deck).";
        slider_md: "size.slider_md" = 54.0 [16.0, 300.0], "Slider (stem volumes).";
        slider_lg: "size.slider_lg" = 110.0 [32.0, 400.0], "Long slider (stem filters).";
        fx_select_w: "size.fx_select_w" = 80.0 [40.0, 300.0], "Effect type selector width.";
        list_row: "size.list_row" = 24.0 [16.0, 80.0], "Height of a library row (24 points: the smallest target the accessibility standard asks for).";
        search_w: "size.search_w" = 260.0 [80.0, 800.0], "Library search field width.";
        col_xs: "size.col_xs" = 26.0 [12.0, 120.0], "Library column: the deck tag.";
        col_sm: "size.col_sm" = 50.0 [20.0, 200.0], "Library columns: key, time.";
        col_md: "size.col_md" = 60.0 [20.0, 240.0], "Library columns: BPM, rating.";
        field_sm: "size.field_sm" = 120.0 [40.0, 600.0], "Short text fields and combo boxes.";
        field_md: "size.field_md" = 220.0 [80.0, 800.0], "Text fields and device lists.";
        field_lg: "size.field_lg" = 300.0 [100.0, 1000.0], "Long text fields (names, descriptions, URLs).";
        combo_w: "size.combo_w" = 90.0 [40.0, 400.0], "Small combo boxes (sort order, effect type).";
        dialog_w: "size.dialog_w" = 520.0 [240.0, 1600.0], "Default width of settings windows.";
        list_h: "size.list_h" = 200.0 [60.0, 1200.0], "Tallest list inside a window before it scrolls.";
    }
    families {
        family_ui: "type.family_ui" = "proportional", "Font family of all interface text: `proportional` or `monospace`.";
        family_mono: "type.family_mono" = "monospace", "Font family of readouts and `.monospace()` text.";
    }
}

impl Default for Tokens {
    fn default() -> Tokens {
        Tokens::dark()
    }
}

/// An opaque colour from `#rgb`, `#rrggbb` or `#rrggbbff`.
pub fn parse_hex(s: &str) -> Option<Color32> {
    let digits = s.strip_prefix('#')?;
    if !digits.is_ascii() {
        return None;
    }
    let nibble = |i: usize| u8::from_str_radix(digits.get(i..i + 1)?, 16).ok();
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    match digits.len() {
        3 => Some(Color32::from_rgb(nibble(0)? * 17, nibble(1)? * 17, nibble(2)? * 17)),
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 if byte(6)? == 0xff => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        _ => None,
    }
}

/// `#rrggbb`.
pub fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

fn colour_value(name: &str, v: &toml::Value) -> Result<Color32, String> {
    let s = v.as_str().ok_or_else(|| format!("`{name}` must be a colour string like \"#1b1d23\""))?;
    parse_hex(s).ok_or_else(|| format!("`{name}`: `{}` is not an opaque colour (#rgb or #rrggbb)", clip(s)))
}

fn int_value(name: &str, v: &toml::Value) -> Result<u8, String> {
    let n = v.as_integer().ok_or_else(|| format!("`{name}` must be a whole number"))?;
    u8::try_from(n)
        .ok()
        .filter(|n| *n <= MAX_INT)
        .ok_or_else(|| format!("`{name}` must be between 0 and {MAX_INT}"))
}

fn length_value(name: &str, v: &toml::Value, lo: f32, hi: f32) -> Result<f32, String> {
    let n = match v {
        toml::Value::Float(f) => *f as f32,
        toml::Value::Integer(i) => *i as f32,
        _ => return Err(format!("`{name}` must be a number")),
    };
    if n.is_finite() && n >= lo && n <= hi {
        Ok(n)
    } else {
        Err(format!("`{name}` must be between {lo} and {hi}"))
    }
}

fn family_of(s: &str) -> Option<egui::FontFamily> {
    match s {
        "proportional" => Some(egui::FontFamily::Proportional),
        "monospace" => Some(egui::FontFamily::Monospace),
        _ => None,
    }
}

fn family_name(f: &egui::FontFamily) -> &'static str {
    match f {
        egui::FontFamily::Monospace => "monospace",
        _ => "proportional",
    }
}

fn family_value(name: &str, v: &toml::Value) -> Result<egui::FontFamily, String> {
    v.as_str()
        .and_then(family_of)
        .ok_or_else(|| format!("`{name}` must be \"proportional\" or \"monospace\""))
}

/// Token pairs whose first must not exceed the second, and why.
const ORDERED: &[(&str, &str)] = &[
    ("size.jog_min", "size.jog_max"),
    ("size.wave_min", "size.wave_max"),
    ("size.wave_compact", "size.wave_max"),
    ("size.library_min", "size.library_h"),
    ("size.pad_compact_w", "size.pad_w"),
    ("size.pad_compact_h", "size.pad_h"),
    ("size.transport_compact_h", "size.transport_h"),
    ("size.knob_sm", "size.knob_lg"),
    ("size.fader_handle", "size.fader_min"),
];

impl Tokens {
    /// Refuses a token set whose sizes contradict each other (a smallest above a largest), so a
    /// theme file cannot make a layout rule impossible.
    pub fn check_consistency(&self) -> Result<(), String> {
        for (lo, hi) in ORDERED {
            let num = |n: &str| self.get(n).and_then(|v| v.as_float());
            if let (Some(a), Some(b)) = (num(lo), num(hi)) {
                if a > b {
                    return Err(format!("`{lo}` ({a}) must not be larger than `{hi}` ({b})"));
                }
            }
        }
        Ok(())
    }
}

/// At most 24 characters of `s`, for messages about hostile input.
fn clip(s: &str) -> String {
    s.chars().take(24).collect()
}

// ---------------------------------------------------------------------------------------------
// The active theme.

/// Holds the active tokens as a `&'static` so reading costs one uncontended read lock and no
/// clone. A changed theme leaks one `Tokens` (about 1.5 KiB); equal tokens are reused and the
/// number of distinct leaks is capped, so hot-reloading a file cannot grow memory without bound.
pub struct ActiveCell {
    current: RwLock<Option<&'static Tokens>>,
    pool: RwLock<Vec<&'static Tokens>>,
}

/// Most distinct token sets one process keeps alive.
pub const MAX_DISTINCT_THEMES: usize = 2048;

impl ActiveCell {
    pub const fn new() -> ActiveCell {
        ActiveCell { current: RwLock::new(None), pool: RwLock::new(Vec::new()) }
    }

    pub fn get(&self) -> &'static Tokens {
        let cur = *self.current.read().unwrap_or_else(PoisonError::into_inner);
        cur.unwrap_or_else(default_tokens)
    }

    /// Makes `tokens` current. `Err` when the pool of distinct themes is full.
    pub fn set(&self, tokens: Tokens) -> Result<(), String> {
        let mut pool = self.pool.write().unwrap_or_else(PoisonError::into_inner);
        let found = pool.iter().copied().find(|t| **t == tokens);
        let chosen = match found {
            Some(t) => t,
            None => {
                if pool.len() >= MAX_DISTINCT_THEMES {
                    return Err("too many theme changes in this session; restart DjCraft".into());
                }
                let leaked: &'static Tokens = Box::leak(Box::new(tokens));
                pool.push(leaked);
                leaked
            }
        };
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = Some(chosen);
        Ok(())
    }
}

impl Default for ActiveCell {
    fn default() -> Self {
        Self::new()
    }
}

fn default_tokens() -> &'static Tokens {
    static DEFAULT: OnceLock<Tokens> = OnceLock::new();
    DEFAULT.get_or_init(Tokens::dark)
}

static ACTIVE: ActiveCell = ActiveCell::new();

/// The active theme's tokens. Cheap enough to call per widget; hoist it out of per-pixel loops.
pub fn tokens() -> &'static Tokens {
    ACTIVE.get()
}

/// Makes `tokens` the active theme and styles `ctx` with it. `scale` is the UI zoom factor.
pub fn activate(ctx: &egui::Context, tokens: Tokens, scale: f32) -> Result<(), String> {
    ACTIVE.set(tokens)?;
    apply(ctx, scale);
    Ok(())
}

/// A colour with an opacity, for the translucent overlays (opacity is a design constant, the
/// colour is the token).
pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// The tint that draws a picture texture at `opacity` (white keeps the picture's own colours).
pub fn picture_tint(opacity: f32) -> Color32 {
    Color32::WHITE.gamma_multiply(opacity.clamp(0.0, 1.0))
}

/// The deck accent colours (A, B, C, D).
pub fn deck_colors() -> [Color32; 4] {
    let t = tokens();
    [t.deck_a, t.deck_b, t.deck_c, t.deck_d]
}

/// The hot cue pad colours.
pub fn hot_cue_colors() -> [Color32; 8] {
    hot_cue_colors_of(tokens())
}

/// The hot cue pad colours of `t`.
pub fn hot_cue_colors_of(t: &Tokens) -> [Color32; 8] {
    [t.pad_1, t.pad_2, t.pad_3, t.pad_4, t.pad_5, t.pad_6, t.pad_7, t.pad_8]
}

/// Text colour for a lit fill: the theme's dark-on-bright or light-on-dark text, whichever
/// contrasts more with `fill`.
pub fn readable_on(fill: Color32) -> Color32 {
    readable_on_with(tokens(), fill)
}

/// `readable_on` for an explicit theme.
pub fn readable_on_with(t: &Tokens, fill: Color32) -> Color32 {
    let (a, b) = (t.on_accent, t.on_danger);
    if super::theme_contrast::ratio(a, fill) >= super::theme_contrast::ratio(b, fill) {
        a
    } else {
        b
    }
}

/// Lets the interface font fall back to egui's bundled monospace font, which has the arrows
/// and other symbols the proportional font lacks, so text such as "Settings → Audio" never
/// draws a box. Font families named by themes keep their own order.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mono = fonts.families.get(&egui::FontFamily::Monospace).and_then(|list| list.first().cloned());
    if let (Some(mono), Some(list)) = (mono, fonts.families.get_mut(&egui::FontFamily::Proportional)) {
        if !list.contains(&mono) {
            list.push(mono);
        }
    }
    ctx.set_fonts(fonts);
}

/// Styles `ctx` from the active tokens and sets the zoom factor.
pub fn apply(ctx: &egui::Context, scale: f32) {
    let t = tokens();
    let mut v = if t.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = t.bg;
    v.window_fill = t.panel;
    v.extreme_bg_color = t.well;
    v.faint_bg_color = t.panel_light;
    v.widgets.noninteractive.bg_fill = t.panel;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, t.text);
    v.widgets.inactive.bg_fill = t.panel_light;
    v.widgets.inactive.weak_bg_fill = t.panel_light;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, t.text);
    v.widgets.hovered.bg_fill = t.hover;
    v.widgets.hovered.weak_bg_fill = t.hover;
    v.widgets.active.bg_fill = t.accent;
    v.widgets.active.weak_bg_fill = t.accent;
    if !t.dark {
        v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, t.text);
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, t.on_accent);
        v.override_text_color = Some(t.text);
    }
    v.selection.bg_fill = t.selected;
    v.selection.stroke = Stroke::new(1.0_f32, t.accent);
    v.window_corner_radius = CornerRadius::same(t.radius_lg);
    v.widgets.inactive.corner_radius = CornerRadius::same(t.radius_md);
    v.widgets.hovered.corner_radius = CornerRadius::same(t.radius_md);
    v.widgets.active.corner_radius = CornerRadius::same(t.radius_md);
    v.window_stroke = Stroke::new(1.0_f32, t.border);
    if t.stroke_control > 0.0 {
        let edge = Stroke::new(t.stroke_control, t.control_edge);
        v.widgets.inactive.bg_stroke = edge;
        v.widgets.hovered.bg_stroke = edge;
        v.widgets.active.bg_stroke = edge;
    }
    ctx.set_visuals(v);
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(t.space_item_x, t.space_item_y);
    style.spacing.button_padding = egui::vec2(t.space_button_x, t.space_button_y);
    style.spacing.interact_size = egui::vec2(t.interact_w, t.interact_h);
    style.text_styles = [
        (egui::TextStyle::Small, egui::FontId::new(t.type_small, t.family_ui.clone())),
        (egui::TextStyle::Body, egui::FontId::new(t.type_body, t.family_ui.clone())),
        (egui::TextStyle::Button, egui::FontId::new(t.type_button, t.family_ui.clone())),
        (egui::TextStyle::Heading, egui::FontId::new(t.type_heading, t.family_ui.clone())),
        (egui::TextStyle::Monospace, egui::FontId::new(t.type_mono, t.family_mono.clone())),
    ]
    .into();
    ctx.set_style(style);
    ctx.set_zoom_factor(super::layout::clamp_scale(scale));
}

/// The interface font at `size` points (the `type.family_ui` family).
pub fn font(size: f32) -> egui::FontId {
    egui::FontId::new(size, tokens().family_ui.clone())
}

pub fn panel_frame() -> egui::Frame {
    let t = tokens();
    egui::Frame::new()
        .fill(t.panel)
        .stroke(Stroke::new(t.stroke_thin, t.border))
        .corner_radius(CornerRadius::same(t.radius_lg))
        .inner_margin(f32::from(t.margin_panel))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character in the English interface text has a glyph in the interface font, so
    /// no label draws a box.
    #[test]
    fn interface_font_draws_every_character_of_the_interface_text() {
        let keys = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../i18n/en/djcraft.tsv"))
            .expect("English key list");
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let font = egui::FontId::proportional(14.0);
        let mut missing: Vec<char> =
            keys.chars().filter(|c| !c.is_control() && !ctx.fonts(|f| f.has_glyph(&font, *c))).collect();
        missing.sort_unstable();
        missing.dedup();
        assert!(missing.is_empty(), "characters without a glyph: {missing:?}");
    }

    #[test]
    fn default_tokens_have_no_placeholder() {
        for info in TOKEN_TABLE {
            let v = Tokens::dark().get(info.name);
            assert!(v.is_some(), "{} missing", info.name);
        }
        let t = Tokens::dark();
        for info in TOKEN_TABLE.iter().filter(|i| i.kind == Kind::Colour) {
            let c = t.get(info.name).and_then(|v| v.as_str().and_then(parse_hex));
            assert!(c.is_some_and(|c| c != Color32::PLACEHOLDER), "{} default does not parse", info.name);
        }
    }

    #[test]
    fn token_names_are_unique() {
        let mut names: Vec<_> = TOKEN_TABLE.iter().map(|t| t.name).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(n, names.len());
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        assert_eq!(parse_hex("#1b1d23"), Some(Color32::from_rgb(0x1b, 0x1d, 0x23)));
        assert_eq!(parse_hex("#fff"), Some(Color32::from_rgb(255, 255, 255)));
        for c in [Color32::from_rgb(1, 2, 3), Color32::from_rgb(250, 128, 0)] {
            assert_eq!(parse_hex(&hex(c)), Some(c));
        }
        for bad in ["", "#", "1b1d23", "#12", "#12345", "#ggg", "#1b1d2380", "#éé", "#💥💥"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn active_cell_reuses_equal_tokens_and_switches() {
        let cell = ActiveCell::new();
        assert_eq!(cell.get(), &Tokens::dark());
        let mut other = Tokens::dark();
        other.accent = Color32::from_rgb(1, 2, 3);
        assert!(cell.set(other.clone()).is_ok());
        let a = cell.get();
        assert_eq!(a, &other);
        assert!(cell.set(other).is_ok());
        assert!(std::ptr::eq(a, cell.get()), "an equal theme must not leak a second copy");
        assert!(cell.set(Tokens::dark()).is_ok());
        assert_eq!(cell.get(), &Tokens::dark());
    }

    /// Colour literals belong in the theme definitions: this fails when drawing code under
    /// `ui/` (or the app shell) builds a colour itself instead of reading a token.
    #[test]
    fn no_colour_literals_outside_theme_definitions() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&src, &mut files);
        assert!(files.len() > 10, "source scan found no files");
        let mut offenders = Vec::new();
        for f in files {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with("theme") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            // Test modules may build colours; stop at the first one.
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            for (n, line) in code.lines().enumerate() {
                let l = line.trim_start();
                if l.starts_with("//") {
                    continue;
                }
                let bad = [
                    "Color32::from_rgb",
                    "Color32::from_gray",
                    "Color32::from_black_alpha",
                    "Color32::from_white_alpha",
                ]
                .iter()
                .any(|p| line.contains(p))
                    || line.contains("Color32::WHITE")
                    || line.contains("Color32::BLACK")
                    || (line.contains("Color32::from_rgba") && !line.contains("theme::with_alpha"));
                // `color_from_u32` in performance.rs converts a user-chosen colour: data, not a token.
                if bad && !line.contains("user colour") {
                    offenders.push(format!("{}:{}: {}", f.display(), n + 1, l));
                }
            }
        }
        assert!(offenders.is_empty(), "colour literals outside the theme:\n{}", offenders.join("\n"));
    }

    /// Sizes belong in the theme too: this fails when a layout call under `ui/` (or the app
    /// shell) is given a number instead of a token. Allowed: 0, 1 (a hairline, an exact unit) and
    /// anything computed (ratios of tokens, `rect.width() * 0.5`), and the files listed below.
    #[test]
    fn no_size_literals_in_layout_calls() {
        // Files whose numbers are not sizes of the window: the token definitions, and the video
        // output window, whose size is the picture's (16:9 frame sizes).
        const ALLOWED_FILES: &[(&str, &str)] = &[
            ("theme.rs", "the token definitions"),
            ("theme_format.rs", "the theme file format"),
            ("theme_contrast.rs", "contrast maths, no layout"),
            ("text_scan.rs", "a test"),
        ];
        const CALLS: &[&str] = &[
            "add_space(",
            "Vec2::new(",
            "vec2(",
            "Vec2::splat(",
            "desired_width(",
            "desired_height(",
            "set_width(",
            "set_height(",
            "set_min_width(",
            "set_min_height(",
            "set_max_width(",
            "set_max_height(",
            "min_size(",
            "default_width(",
            "default_height(",
            "min_width(",
            "min_height(",
            "max_width(",
            "max_height(",
            "exact_width(",
            "exact_height(",
            ".width(",
            ".height(",
            "slider_width = ",
            "item_spacing.x = ",
            "item_spacing.y = ",
            "inner_margin(",
            "outer_margin(",
            "Margin::same(",
            "Margin::symmetric(",
            "CornerRadius::same(",
            "Stroke::new(",
            "FontId::new(",
            "FontId::proportional(",
            "FontId::monospace(",
            ".size(",
            "theme::font(",
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&src.join("ui"), &mut files);
        files.push(src.join("keyboard.rs"));
        let mut offenders = Vec::new();
        for f in files {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if ALLOWED_FILES.iter().any(|(a, _)| *a == name) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            for (n, line) in code.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for call in CALLS {
                    for (at, _) in line.match_indices(call) {
                        let rest = line[at + call.len()..].trim_start();
                        let num: String = rest
                            .chars()
                            .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                            .collect();
                        if num.is_empty() || !num.chars().any(|c| c.is_ascii_digit()) {
                            continue;
                        }
                        // A literal followed by an operator is part of an expression (a ratio).
                        let after = rest[num.len()..].trim_start_matches("_f32").trim_start();
                        let computed = after.starts_with('*') || after.starts_with('/');
                        let value: f32 = num.parse().unwrap_or(f32::NAN);
                        if !computed && value != 0.0 && value != 1.0 {
                            offenders.push(format!("{}:{}: {}", f.display(), n + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "size literals in layout calls (use a token):\n{}",
            offenders.join("\n")
        );
    }

    fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_rs(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
}
