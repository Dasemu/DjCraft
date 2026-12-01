//! Colours of the performance pads (the pad logic lives in `djcraft_session::performance`).

pub use djcraft_session::performance::*;

use crate::app::HOT_CUE_COLORS;

/// 0xRRGGBB → colour.
pub fn u32_to_color(c: u32) -> egui::Color32 {
    egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Colour → 0xRRGGBB.
pub fn color_to_u32(c: egui::Color32) -> u32 {
    ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32
}

/// Display colours of hot cues.
pub trait CueColors {
    /// Display colour of hot cue `i`: the chosen one, or the pad's default.
    fn cue_color(&self, i: usize) -> egui::Color32;
}

impl CueColors for PerfUi {
    fn cue_color(&self, i: usize) -> egui::Color32 {
        let default = HOT_CUE_COLORS.get(i).copied().unwrap_or(egui::Color32::WHITE);
        self.cue_rgb(i).map(u32_to_color).unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_conversion_roundtrips() {
        for c in HOT_CUE_COLORS {
            assert_eq!(u32_to_color(color_to_u32(c)), c);
        }
        let mut p = PerfUi::default();
        p.cue_meta[0].color = Some(0x00ff00);
        assert_eq!(p.cue_color(0), egui::Color32::from_rgb(0, 0xff, 0));
        assert_eq!(p.cue_color(1), HOT_CUE_COLORS[1]);
    }
}
