//! Event lists and state streams handed to plugins.
//!
//! Adapted from SoundCraft's `crates/clap-host/src/ffi/events.rs` (storytold/soundcraft at
//! a67a0632809021f7745cd20ddfb0ef1389759717, Copyright (c) 2026 ArtCraft Team and the SoundCraft
//! contributors, MIT OR Apache-2.0); see `../ffi.rs` for what changed.

use super::MAX_STATE_BYTES;
use clap_sys::events::{
    clap_event_header, clap_event_param_value, clap_event_transport, clap_input_events, clap_output_events,
    CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE, CLAP_EVENT_TRANSPORT,
    CLAP_TRANSPORT_HAS_BEATS_TIMELINE, CLAP_TRANSPORT_HAS_TEMPO, CLAP_TRANSPORT_HAS_TIME_SIGNATURE,
    CLAP_TRANSPORT_IS_PLAYING,
};
use clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;
use clap_sys::stream::{clap_istream, clap_ostream};
use std::ffi::c_void;

/// A parameter change at the start of a block, as CLAP wants it.
pub(super) fn param_event(id: u32, value: f64) -> clap_event_param_value {
    clap_event_param_value {
        header: clap_event_header {
            size: u32::try_from(std::mem::size_of::<clap_event_param_value>()).unwrap_or(u32::MAX),
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: CLAP_EVENT_PARAM_VALUE,
            flags: 0,
        },
        param_id: id,
        cookie: std::ptr::null_mut(),
        note_id: -1,
        port_index: -1,
        channel: -1,
        key: -1,
        value,
    }
}

/// The transport of a DJ deck: a tempo, a beat position on the deck's grid and the play state,
/// always in 4/4. Without a tempo the plugin gets no timeline at all.
pub(super) fn transport_event(tempo: f64, beats: f64, playing: bool) -> clap_event_transport {
    let fixed = |x: f64| {
        if x.is_finite() {
            (x * CLAP_BEATTIME_FACTOR as f64).round().clamp(i64::MIN as f64, i64::MAX as f64) as i64
        } else {
            0
        }
    };
    let has_tempo = tempo.is_finite() && tempo > 0.0;
    let mut flags = 0;
    if has_tempo {
        flags |=
            CLAP_TRANSPORT_HAS_TEMPO | CLAP_TRANSPORT_HAS_BEATS_TIMELINE | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
    }
    if playing {
        flags |= CLAP_TRANSPORT_IS_PLAYING;
    }
    let beats = if beats.is_finite() { beats } else { 0.0 };
    let bar = (beats / 4.0).floor();
    clap_event_transport {
        header: clap_event_header {
            size: u32::try_from(std::mem::size_of::<clap_event_transport>()).unwrap_or(u32::MAX),
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: CLAP_EVENT_TRANSPORT,
            flags: 0,
        },
        flags,
        song_pos_beats: if has_tempo { fixed(beats) } else { 0 },
        song_pos_seconds: 0,
        tempo: if has_tempo { tempo } else { 0.0 },
        tempo_inc: 0.0,
        loop_start_beats: 0,
        loop_end_beats: 0,
        loop_start_seconds: 0,
        loop_end_seconds: 0,
        bar_start: if has_tempo { fixed(bar * 4.0) } else { 0 },
        bar_number: if has_tempo { bar.clamp(i32::MIN as f64, i32::MAX as f64) as i32 } else { 0 },
        tsig_num: 4,
        tsig_denom: 4,
    }
}

/// `clap_input_events.size`: the context is the processor's event `Vec`.
pub(super) unsafe extern "C" fn in_events_size(list: *const clap_input_events) -> u32 {
    if list.is_null() {
        return 0;
    }
    // SAFETY: `list` is the `clap_input_events` built in `Processor::run`; its ctx is the event Vec,
    // not mutated while the plugin processes.
    let v = unsafe { ((*list).ctx as *const Vec<clap_event_param_value>).as_ref() };
    v.map_or(0, |v| u32::try_from(v.len()).unwrap_or(u32::MAX))
}

/// `clap_input_events.get`.
pub(super) unsafe extern "C" fn in_events_get(
    list: *const clap_input_events,
    index: u32,
) -> *const clap_event_header {
    if list.is_null() {
        return std::ptr::null();
    }
    // SAFETY: as in `in_events_size`.
    let v = unsafe { ((*list).ctx as *const Vec<clap_event_param_value>).as_ref() };
    // The header is the first field of the `repr(C)` event, so its address is the event's.
    v.and_then(|v| v.get(index as usize)).map_or(std::ptr::null(), |e| &e.header as *const clap_event_header)
}

/// `clap_output_events.try_push`: events from the plugin are accepted and ignored (DjCraft shows
/// no plugin GUI, so there are no edits to pick up).
pub(super) unsafe extern "C" fn out_events_try_push(
    _list: *const clap_output_events,
    _event: *const clap_event_header,
) -> bool {
    true
}

/// Read side of an in-memory state blob.
pub(super) struct ReadCursor<'a> {
    pub(super) data: &'a [u8],
    pub(super) pos: usize,
}

pub(super) unsafe extern "C" fn istream_read(
    stream: *const clap_istream,
    buffer: *mut c_void,
    size: u64,
) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    // SAFETY: `ctx` is the `ReadCursor` on `load_state`'s stack frame, alive during the call.
    let Some(c) = (unsafe { ((*stream).ctx as *mut ReadCursor<'_>).as_mut() }) else { return -1 };
    let rest = c.data.get(c.pos..).unwrap_or(&[]);
    let n = rest.len().min(usize::try_from(size).unwrap_or(usize::MAX));
    if let Some(src) = rest.get(..n) {
        // SAFETY: the plugin provides `size` >= `n` writable bytes at `buffer`; `src` is `n`
        // readable bytes of our own slice; they cannot overlap.
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), buffer.cast::<u8>(), n) };
    }
    c.pos += n;
    i64::try_from(n).unwrap_or(-1)
}

pub(super) unsafe extern "C" fn ostream_write(
    stream: *const clap_ostream,
    buffer: *const c_void,
    size: u64,
) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    // SAFETY: `ctx` is the output Vec on `save_state`'s stack frame, alive during the call.
    let Some(v) = (unsafe { ((*stream).ctx as *mut Vec<u8>).as_mut() }) else { return -1 };
    let Ok(n) = usize::try_from(size) else { return -1 };
    if v.len().saturating_add(n) > MAX_STATE_BYTES {
        return -1;
    }
    // SAFETY: the plugin provides `size` readable bytes at `buffer` for the call.
    let src = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), n) };
    v.extend_from_slice(src);
    i64::try_from(n).unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transport_reaches_clap_in_fixed_point_on_a_4_4_grid() {
        let e = transport_event(126.0, 9.5, true);
        assert_ne!(e.flags & CLAP_TRANSPORT_IS_PLAYING, 0);
        assert_ne!(e.flags & CLAP_TRANSPORT_HAS_TEMPO, 0);
        assert_eq!(e.song_pos_beats, 19 * CLAP_BEATTIME_FACTOR / 2);
        assert_eq!((e.bar_start, e.bar_number), (8 * CLAP_BEATTIME_FACTOR, 2));
        let none = transport_event(0.0, f64::NAN, false);
        assert_eq!(none.flags, 0, "no grid: no timeline and not playing");
    }
}
