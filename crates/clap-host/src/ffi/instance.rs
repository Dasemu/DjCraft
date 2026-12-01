//! A live plugin instance and the audio-thread processor that drives it.
//!
//! CLAP splits a plugin's functions by thread: `init`, `activate`, `deactivate`, the parameter
//! queries, `latency.get` and `state.save/load` are main-thread functions; `start_processing`,
//! `stop_processing`, `reset` and `process` are audio-thread functions. [`Instance`] exposes both
//! sets; the safe layer (`crate::effect`) calls the first only from its main-thread handle and the
//! second only from the processor the engine owns.
//!
//! Adapted from SoundCraft's `crates/clap-host/src/ffi/instance.rs` (storytold/soundcraft at
//! a67a0632809021f7745cd20ddfb0ef1389759717, Copyright (c) 2026 ArtCraft Team and the SoundCraft
//! contributors, MIT OR Apache-2.0); see `../ffi.rs` for what changed.

use super::bundle::Bundle;
use super::events::{
    in_events_get, in_events_size, istream_read, ostream_write, out_events_try_push, param_event,
    transport_event, ReadCursor,
};
use super::host::HostState;
use super::{
    mark_main_thread, read_name, AudioThreadScope, EVENT_CAP, MAX_PARAMS, MAX_PORTS, MAX_PORT_CHANNELS,
};
use crate::ClapError;
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::events::{clap_event_param_value, clap_input_events, clap_output_events};
use clap_sys::ext::audio_ports::{
    clap_audio_port_info, clap_plugin_audio_ports, CLAP_AUDIO_PORT_IS_MAIN, CLAP_EXT_AUDIO_PORTS,
};
use clap_sys::ext::latency::{clap_plugin_latency, CLAP_EXT_LATENCY};
use clap_sys::ext::params::{clap_param_info, clap_plugin_params, CLAP_EXT_PARAMS};
use clap_sys::ext::state::{clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use clap_sys::process::{clap_process, CLAP_PROCESS_ERROR};
use clap_sys::stream::{clap_istream, clap_ostream};
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What one audio port looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PortInfo {
    pub channels: u32,
    pub main: bool,
}

/// One parameter as reported by `clap_plugin_params.get_info` (validated: finite range).
#[derive(Debug, Clone)]
pub(crate) struct RawParam {
    pub id: u32,
    pub name: String,
    pub module: String,
    pub flags: u32,
    pub min: f64,
    pub max: f64,
    pub default: f64,
}

/// A live plugin instance plus the host struct it was created with.
pub(crate) struct Instance {
    plugin: *const clap_plugin,
    params: *const clap_plugin_params,
    ports: *const clap_plugin_audio_ports,
    latency: *const clap_plugin_latency,
    state_ext: *const clap_plugin_state,
    active: AtomicBool,
    processing: AtomicBool,
    // Drop order matters: the plugin is destroyed in `Drop::drop` first; then the host struct and
    // its state go, then the bundle (which keeps the code mapped).
    _host: Box<clap_host>,
    state: Arc<HostState>,
    _bundle: Arc<Bundle>,
}

// SAFETY: CLAP plugin instances may be used from several threads as long as each function is
// called on the thread kind it is documented for. The safe layer guarantees that: main-thread
// functions go through one handle that serialises them behind a mutex, and audio-thread functions
// through the single processor that owns the audio side. The raw pointers are vtables and the
// instance, alive until `Drop`, which runs once, when neither side uses the instance any more.
unsafe impl Send for Instance {}

// SAFETY: see `Send`; shared access never mutates Rust-side state except through atomics.
unsafe impl Sync for Instance {}

impl Instance {
    pub(super) fn new(
        plugin: *const clap_plugin,
        host: Box<clap_host>,
        state: Arc<HostState>,
        bundle: Arc<Bundle>,
    ) -> Self {
        Instance {
            plugin,
            params: std::ptr::null(),
            ports: std::ptr::null(),
            latency: std::ptr::null(),
            state_ext: std::ptr::null(),
            active: AtomicBool::new(false),
            processing: AtomicBool::new(false),
            _host: host,
            state,
            _bundle: bundle,
        }
    }

    fn vt(&self) -> clap_plugin {
        // SAFETY: `plugin` is non-null (checked at creation) and alive until `Drop`.
        unsafe { *self.plugin }
    }

    fn extension<T>(&self, id: &CStr) -> *const T {
        match self.vt().get_extension {
            // SAFETY: valid instance; `id` is a static NUL-terminated string.
            Some(f) => unsafe { f(self.plugin, id.as_ptr()) }.cast::<T>(),
            None => std::ptr::null(),
        }
    }

    /// `clap_plugin.init`, then the extension lookups (main thread, once).
    pub(super) fn init(&mut self) -> bool {
        let ok = match self.vt().init {
            // SAFETY: called exactly once, right after creation, as CLAP requires.
            Some(init) => unsafe { init(self.plugin) },
            None => false,
        };
        if ok {
            self.params = self.extension(CLAP_EXT_PARAMS);
            self.ports = self.extension(CLAP_EXT_AUDIO_PORTS);
            self.latency = self.extension(CLAP_EXT_LATENCY);
            self.state_ext = self.extension(CLAP_EXT_STATE);
        }
        ok
    }

    pub fn host_state(&self) -> &HostState {
        &self.state
    }

    pub fn has_audio_ports(&self) -> bool {
        !self.ports.is_null()
    }

    pub fn has_state(&self) -> bool {
        !self.state_ext.is_null()
    }

    // ---- main thread ------------------------------------------------------------------------

    /// Runs `on_main_thread` if the plugin asked for a callback.
    pub fn service_callback(&self) {
        mark_main_thread();
        if self.state.callback.swap(false, Ordering::Relaxed) {
            if let Some(f) = self.vt().on_main_thread {
                // SAFETY: valid instance; the plugin asked for this call via `request_callback`.
                unsafe { f(self.plugin) };
            }
        }
    }

    pub fn params(&self) -> Vec<RawParam> {
        mark_main_thread();
        // SAFETY: the extension pointer, when non-null, points to a static vtable in the plugin.
        let Some(p) = (unsafe { self.params.as_ref() }) else { return Vec::new() };
        let (Some(count), Some(get_info)) = (p.count, p.get_info) else { return Vec::new() };
        // SAFETY: vtable call with the instance it belongs to.
        let n = unsafe { count(self.plugin) }.min(MAX_PARAMS);
        let mut out = Vec::new();
        for i in 0..n {
            // SAFETY: `clap_param_info` is plain data (integers, floats, char arrays, a nullable
            // pointer); all-zero is a valid value.
            let mut info: clap_param_info = unsafe { std::mem::zeroed() };
            // SAFETY: index below the count; `info` is a valid, writable struct.
            if !unsafe { get_info(self.plugin, i, &mut info) } {
                continue;
            }
            let (min, max) = (info.min_value, info.max_value);
            if !(min.is_finite() && max.is_finite())
                || max < min
                || out.iter().any(|q: &RawParam| q.id == info.id)
            {
                continue;
            }
            let default =
                if info.default_value.is_finite() { info.default_value.clamp(min, max) } else { min };
            out.push(RawParam {
                id: info.id,
                name: read_name(&info.name),
                module: read_name(&info.module),
                flags: info.flags,
                min,
                max,
                default,
            });
        }
        out
    }

    pub fn param_value(&self, id: u32) -> Option<f64> {
        mark_main_thread();
        // SAFETY: see `params`.
        let p = unsafe { self.params.as_ref() }?;
        let get = p.get_value?;
        let mut v = 0.0f64;
        // SAFETY: valid instance; `v` is writable.
        (unsafe { get(self.plugin, id, &mut v) } && v.is_finite()).then_some(v)
    }

    pub fn value_text(&self, id: u32, value: f64) -> Option<String> {
        mark_main_thread();
        // SAFETY: see `params`.
        let p = unsafe { self.params.as_ref() }?;
        let f = p.value_to_text?;
        let mut buf = [0 as c_char; 128];
        // SAFETY: valid instance; we pass the buffer's true capacity.
        let ok = unsafe { f(self.plugin, id, value, buf.as_mut_ptr(), buf.len() as u32) };
        ok.then(|| read_name(&buf)).filter(|s| !s.is_empty())
    }

    /// The plugin's audio ports in one direction. More than `MAX_PORTS` ports or
    /// `MAX_PORT_CHANNELS` channels per port is an error: we never hand a plugin fewer ports or
    /// channels than it advertised.
    pub fn audio_ports(&self, is_input: bool) -> Result<Vec<PortInfo>, ClapError> {
        mark_main_thread();
        // SAFETY: see `params`.
        let Some(p) = (unsafe { self.ports.as_ref() }) else { return Ok(Vec::new()) };
        let (Some(count), Some(get)) = (p.count, p.get) else { return Ok(Vec::new()) };
        let dir = if is_input { "input" } else { "output" };
        // SAFETY: vtable call with its instance.
        let n = unsafe { count(self.plugin, is_input) };
        if n > MAX_PORTS {
            return Err(ClapError::Unsupported(format!(
                "{n} audio {dir} ports (at most {MAX_PORTS} supported)"
            )));
        }
        let mut out = Vec::new();
        for i in 0..n {
            // SAFETY: plain data; all-zero (null port_type pointer) is valid.
            let mut info: clap_audio_port_info = unsafe { std::mem::zeroed() };
            // SAFETY: index below the count; `info` is writable.
            if unsafe { get(self.plugin, i, is_input, &mut info) } {
                if info.channel_count > MAX_PORT_CHANNELS {
                    return Err(ClapError::Unsupported(format!(
                        "audio {dir} port {i} has {} channels (at most {MAX_PORT_CHANNELS} supported)",
                        info.channel_count
                    )));
                }
                out.push(PortInfo {
                    channels: info.channel_count,
                    main: info.flags & CLAP_AUDIO_PORT_IS_MAIN != 0,
                });
            } else {
                // Keep port indices aligned: an unreadable port still gets a (silent) buffer slot.
                out.push(PortInfo { channels: 0, main: false });
            }
        }
        Ok(out)
    }

    pub fn latency(&self) -> u32 {
        mark_main_thread();
        if !self.active.load(Ordering::Relaxed) {
            return 0;
        }
        // SAFETY: see `params`.
        match unsafe { self.latency.as_ref() }.and_then(|l| l.get) {
            // SAFETY: valid, active instance.
            Some(f) => unsafe { f(self.plugin) },
            None => 0,
        }
    }

    /// `clap_plugin_state.save` into memory (`None` without the extension or on failure).
    pub fn save_state(&self) -> Option<Vec<u8>> {
        mark_main_thread();
        // SAFETY: see `params`.
        let save = unsafe { self.state_ext.as_ref() }?.save?;
        let mut out: Vec<u8> = Vec::new();
        let stream =
            clap_ostream { ctx: (&mut out as *mut Vec<u8>).cast::<c_void>(), write: Some(ostream_write) };
        // SAFETY: valid instance; the stream and its Vec live on this frame for the call.
        let ok = unsafe { save(self.plugin, &stream) };
        ok.then_some(out)
    }

    /// `clap_plugin_state.load` from memory. `false` without the extension or when refused.
    pub fn load_state(&self, data: &[u8]) -> bool {
        mark_main_thread();
        // SAFETY: see `params`.
        let Some(load) = (unsafe { self.state_ext.as_ref() }).and_then(|s| s.load) else { return false };
        let mut cursor = ReadCursor { data, pos: 0 };
        let stream = clap_istream {
            ctx: (&mut cursor as *mut ReadCursor<'_>).cast::<c_void>(),
            read: Some(istream_read),
        };
        // SAFETY: valid instance; the stream and its cursor live on this frame for the call.
        unsafe { load(self.plugin, &stream) }
    }

    pub fn activate(&self, sample_rate: f64, min_frames: u32, max_frames: u32) -> Result<(), ClapError> {
        mark_main_thread();
        if self.active.load(Ordering::Relaxed) {
            return Ok(());
        }
        let f = self.vt().activate.ok_or_else(|| ClapError::Activate("the plugin has no activate".into()))?;
        // SAFETY: valid, inactive instance; arguments checked by the caller.
        if !unsafe { f(self.plugin, sample_rate, min_frames, max_frames) } {
            return Err(ClapError::Activate("the plugin refused to activate".into()));
        }
        self.active.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn deactivate(&self) {
        if self.active.swap(false, Ordering::Relaxed) {
            if let Some(f) = self.vt().deactivate {
                // SAFETY: valid, active instance, no longer processing (checked by `Drop`).
                unsafe { f(self.plugin) };
            }
        }
    }

    // ---- audio thread -----------------------------------------------------------------------

    pub fn is_processing(&self) -> bool {
        self.processing.load(Ordering::Relaxed)
    }

    fn start_processing(&self) -> bool {
        if self.processing.load(Ordering::Relaxed) {
            return true;
        }
        let ok = match self.vt().start_processing {
            // SAFETY: valid, active instance (checked by the caller).
            Some(f) => unsafe { f(self.plugin) },
            None => true,
        };
        self.processing.store(ok, Ordering::Relaxed);
        ok
    }

    pub fn stop_processing(&self) {
        let _scope = AudioThreadScope::enter();
        if self.processing.swap(false, Ordering::Relaxed) {
            if let Some(f) = self.vt().stop_processing {
                // SAFETY: valid instance in the processing state.
                unsafe { f(self.plugin) };
            }
        }
    }

    pub fn reset(&self) {
        let _scope = AudioThreadScope::enter();
        if self.active.load(Ordering::Relaxed) {
            if let Some(f) = self.vt().reset {
                // SAFETY: valid, active instance.
                unsafe { f(self.plugin) };
            }
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // Normally the processor stopped processing on the audio thread already; when the whole
        // engine is torn down it has not, and stopping here is the lesser evil.
        if self.processing.load(Ordering::Relaxed) {
            self.stop_processing();
        }
        mark_main_thread();
        self.deactivate();
        if let Some(f) = self.vt().destroy {
            // SAFETY: valid instance, deactivated above; destroyed exactly once.
            unsafe { f(self.plugin) };
        }
    }
}

// ---- audio buffers --------------------------------------------------------------------------

/// Planar f32 buffers for every audio port in one direction, with the pointer tables CLAP needs.
/// Allocated in `new`; `run` only rewrites pointers in place (no allocation).
struct PortBuffers {
    data: Vec<Vec<Vec<f32>>>,
    ptrs: Vec<Vec<*mut f32>>,
    bufs: Vec<clap_audio_buffer>,
}

impl PortBuffers {
    fn new(channels: &[u32], frames: usize) -> PortBuffers {
        let data: Vec<Vec<Vec<f32>>> = channels
            .iter()
            .take(MAX_PORTS as usize)
            .map(|&c| (0..c.min(MAX_PORT_CHANNELS)).map(|_| vec![0.0; frames]).collect())
            .collect();
        let ptrs = data.iter().map(|p| vec![std::ptr::null_mut(); p.len()]).collect();
        let bufs = data
            .iter()
            .map(|_| clap_audio_buffer {
                data32: std::ptr::null_mut(),
                data64: std::ptr::null_mut(),
                channel_count: 0,
                latency: 0,
                constant_mask: 0,
            })
            .collect();
        PortBuffers { data, ptrs, bufs }
    }

    /// Points the CLAP tables at the current data (no allocation).
    fn refresh(&mut self) {
        for ((d, p), b) in self.data.iter_mut().zip(self.ptrs.iter_mut()).zip(self.bufs.iter_mut()) {
            for (dc, pc) in d.iter_mut().zip(p.iter_mut()) {
                *pc = dc.as_mut_ptr();
            }
            b.data32 = p.as_mut_ptr();
            b.data64 = std::ptr::null_mut();
            b.channel_count = u32::try_from(p.len()).unwrap_or(0);
            b.constant_mask = 0;
        }
    }

    /// A plugin may mark an output channel constant and fill only its first sample.
    fn expand_constant(&mut self, frames: usize) {
        for (d, b) in self.data.iter_mut().zip(self.bufs.iter()) {
            for (c, ch) in d.iter_mut().enumerate().take(64) {
                if b.constant_mask & (1u64 << c) != 0 {
                    if let Some(&first) = ch.first() {
                        ch.iter_mut().take(frames).for_each(|s| *s = first);
                    }
                }
            }
        }
    }
}

/// The deck transport for one block.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Transport {
    pub tempo: f64,
    pub beats: f64,
    pub playing: bool,
}

/// The audio-thread side of an instance: preallocated port buffers and event list.
pub(crate) struct Processor {
    inputs: PortBuffers,
    outputs: PortBuffers,
    events: Vec<clap_event_param_value>,
    max_frames: usize,
    steady: i64,
}

// SAFETY: the raw pointers in the buffer tables only ever point into buffers this struct owns;
// moving it to another thread moves that ownership with it.
unsafe impl Send for Processor {}

impl Processor {
    pub fn new(inputs: &[u32], outputs: &[u32], max_frames: usize) -> Processor {
        Processor {
            inputs: PortBuffers::new(inputs, max_frames),
            outputs: PortBuffers::new(outputs, max_frames),
            events: Vec::with_capacity(EVENT_CAP),
            max_frames,
            steady: 0,
        }
    }

    pub fn input_mut(&mut self, port: usize, ch: usize) -> Option<&mut [f32]> {
        self.inputs.data.get_mut(port).and_then(|p| p.get_mut(ch)).map(Vec::as_mut_slice)
    }

    pub fn output(&self, port: usize, ch: usize) -> Option<&[f32]> {
        self.outputs.data.get(port).and_then(|p| p.get(ch)).map(Vec::as_slice)
    }

    /// Queues a parameter change for the next block, replacing a pending change of the same
    /// parameter. `false` when the (preallocated) list is full.
    pub fn queue_param(&mut self, id: u32, value: f64) -> bool {
        if let Some(e) = self.events.iter_mut().find(|e| e.param_id == id) {
            e.value = value;
            return true;
        }
        if self.events.len() >= self.events.capacity() {
            return false;
        }
        self.events.push(param_event(id, value));
        true
    }

    /// One `clap_process` call over `frames` frames of the port buffers. Never allocates.
    pub fn run(&mut self, inst: &Instance, frames: usize, transport: Transport) -> Result<(), &'static str> {
        let _scope = AudioThreadScope::enter();
        if !inst.active.load(Ordering::Relaxed) {
            return Err("not active");
        }
        if frames == 0 || frames > self.max_frames {
            return Err("block larger than the activated size");
        }
        if !inst.start_processing() {
            return Err("start_processing failed");
        }
        let process = inst.vt().process.ok_or("the plugin has no process")?;
        self.inputs.refresh();
        self.outputs.refresh();
        let in_events = clap_input_events {
            ctx: (&self.events as *const Vec<clap_event_param_value>).cast_mut().cast::<c_void>(),
            size: Some(in_events_size),
            get: Some(in_events_get),
        };
        let out_events =
            clap_output_events { ctx: std::ptr::null_mut(), try_push: Some(out_events_try_push) };
        let transport = transport_event(transport.tempo, transport.beats, transport.playing);
        let p = clap_process {
            steady_time: self.steady,
            frames_count: u32::try_from(frames).unwrap_or(0),
            transport: &transport,
            audio_inputs: self.inputs.bufs.as_ptr(),
            audio_outputs: self.outputs.bufs.as_mut_ptr(),
            audio_inputs_count: u32::try_from(self.inputs.bufs.len()).unwrap_or(0),
            audio_outputs_count: u32::try_from(self.outputs.bufs.len()).unwrap_or(0),
            in_events: &in_events,
            out_events: &out_events,
        };
        // SAFETY: valid, active, processing instance. Every buffer pointer refers to `max_frames`
        // (>= `frames`) valid f32s owned by `self.inputs`/`self.outputs`, which are not touched
        // until the call returns; the event lists, their context and the transport live on this
        // stack frame or in `self.events`, also untouched until the call returns.
        let status = unsafe { process(inst.plugin, &p) };
        self.events.clear();
        self.steady = self.steady.saturating_add(i64::try_from(frames).unwrap_or(0));
        self.outputs.expand_constant(frames);
        if status == CLAP_PROCESS_ERROR {
            Err("the plugin reported a processing error")
        } else {
            Ok(())
        }
    }
}
