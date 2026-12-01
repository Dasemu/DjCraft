//! The video mixer's decisions, kept free of any drawing toolkit: which deck feeds each side of
//! the video crossfader, and how the two pictures combine at a fader position for a transition
//! (as layers with an opacity and a horizontal visible span, which the app draws as textures).

use serde::{Deserialize, Serialize};

/// How the picture changes from side A to side B as the fader moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Transition {
    /// Hard switch at the fader's middle.
    Cut,
    /// B fades in over A.
    #[default]
    Fade,
    /// B slides in from the right edge, the boundary moving left.
    WipeLeft,
    /// B slides in from the left edge, the boundary moving right.
    WipeRight,
}

impl Transition {
    /// Every transition, in the order the UI and the "next transition" control cycle through.
    pub const ALL: [Transition; 4] =
        [Transition::Cut, Transition::Fade, Transition::WipeLeft, Transition::WipeRight];

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            Transition::Cut => "Cut",
            Transition::Fade => "Fade",
            Transition::WipeLeft => "Wipe left",
            Transition::WipeRight => "Wipe right",
        }
    }

    /// The next transition in [`Transition::ALL`], wrapping around.
    pub fn next(self) -> Transition {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL.get(i + 1).copied().unwrap_or(Transition::Cut)
    }
}

/// One picture to draw: deck `deck`'s frame, letterboxed to the output, visible over the
/// horizontal span `x0..x1` (fractions of the output width) at `opacity`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    /// Deck index.
    pub deck: usize,
    /// 0 transparent .. 1 opaque.
    pub opacity: f32,
    /// Left edge of the visible span, 0..1.
    pub x0: f32,
    /// Right edge of the visible span, 0..1.
    pub x1: f32,
}

impl Layer {
    fn full(deck: usize) -> Layer {
        Layer { deck, opacity: 1.0, x0: 0.0, x1: 1.0 }
    }

    /// How much of the output this layer covers, weighted by opacity.
    pub fn weight(&self) -> f32 {
        self.opacity.clamp(0.0, 1.0) * (self.x1 - self.x0).clamp(0.0, 1.0)
    }
}

/// The layers to draw, bottom first (at most two).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MixPlan {
    /// Bottom layer.
    pub bottom: Option<Layer>,
    /// Top layer.
    pub top: Option<Layer>,
}

impl MixPlan {
    /// The layers in drawing order.
    pub fn layers(&self) -> impl Iterator<Item = Layer> {
        self.bottom.into_iter().chain(self.top)
    }

    /// The deck that fills most of the output (the one the "now playing" caption names).
    pub fn dominant(&self) -> Option<usize> {
        let mut best: Option<Layer> = None;
        for l in self.layers() {
            // A top layer hides what is under it, so it wins ties.
            if best.is_none_or(|b| l.weight() >= b.weight()) && l.weight() > 0.0 {
                best = Some(l);
            }
        }
        best.map(|l| l.deck)
    }
}

/// Combine side A (`a`) and side B (`b`) at fader position `pos` (0 = all A, 1 = all B). A side
/// without a picture leaves the other on screen in full, so a cut to an audio-only track keeps
/// the last video up instead of going black.
pub fn plan(transition: Transition, pos: f32, a: Option<usize>, b: Option<usize>) -> MixPlan {
    let pos = if pos.is_finite() { pos.clamp(0.0, 1.0) } else { 0.5 };
    match (a, b) {
        (None, None) => MixPlan::default(),
        (Some(d), None) | (None, Some(d)) => MixPlan { bottom: Some(Layer::full(d)), top: None },
        (Some(a), Some(b)) if a == b => MixPlan { bottom: Some(Layer::full(a)), top: None },
        (Some(a), Some(b)) => match transition {
            Transition::Cut => {
                MixPlan { bottom: Some(Layer::full(if pos < 0.5 { a } else { b })), top: None }
            }
            Transition::Fade if pos >= 1.0 => MixPlan { bottom: Some(Layer::full(b)), top: None },
            Transition::Fade => MixPlan {
                bottom: Some(Layer::full(a)),
                top: (pos > 0.0).then_some(Layer { deck: b, opacity: pos, x0: 0.0, x1: 1.0 }),
            },
            Transition::WipeLeft => MixPlan {
                bottom: Some(Layer { deck: a, opacity: 1.0, x0: 0.0, x1: 1.0 - pos }),
                top: Some(Layer { deck: b, opacity: 1.0, x0: 1.0 - pos, x1: 1.0 }),
            },
            Transition::WipeRight => MixPlan {
                bottom: Some(Layer { deck: a, opacity: 1.0, x0: pos, x1: 1.0 }),
                top: Some(Layer { deck: b, opacity: 1.0, x0: 0.0, x1: pos }),
            },
        },
    }
}

/// What the mixer needs to know about a deck to route its picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeckFeed {
    /// Deck index.
    pub deck: usize,
    /// Crossfader assignment: −1 side A, 0 thru (both), 1 side B.
    pub side: i8,
    /// The deck has a decodable picture.
    pub has_picture: bool,
    /// Channel fader, 0..1. A closed fader takes the deck off screen.
    pub level: f32,
    /// The deck is playing.
    pub playing: bool,
}

