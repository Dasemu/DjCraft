//! Turns raw input reports into the same [`ControlEvent`]s MIDI controllers produce.
//!
//! Pure and deterministic: [`Decoder::process`] takes one report, [`Decoder::tick`] takes the
//! current time and releases smoothed jog-wheel velocity. Reports are hostile input; a report
//! that is short, has another id or carries garbage is skipped, never a panic.

use crate::field::{wrapped_delta, Field};
use crate::mapping::{Encoding, HidMapping, InputKind, InputMap};
use djcraft_midi::{Action, ControlEvent};

/// Smoothing time constant of the jog velocity filter, in seconds. Short enough for scratching,
/// long enough to hide the quantisation of a counter that ticks at the report rate.
pub const JOG_TAU: f64 = 0.012;
/// Window the application assumes for a jog event's value (it converts "ticks per 20 ms").
pub const JOG_WINDOW: f64 = 0.020;
/// Velocity (in ticks per window) below which the jog is considered stopped.
const JOG_STOP: f32 = 0.02;
/// Longest interval one jog tick accounts for; after a pause the velocity restarts cleanly.
const JOG_MAX_DT: f64 = 0.25;

#[derive(Debug)]
struct JogState {
    /// Degrees turned since the last tick.
    pending: f64,
    /// Smoothed velocity in degrees per second.
    velocity: f64,
    last_tick: Option<f64>,
    /// Whether a non-zero value was sent (so a final zero must follow).
    moving: bool,
}

#[derive(Debug)]
struct Entry {
    map: InputMap,
    action: Action,
    field: Field,
    /// Last raw value seen (buttons: pressed as 0/1).
    last: Option<i64>,
    jog: JogState,
}

/// Decodes reports according to a [`HidMapping`].
#[derive(Debug, Default)]
pub struct Decoder {
    entries: Vec<Entry>,
    shift: bool,
}

impl Decoder {
    /// Build from a mapping. Inputs whose geometry is invalid are skipped (a validated mapping
    /// has none).
    pub fn new(mapping: &HidMapping) -> Self {
        let entries = mapping
            .inputs
            .iter()
            .filter(|m| m.field().validate().is_ok())
            .map(|m| Entry {
                map: m.clone(),
                action: m.parsed(),
                field: m.field(),
                last: None,
                jog: JogState { pending: 0.0, velocity: 0.0, last_tick: None, moving: false },
            })
            .collect();
        Self { entries, shift: false }
    }

    /// Whether shift is currently held.
    pub fn shift(&self) -> bool {
        self.shift
    }

