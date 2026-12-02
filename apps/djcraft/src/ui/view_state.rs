//! State that only the window has: edge detection of held pads, the angle of a jog drag, text
//! being typed, the deck a settings section shows. None of it is engine, library or settings
//! state, so panels may change it directly; everything else goes through `app.run`.

use djcraft_engine::NUM_DECKS;
use djcraft_session::performance::NUM_PADS;

/// View-only state of the panels.
#[derive(Default)]
pub struct ViewState {
    /// Pads held with the mouse, per deck (press and release edges).
    pub pad_held: [[bool; NUM_PADS]; NUM_DECKS],
    /// Angle of the pointer on the jog wheel at the last frame of a drag.
    pub jog_angle: [Option<f32>; NUM_DECKS],
    /// Deck whose timecode settings and scope the settings window shows.
    pub dvs_deck: usize,
    /// Playlist being renamed in the sidebar and the text typed so far.
    pub renaming: Option<i64>,
    pub rename_text: String,
    /// Name typed for a new playlist.
    pub new_playlist: String,
    /// Length and rate chosen in the timecode file panel (the job itself is the session's).
    pub timecode_file: super::timecode_file::TimecodeFileUi,
    /// Accessibility: regions, open windows, the live region (see `ui::a11y`).
    pub a11y: super::a11y::A11yView,
    /// Layout: last frame's measurements, the pinned deck sections, the library drag.
    pub layout: super::layout::LayoutView,
}