/// The decks that feed sides A and B: on each side the audible deck with a picture, preferring
/// one that plays, then the higher channel fader, then the lower deck number. Decks assigned
/// "thru" fill a side that has no deck of its own.
pub fn pick_sides(decks: &[DeckFeed]) -> (Option<usize>, Option<usize>) {
    let best = |side: i8| -> Option<DeckFeed> {
        decks.iter().filter(|d| d.side == side && d.has_picture && d.level > 0.001).copied().reduce(|x, y| {
            let kx = (x.playing, x.level);
            let ky = (y.playing, y.level);
            // `reduce` keeps the earlier deck on a tie.
            if (ky.0 && !kx.0) || (ky.0 == kx.0 && ky.1 > kx.1) {
                y
            } else {
                x
            }
        })
    };
    let (mut a, mut b) = (best(-1).map(|d| d.deck), best(1).map(|d| d.deck));
    if a.is_none() || b.is_none() {
        let thru: Vec<usize> = {
            let mut t: Vec<DeckFeed> =
                decks.iter().filter(|d| d.side == 0 && d.has_picture && d.level > 0.001).copied().collect();
            t.sort_by(|x, y| {
                y.playing.cmp(&x.playing).then(y.level.total_cmp(&x.level)).then(x.deck.cmp(&y.deck))
            });
            t.into_iter().map(|d| d.deck).collect()
        };
        let mut thru = thru.into_iter();
        if a.is_none() {
            a = thru.next();
        }
        if b.is_none() {
            b = thru.next();
        }
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_ends_show_one_side_only() {
        for t in Transition::ALL {
            let at_a = plan(t, 0.0, Some(0), Some(1));
            let at_b = plan(t, 1.0, Some(0), Some(1));
            assert_eq!(at_a.dominant(), Some(0), "{t:?} at A");
            assert_eq!(at_b.dominant(), Some(1), "{t:?} at B");
            assert!(
                at_a.layers().filter(|l| l.deck == 1).all(|l| l.weight() == 0.0),
                "{t:?}: B visible at A"
            );
            assert!(
                at_b.layers().filter(|l| l.deck == 0).all(|l| l.weight() == 0.0),
                "{t:?}: A visible at B"
            );
        }
    }

    #[test]
    fn b_grows_as_the_fader_moves() {
        for t in [Transition::Fade, Transition::WipeLeft, Transition::WipeRight] {
            let w = |pos: f32| {
                plan(t, pos, Some(0), Some(1))
                    .layers()
                    .filter(|l| l.deck == 1)
                    .map(|l| l.weight())
                    .sum::<f32>()
            };
            assert!(w(0.25) < w(0.5) && w(0.5) < w(0.75), "{t:?}");
        }
    }

    #[test]
    fn wipes_split_the_screen_without_gap_or_overlap() {
        for t in [Transition::WipeLeft, Transition::WipeRight] {
            let p = plan(t, 0.3, Some(0), Some(1));
            let cover: f32 = p.layers().map(|l| l.x1 - l.x0).sum();
            assert!((cover - 1.0).abs() < 1e-6, "{t:?}");
        }
        // Wipe left brings B in from the right edge; wipe right from the left edge.
        assert!(plan(Transition::WipeLeft, 0.3, Some(0), Some(1))
            .top
            .is_some_and(|l| l.x1 == 1.0 && l.x0 > 0.0));
        assert!(plan(Transition::WipeRight, 0.3, Some(0), Some(1))
            .top
            .is_some_and(|l| l.x0 == 0.0 && l.x1 < 1.0));
    }

    #[test]
    fn a_missing_side_leaves_the_other_on_screen() {
        assert_eq!(plan(Transition::Fade, 1.0, Some(2), None).dominant(), Some(2));
        assert_eq!(plan(Transition::Cut, 0.0, None, Some(3)).dominant(), Some(3));
        assert_eq!(plan(Transition::Fade, 0.5, None, None).dominant(), None);
    }

    fn feed(deck: usize, side: i8, level: f32, playing: bool) -> DeckFeed {
        DeckFeed { deck, side, has_picture: true, level, playing }
    }

    #[test]
    fn sides_prefer_the_playing_audible_deck() {
        let decks =
            [feed(0, -1, 1.0, false), feed(2, -1, 0.5, true), feed(1, 1, 1.0, true), feed(3, 1, 0.0, true)];
        assert_eq!(pick_sides(&decks), (Some(2), Some(1)));
        let no_pictures = [DeckFeed { has_picture: false, ..feed(0, -1, 1.0, true) }, feed(1, 1, 1.0, true)];
        assert_eq!(pick_sides(&no_pictures), (None, Some(1)));
    }

    #[test]
    fn thru_decks_fill_empty_sides() {
        assert_eq!(pick_sides(&[feed(0, 0, 1.0, true), feed(1, 1, 1.0, true)]), (Some(0), Some(1)));
        assert_eq!(pick_sides(&[feed(0, 0, 1.0, false), feed(1, 0, 1.0, true)]), (Some(1), Some(0)));
    }

    #[test]
    fn next_transition_cycles_through_all() {
        let mut t = Transition::Cut;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..Transition::ALL.len() {
            seen.insert(t);
            t = t.next();
        }
        assert_eq!(seen.len(), Transition::ALL.len());
        assert_eq!(t, Transition::Cut);
    }
}