    /// Decode one input report into zero or more events. Jog movement is accumulated and
    /// released by [`tick`](Self::tick).
    pub fn process(&mut self, report: &[u8]) -> Vec<ControlEvent> {
        let shift_now = self.shift;
        let mut new_shift = None;
        let mut out = Vec::new();
        for e in &mut self.entries {
            let Some(raw) = e.field.extract(report) else { continue };
            let layer_ok = e.map.shift.is_none_or(|want| want == shift_now);
            match e.map.kind {
                InputKind::Button => {
                    let pressed = (raw != 0) != e.map.invert;
                    // Before the first report a button counts as released, so a controller that
                    // only reports on change delivers its first press.
                    let before = e.last.unwrap_or(0) != 0;
                    e.last = Some(i64::from(pressed));
                    if pressed == before {
                        continue;
                    }
                    if e.action == Action::Shift {
                        new_shift = Some(pressed);
                        continue;
                    }
                    if !layer_ok {
                        continue;
                    }
                    out.push(if e.action.is_continuous() {
                        ControlEvent {
                            action: e.action,
                            value: if pressed { 1.0 } else { 0.0 },
                            relative: false,
                            pressed: true,
                            shift: shift_now,
                        }
                    } else {
                        ControlEvent {
                            action: e.action,
                            value: if pressed { 1.0 } else { 0.0 },
                            relative: false,
                            pressed,
                            shift: shift_now,
                        }
                    });
                }
                InputKind::Absolute => {
                    let changed = e.last != Some(raw);
                    let first = e.last.is_none();
                    e.last = Some(raw);
                    // The first report only sets the baseline: a fader must not jump the
                    // mix just because the device was plugged in.
                    if !changed || first || !layer_ok || e.action == Action::Shift {
                        continue;
                    }
                    out.push(ControlEvent {
                        action: e.action,
                        value: absolute_unit(&e.map, raw),
                        relative: false,
                        pressed: true,
                        shift: shift_now,
                    });
                }
                InputKind::Relative => {
                    let delta = match e.map.encoding {
                        Encoding::Delta => raw,
                        Encoding::Counter => {
                            let cur = raw as u64 & e.field.mask();
                            let prev = e.last.replace(cur as i64);
                            match prev {
                                Some(p) => wrapped_delta(p as u64, cur, e.field.bits),
                                None => 0,
                            }
                        }
                    };
                    if delta == 0 || !layer_ok || e.action == Action::Shift {
                        continue;
                    }
                    out.push(ControlEvent {
                        action: e.action,
                        value: delta as f32 / 16.0 * e.map.sensitivity.unwrap_or(1.0),
                        relative: true,
                        pressed: true,
                        shift: shift_now,
                    });
                }
                InputKind::Jog => {
                    let cur = raw as u64 & e.field.mask();
                    let prev = e.last.replace(cur as i64);
                    let steps = if e.map.encoding == Encoding::Delta {
                        // The field is itself a signed step (sign-extended by the field).
                        e.last = None;
                        raw
                    } else {
                        let Some(p) = prev else { continue };
                        wrapped_delta(p as u64, cur, e.field.bits)
                    };
                    let per_rev = f64::from(e.map.ticks_per_rev.unwrap_or(360).max(1));
                    if layer_ok {
                        e.jog.pending +=
                            steps as f64 * 360.0 / per_rev * f64::from(e.map.sensitivity.unwrap_or(1.0));
                    }
                }
            }
        }
        if let Some(s) = new_shift {
            self.shift = s;
        }
        out
    }

    /// Release smoothed jog velocity. Call once per frame after feeding that frame's reports;
    /// `now` is in seconds from any steady epoch. A jog that has stopped gets one final zero
    /// event so a scratch ends cleanly.
    pub fn tick(&mut self, now: f64) -> Vec<ControlEvent> {
        let shift = self.shift;
        let mut out = Vec::new();
        for e in &mut self.entries {
            if e.map.kind != InputKind::Jog {
                continue;
            }
            let j = &mut e.jog;
            let dt = match j.last_tick {
                Some(t) => (now - t).clamp(1e-3, JOG_MAX_DT),
                None => 1.0 / 60.0,
            };
            j.last_tick = Some(now);
            let inst = j.pending / dt;
            j.pending = 0.0;
            let alpha = 1.0 - (-dt / JOG_TAU).exp();
            j.velocity += alpha * (inst - j.velocity);
            let value = (j.velocity * JOG_WINDOW) as f32;
            let layer_ok = e.map.shift.is_none_or(|want| want == shift);
            if value.abs() >= JOG_STOP && layer_ok {
                j.moving = true;
                out.push(ControlEvent { action: e.action, value, relative: true, pressed: true, shift });
            } else {
                j.velocity = 0.0;
                if j.moving {
                    j.moving = false;
                    out.push(ControlEvent {
                        action: e.action,
                        value: 0.0,
                        relative: true,
                        pressed: true,
                        shift,
                    });
                }
            }
        }
        out
    }

    /// Forget every last-seen value (after a reconnect the device may have moved).
    pub fn reset(&mut self) {
        for e in &mut self.entries {
            e.last = None;
            e.jog.pending = 0.0;
            e.jog.velocity = 0.0;
        }
        self.shift = false;
    }
}

/// Scale a raw absolute value to 0..1 with direction and centre dead zone applied.
fn absolute_unit(m: &InputMap, raw: i64) -> f32 {
    let (lo, hi) = m.range();
    let span = (hi - lo) as f64;
    if span == 0.0 {
        return 0.0;
    }
    let mut u = ((raw - lo) as f64 / span).clamp(0.0, 1.0);
    if m.invert {
        u = 1.0 - u;
    }
    if m.dead_zone > 0.0 && (u - 0.5).abs() <= f64::from(m.dead_zone) / 2.0 {
        u = 0.5;
    }
    u as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::Endian;

    fn mapping(inputs: Vec<InputMap>) -> HidMapping {
        HidMapping {
            name: "t".into(),
            device: crate::mapping::DeviceMatch { vendor_id: Some(1), ..Default::default() },
            inputs,
            ..Default::default()
        }
    }

    fn input(action: &str, kind: InputKind, byte: usize, bits: u8) -> InputMap {
        InputMap { kind, bits: Some(bits), deck: Some(1), ..InputMap::button(action, Some(1), None, byte, 0) }
    }

    fn first(evs: Vec<ControlEvent>) -> ControlEvent {
        evs.into_iter().next().expect("one event")
    }

    #[test]
    fn a_held_button_fires_once_and_release_fires_once() {
        let mut d = Decoder::new(&mapping(vec![InputMap::button("play", Some(1), None, 1, 3)]));
        assert!(d.process(&[0, 0b0000_0000]).is_empty());
        let down = d.process(&[0, 0b0000_1000]);
        assert_eq!(down.len(), 1);
        assert!(down[0].pressed && down[0].action == Action::Play { deck: 0 });
        // The same pressed state repeated, and an unrelated bit changing, are not events.
        assert!(d.process(&[0, 0b0000_1000]).is_empty());
        assert!(d.process(&[0, 0b0001_1000]).is_empty());
        let up = d.process(&[0, 0b0001_0000]);
        assert_eq!(up.len(), 1);
        assert!(!up[0].pressed);
    }

    #[test]
    fn a_controller_that_reports_only_on_change_delivers_its_first_press() {
        let mut d = Decoder::new(&mapping(vec![InputMap::button("cue", Some(2), None, 0, 0)]));
        let ev = d.process(&[1]);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].pressed);
    }

    #[test]
    fn active_low_buttons_invert() {
        let mut b = InputMap::button("play", Some(1), None, 0, 0);
        b.invert = true;
        let mut d = Decoder::new(&mapping(vec![b]));
        assert!(d.process(&[1]).is_empty()); // idle (bit high) is released
        assert!(first(d.process(&[0])).pressed);
    }

    #[test]
    fn short_foreign_and_empty_reports_are_ignored() {
        let mut b = InputMap::button("play", Some(1), Some(5), 4, 0);
        b.deck = Some(1);
        let mut d = Decoder::new(&mapping(vec![b, input("volume", InputKind::Absolute, 6, 16)]));
        for r in [&[][..], &[5][..], &[5, 1, 1][..], &[9, 1, 1, 1, 1][..], &[0xFF; 3][..]] {
            assert!(d.process(r).is_empty());
        }
        // A huge garbage report still only triggers what it contains.
        assert_eq!(d.process(&[5, 0, 0, 0, 1, 0, 0, 0]).len(), 1);
    }

    #[test]
    fn absolute_fader_scales_inverts_and_ignores_the_first_report() {
        let mut v = input("volume", InputKind::Absolute, 0, 8);
        v.min = Some(10);
        v.max = Some(210);
        let mut d = Decoder::new(&mapping(vec![v.clone()]));
        assert!(d.process(&[10]).is_empty());
        assert!(d.process(&[10]).is_empty());
        let mid = first(d.process(&[110]));
        assert!((mid.value - 0.5).abs() < 1e-6 && !mid.relative);
        assert_eq!(first(d.process(&[255])).value, 1.0);
        assert_eq!(first(d.process(&[0])).value, 0.0);
        v.invert = true;
        let mut d = Decoder::new(&mapping(vec![v]));
        d.process(&[10]);
        assert_eq!(first(d.process(&[210])).value, 0.0);
    }

    #[test]
    fn dead_zone_snaps_the_centre_of_a_fader_but_not_its_ends() {
        let mut v = input("filter", InputKind::Absolute, 0, 8);
        v.dead_zone = 0.1;
        let mut d = Decoder::new(&mapping(vec![v]));
        d.process(&[0]);
        assert_eq!(first(d.process(&[126])).value, 0.5);
        assert_eq!(first(d.process(&[129])).value, 0.5);
        assert_ne!(first(d.process(&[160])).value, 0.5);
        assert!(first(d.process(&[255])).value > 0.99);
    }

    #[test]
    fn high_resolution_pitch_fader_uses_every_bit() {
        for (bits, max_raw) in [(14u8, 0x3FFFi64), (16, 0xFFFF)] {
            let mut p = input("tempo", InputKind::Absolute, 1, bits);
            p.endian = Endian::Little;
            let mut d = Decoder::new(&mapping(vec![p]));
            d.process(&[0, 0, 0]);
            let lo = max_raw / 2;
            let a = first(d.process(&[0, (lo & 0xFF) as u8, (lo >> 8) as u8]));
            let b = first(d.process(&[0, ((lo + 1) & 0xFF) as u8, ((lo + 1) >> 8) as u8]));
            // One step of the low byte is distinguishable: finer than 8-bit resolution.
            assert!(b.value > a.value && b.value - a.value < 1.0 / 256.0, "{bits}");
            let top = first(d.process(&[0, 0xFF, 0xFF]));
            assert_eq!(top.value, 1.0);
        }
        let mut p = input("tempo", InputKind::Absolute, 1, 16);
        p.endian = Endian::Big;
        let mut d = Decoder::new(&mapping(vec![p]));
        d.process(&[0, 0, 0]);
        assert!(first(d.process(&[0, 0x80, 0x00])).value > 0.49);
    }

    #[test]
    fn relative_counters_wrap_in_both_directions_on_8_and_16_bits() {
        for (bits, top) in [(8u8, 0xFFi64), (16, 0xFFFF)] {
            let mut d = Decoder::new(&mapping(vec![input("browse", InputKind::Relative, 0, bits)]));
            let put = |v: i64| if bits == 8 { vec![v as u8] } else { vec![(v & 0xFF) as u8, (v >> 8) as u8] };
            assert!(d.process(&put(top - 1)).is_empty()); // baseline
            let fwd = first(d.process(&put(1))); // top-1 -> 1 wraps forward by 3
            assert!(fwd.relative && fwd.value > 0.0);
            assert!((fwd.value - 3.0 / 16.0).abs() < 1e-6);
            let back = first(d.process(&put(top - 1))); // 1 -> top-1 wraps backward by 3
            assert!((back.value + 3.0 / 16.0).abs() < 1e-6);
            assert!(d.process(&put(top - 1)).is_empty()); // unchanged counter is silent
        }
    }

    #[test]
    fn delta_encoders_read_a_signed_step_and_ignore_zero() {
        let mut e = input("browse", InputKind::Relative, 0, 8);
        e.encoding = Encoding::Delta;
        let mut d = Decoder::new(&mapping(vec![e]));
        assert!(d.process(&[0]).is_empty());
        assert!(first(d.process(&[1])).value > 0.0);
        assert!(first(d.process(&[0xFF])).value < 0.0);
        assert!(d.process(&[0]).is_empty());
    }

    fn jog_decoder() -> Decoder {
        let mut j = input("jog", InputKind::Jog, 0, 8);
        j.ticks_per_rev = Some(256);
        Decoder::new(&mapping(vec![j]))
    }

    /// Feed a steady spin of `step` counter ticks per 10 ms frame and return the event values.
    fn spin(d: &mut Decoder, start: u8, step: i16, frames: usize, t0: f64) -> (Vec<f32>, u8) {
        let mut pos = start;
        let mut values = Vec::new();
        for i in 0..frames {
            pos = (i16::from(pos) + step).rem_euclid(256) as u8;
            assert!(d.process(&[pos]).is_empty());
            values.extend(d.tick(t0 + i as f64 * 0.01).into_iter().map(|e| e.value));
        }
        (values, pos)
    }

    #[test]
    fn jog_velocity_follows_direction_across_the_counter_wrap_and_ends_with_zero() {
        let mut d = jog_decoder();
        d.process(&[250]);
        d.tick(0.0);
        // Forward through the wrap at 255 -> 0.
        let (fwd, pos) = spin(&mut d, 250, 3, 12, 0.01);
        assert!(!fwd.is_empty() && fwd.iter().all(|v| *v > 0.0), "{fwd:?}");
        // Faster spin gives a larger value than a slower one at steady state.
        let (slow, pos) = spin(&mut d, pos, 1, 30, 1.0);
        let (fast, pos) = spin(&mut d, pos, 4, 30, 2.0);
        assert!(fast.last().unwrap() > slow.last().unwrap());
        // Backward through the wrap.
        let (back, _) = spin(&mut d, pos, -3, 30, 3.0);
        assert!(back.last().unwrap() < &0.0, "{back:?}");
        // Stop: velocity decays and exactly one zero event ends the scratch.
        let mut tail = Vec::new();
        for i in 0..40 {
            tail.extend(d.tick(4.0 + i as f64 * 0.01).into_iter().map(|e| e.value));
        }
        assert_eq!(tail.last(), Some(&0.0));
        assert_eq!(tail.iter().filter(|v| **v == 0.0).count(), 1);
        assert!(d.tick(5.0).is_empty());
    }

    #[test]
    fn jog_steady_value_is_independent_of_the_report_rate() {
        // Same angular speed (1 tick of 256 per 10 ms) delivered as one report per frame or as
        // four reports per frame must settle to about the same event value.
        let settle = |reports_per_frame: i16| {
            let mut d = jog_decoder();
            d.process(&[0]);
            let mut pos = 0i16;
            let mut last = 0.0;
            for i in 0..60 {
                for _ in 0..reports_per_frame {
                    pos += 4 / reports_per_frame;
                    d.process(&[pos.rem_euclid(256) as u8]);
                }
                if let Some(e) = d.tick(i as f64 * 0.01).into_iter().next() {
                    last = e.value;
                }
            }
            last
        };
        let (a, b) = (settle(1), settle(4));
        assert!(a > 0.0 && (a - b).abs() < a * 0.05, "{a} vs {b}");
    }

    #[test]
    fn shift_layers_select_which_binding_fires() {
        let shift = InputMap::button("shift", None, None, 0, 7);
        let mut plain = InputMap::button("play", Some(1), None, 0, 0);
        plain.shift = Some(false);
        let mut shifted = InputMap::button("sync", Some(1), None, 0, 0);
        shifted.shift = Some(true);
        let mut d = Decoder::new(&mapping(vec![shift, plain, shifted]));
        let ev = d.process(&[0b0000_0001]);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].action, Action::Play { deck: 0 });
        assert!(d.process(&[0]).len() == 1); // release of play
        assert!(d.process(&[0b1000_0000]).is_empty());
        assert!(d.shift());
        let ev = d.process(&[0b1000_0001]);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].action, Action::Sync { deck: 0 });
        assert!(ev[0].shift);
        d.process(&[0]);
        assert!(!d.shift());
    }

    #[test]
    fn a_button_on_a_continuous_action_acts_as_absolute() {
        let mut d = Decoder::new(&mapping(vec![InputMap::button("crossfader", None, None, 0, 0)]));
        let ev = first(d.process(&[1]));
        assert!(ev.pressed && !ev.relative && ev.value == 1.0);
    }

    #[test]
    fn reset_forgets_baselines() {
        let mut d = Decoder::new(&mapping(vec![input("volume", InputKind::Absolute, 0, 8)]));
        d.process(&[1]);
        assert_eq!(d.process(&[2]).len(), 1);
        d.reset();
        assert!(d.process(&[3]).is_empty());
    }

    #[test]
    fn hostile_reports_never_panic() {
        let mut inputs = vec![
            input("volume", InputKind::Absolute, 3, 32),
            input("jog", InputKind::Jog, 5, 16),
            input("browse", InputKind::Relative, 7, 12),
            InputMap::button("play", Some(1), Some(1), 9, 7),
        ];
        inputs[2].encoding = Encoding::Delta;
        let mut d = Decoder::new(&mapping(inputs));
        let mut x = 0x12345678u32;
        for len in 0..40usize {
            for _ in 0..50 {
                let r: Vec<u8> = (0..len)
                    .map(|_| {
                        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                        (x >> 24) as u8
                    })
                    .collect();
                d.process(&r);
                d.tick(f64::from(x % 1000) / 100.0);
            }
        }
    }
}
