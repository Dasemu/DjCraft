//! The whole test plugin: CLAP is a C ABI, so every entry point is an `extern "C"` function that
//! dereferences pointers handed over by the host. Nothing here may panic (a panic cannot unwind
//! across `extern "C"`), so every lookup is checked.

use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{
    clap_event_header, clap_event_param_value, clap_input_events, clap_output_events,
    CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE, CLAP_TRANSPORT_HAS_TEMPO,
};
use clap_sys::ext::audio_ports::{
    clap_audio_port_info, clap_plugin_audio_ports, CLAP_AUDIO_PORT_IS_MAIN, CLAP_EXT_AUDIO_PORTS,
};
use clap_sys::ext::latency::{clap_plugin_latency, CLAP_EXT_LATENCY};
use clap_sys::ext::log::{clap_host_log, CLAP_EXT_LOG, CLAP_LOG_INFO};
use clap_sys::ext::params::{
    clap_param_info, clap_plugin_params, CLAP_EXT_PARAMS, CLAP_PARAM_IS_AUTOMATABLE, CLAP_PARAM_IS_HIDDEN,
    CLAP_PARAM_IS_READONLY, CLAP_PARAM_IS_STEPPED,
};
use clap_sys::ext::state::{clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::ext::thread_check::{clap_host_thread_check, CLAP_EXT_THREAD_CHECK};
use clap_sys::factory::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::host::clap_host;
use clap_sys::id::{clap_id, CLAP_INVALID_ID};
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{clap_process, clap_process_status, CLAP_PROCESS_CONTINUE, CLAP_PROCESS_ERROR};
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::CLAP_VERSION;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

const GAIN: clap_id = 1;
const FAULT: clap_id = 2;
const HIDDEN: clap_id = 3;
const TEMPO_SEEN: clap_id = 4;
const THREAD_ERRORS: clap_id = 5;
const LATENCY: u32 = 32;
/// State blob: this magic, then the gain as a little-endian f64.
const STATE_MAGIC: &[u8; 4] = b"DJTG";

/// A NULL-terminated feature list (`Sync` so it can be a static).
struct Features<const N: usize>([*const c_char; N]);
// SAFETY: the pointers refer to static, immutable C string literals.
unsafe impl<const N: usize> Sync for Features<N> {}

static EFFECT_FEATURES: Features<3> =
    Features([c"audio-effect".as_ptr(), c"stereo".as_ptr(), std::ptr::null()]);
static SYNTH_FEATURES: Features<2> = Features([c"instrument".as_ptr(), std::ptr::null()]);

const fn descriptor(
    id: &'static CStr,
    name: &'static CStr,
    features: *const *const c_char,
) -> clap_plugin_descriptor {
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: id.as_ptr(),
        name: name.as_ptr(),
        vendor: c"DjCraft tests".as_ptr(),
        url: std::ptr::null(),
        manual_url: std::ptr::null(),
        support_url: std::ptr::null(),
        version: c"1.0.0".as_ptr(),
        description: c"Test plugin for DjCraft's CLAP host".as_ptr(),
        features,
    }
}

/// A descriptor holding raw pointers to static data, so it can be a static.
struct Desc(clap_plugin_descriptor);
// SAFETY: every pointer in the descriptor refers to static, immutable data.
unsafe impl Sync for Desc {}

static GAIN_DESC: Desc =
    Desc(descriptor(c"org.djcraft.test.gain", c"DjCraft Test Gain", EFFECT_FEATURES.0.as_ptr()));
static SURROUND_DESC: Desc =
    Desc(descriptor(c"org.djcraft.test.surround", c"DjCraft Test Surround", EFFECT_FEATURES.0.as_ptr()));
static SYNTH_DESC: Desc =
    Desc(descriptor(c"org.djcraft.test.synth", c"DjCraft Test Synth", SYNTH_FEATURES.0.as_ptr()));

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Gain,
    Surround,
    Synth,
}

/// One plugin instance. Values the main thread and the audio thread share are atomics.
struct Plugin {
    clap: clap_plugin,
    host: *const clap_host,
    kind: Kind,
    gain: AtomicU64,
    fault: AtomicU32,
    tempo_seen: AtomicU64,
    thread_errors: AtomicU32,
    active: AtomicBool,
    processing: AtomicBool,
}

fn load_f64(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Ordering::Relaxed))
}

fn store_f64(a: &AtomicU64, v: f64) {
    a.store(v.to_bits(), Ordering::Relaxed);
}

/// SAFETY contract: `p` is null or a `clap_plugin` created by `create_plugin` below, whose
/// `plugin_data` points to its boxed `Plugin`, not yet destroyed.
unsafe fn this<'a>(p: *const clap_plugin) -> Option<&'a Plugin> {
    if p.is_null() {
        return None;
    }
    // SAFETY: per the contract, `p` is one of our live instances.
    let data = unsafe { (*p).plugin_data } as *const Plugin;
    // SAFETY: `plugin_data` points to the live boxed `Plugin`.
    unsafe { data.as_ref() }
}

impl Plugin {
    /// Asks the host's `clap.thread-check` whether this is the expected thread and counts a
    /// violation when the host says it is not.
    fn check_thread(&self, audio: bool) {
        // SAFETY: `host` is the pointer the host passed to `create_plugin`, valid for the life of
        // the instance (CLAP contract).
        let Some(host) = (unsafe { self.host.as_ref() }) else { return };
        let Some(get_ext) = host.get_extension else { return };
        // SAFETY: valid host and a static NUL-terminated id.
        let ext =
            unsafe { get_ext(self.host, CLAP_EXT_THREAD_CHECK.as_ptr()) } as *const clap_host_thread_check;
        // SAFETY: null or the host's static extension table.
        let Some(tc) = (unsafe { ext.as_ref() }) else { return };
        let f = if audio { tc.is_audio_thread } else { tc.is_main_thread };
        if let Some(f) = f {
            // SAFETY: valid host.
            if !unsafe { f(self.host) } {
                self.thread_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn log(&self, msg: &CStr) {
        // SAFETY: see `check_thread`.
        let Some(host) = (unsafe { self.host.as_ref() }) else { return };
        let Some(get_ext) = host.get_extension else { return };
        // SAFETY: valid host and a static NUL-terminated id.
        let ext = unsafe { get_ext(self.host, CLAP_EXT_LOG.as_ptr()) } as *const clap_host_log;
        // SAFETY: null or the host's static extension table.
        if let Some(log) = unsafe { ext.as_ref() }.and_then(|l| l.log) {
            // SAFETY: valid host and a NUL-terminated message.
            unsafe { log(self.host, CLAP_LOG_INFO, msg.as_ptr()) };
        }
    }

    fn apply_event(&self, h: &clap_event_header) {
        if h.space_id != CLAP_CORE_EVENT_SPACE_ID
            || h.type_ != CLAP_EVENT_PARAM_VALUE
            || (h.size as usize) < std::mem::size_of::<clap_event_param_value>()
        {
            return;
        }
        // SAFETY: the header says this is a complete parameter value event (type and size checked).
        let e = unsafe { &*(h as *const clap_event_header).cast::<clap_event_param_value>() };
        match e.param_id {
            GAIN => store_f64(&self.gain, e.value.clamp(0.0, 2.0)),
            FAULT => self.fault.store(e.value.round().clamp(0.0, 2.0) as u32, Ordering::Relaxed),
            _ => {}
        }
    }
}

unsafe extern "C" fn plugin_init(p: *const clap_plugin) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    pl.check_thread(false);
    pl.log(c"test plugin init");
    true
}

unsafe extern "C" fn plugin_destroy(p: *const clap_plugin) {
    if p.is_null() {
        return;
    }
    // SAFETY: the host passes back the instance it created.
    let data = unsafe { (*p).plugin_data } as *mut Plugin;
    if !data.is_null() {
        // SAFETY: `data` came from `Box::into_raw` in `create_plugin`; CLAP destroys once.
        drop(unsafe { Box::from_raw(data) });
    }
}

unsafe extern "C" fn plugin_activate(p: *const clap_plugin, sample_rate: f64, min: u32, max: u32) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    pl.check_thread(false);
    if pl.active.load(Ordering::Relaxed)
        || !sample_rate.is_finite()
        || sample_rate <= 0.0
        || min == 0
        || max < min
    {
        return false;
    }
    pl.active.store(true, Ordering::Relaxed);
    true
}

unsafe extern "C" fn plugin_deactivate(p: *const clap_plugin) {
    // SAFETY: the host passes back the instance it created.
    if let Some(pl) = unsafe { this(p) } {
        pl.check_thread(false);
        if pl.processing.load(Ordering::Relaxed) {
            pl.thread_errors.fetch_add(1, Ordering::Relaxed);
        }
        pl.active.store(false, Ordering::Relaxed);
    }
}

unsafe extern "C" fn plugin_start_processing(p: *const clap_plugin) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    pl.check_thread(true);
    if !pl.active.load(Ordering::Relaxed) {
        return false;
    }
    pl.processing.store(true, Ordering::Relaxed);
    true
}

unsafe extern "C" fn plugin_stop_processing(p: *const clap_plugin) {
    // SAFETY: the host passes back the instance it created.
    if let Some(pl) = unsafe { this(p) } {
        pl.check_thread(true);
        pl.processing.store(false, Ordering::Relaxed);
    }
}

unsafe extern "C" fn plugin_reset(p: *const clap_plugin) {
    // SAFETY: the host passes back the instance it created.
    if let Some(pl) = unsafe { this(p) } {
        pl.check_thread(true);
    }
}

unsafe extern "C" fn plugin_process(
    p: *const clap_plugin,
    process: *const clap_process,
) -> clap_process_status {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return CLAP_PROCESS_ERROR };
    // SAFETY: the host passes a valid process struct for the duration of the call.
    let Some(pr) = (unsafe { process.as_ref() }) else { return CLAP_PROCESS_ERROR };
    pl.check_thread(true);
    if !pl.processing.load(Ordering::Relaxed) {
        pl.thread_errors.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: null or the host's transport event, valid for the call.
    if let Some(t) = unsafe { pr.transport.as_ref() } {
        if t.flags & CLAP_TRANSPORT_HAS_TEMPO != 0 {
            store_f64(&pl.tempo_seen, t.tempo);
        }
    }
    // SAFETY: the host's input event list, valid for the call.
    if let Some(ev) = unsafe { pr.in_events.as_ref() } {
        if let (Some(size), Some(get)) = (ev.size, ev.get) {
            // SAFETY: valid list.
            let n = unsafe { size(pr.in_events) };
            for i in 0..n {
                // SAFETY: index below the size; the host returns a valid header or null.
                if let Some(h) = unsafe { get(pr.in_events, i).as_ref() } {
                    pl.apply_event(h);
                }
            }
        }
    }
    if pl.kind != Kind::Gain || pr.audio_inputs_count != 1 || pr.audio_outputs_count != 1 {
        return CLAP_PROCESS_ERROR;
    }
    let fault = pl.fault.load(Ordering::Relaxed);
    if fault == 2 {
        return CLAP_PROCESS_ERROR;
    }
    let gain = load_f64(&pl.gain) as f32;
    let frames = pr.frames_count as usize;
    // SAFETY: the counts checked above say there is one buffer on each side.
    let (inp, out) = unsafe { (&*pr.audio_inputs, &*pr.audio_outputs) };
    if inp.channel_count != 2 || out.channel_count != 2 || inp.data32.is_null() || out.data32.is_null() {
        return CLAP_PROCESS_ERROR;
    }
    for c in 0..2 {
        // SAFETY: both buffers have two channels (checked) of `frames` samples each (CLAP contract).
        let (src, dst) = unsafe { (*inp.data32.add(c), *out.data32.add(c)) };
        if src.is_null() || dst.is_null() {
            return CLAP_PROCESS_ERROR;
        }
        for i in 0..frames {
            // SAFETY: `i < frames`, the length of both channel buffers.
            unsafe { *dst.add(i) = *src.add(i) * gain };
        }
        if fault == 1 && frames > 0 {
            // SAFETY: index 0 is inside a non-empty buffer.
            unsafe { *dst = f32::NAN };
        }
    }
    CLAP_PROCESS_CONTINUE
}

// ---- parameters ----

unsafe extern "C" fn params_count(p: *const clap_plugin) -> u32 {
    // SAFETY: the host passes back the instance it created.
    match unsafe { this(p) } {
        Some(pl) if pl.kind == Kind::Gain => 5,
        _ => 0,
    }
}

fn write_str(dst: &mut [c_char], s: &CStr) {
    let bytes = s.to_bytes_with_nul();
    if bytes.len() > dst.len() {
        return;
    }
    for (d, b) in dst.iter_mut().zip(bytes) {
        *d = *b as c_char;
    }
}

unsafe extern "C" fn params_get_info(_p: *const clap_plugin, index: u32, info: *mut clap_param_info) -> bool {
    // SAFETY: the host passes a writable struct (or null, handled).
    let Some(info) = (unsafe { info.as_mut() }) else { return false };
    let (id, name, flags, min, max, default): (clap_id, &CStr, u32, f64, f64, f64) = match index {
        0 => (GAIN, c"Gain", CLAP_PARAM_IS_AUTOMATABLE, 0.0, 2.0, 1.0),
        1 => (FAULT, c"Fault", CLAP_PARAM_IS_STEPPED, 0.0, 2.0, 0.0),
        2 => (HIDDEN, c"Hidden", CLAP_PARAM_IS_HIDDEN, 0.0, 1.0, 0.0),
        3 => (TEMPO_SEEN, c"Tempo seen", CLAP_PARAM_IS_READONLY, 0.0, 1000.0, 0.0),
        4 => {
            (THREAD_ERRORS, c"Thread errors", CLAP_PARAM_IS_READONLY | CLAP_PARAM_IS_STEPPED, 0.0, 1.0e6, 0.0)
        }
        _ => return false,
    };
    info.id = id;
    info.flags = flags;
    info.cookie = std::ptr::null_mut();
    write_str(&mut info.name, name);
    write_str(&mut info.module, c"");
    info.min_value = min;
    info.max_value = max;
    info.default_value = default;
    true
}

unsafe extern "C" fn params_get_value(p: *const clap_plugin, id: clap_id, out: *mut f64) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    pl.check_thread(false);
    let v = match id {
        GAIN => load_f64(&pl.gain),
        FAULT => f64::from(pl.fault.load(Ordering::Relaxed)),
        HIDDEN => 0.0,
        TEMPO_SEEN => load_f64(&pl.tempo_seen),
        THREAD_ERRORS => f64::from(pl.thread_errors.load(Ordering::Relaxed)),
        _ => return false,
    };
    // SAFETY: the host passes a writable f64 (or null, handled).
    match unsafe { out.as_mut() } {
        Some(o) => {
            *o = v;
            true
        }
        None => false,
    }
}

unsafe extern "C" fn params_value_to_text(
    _p: *const clap_plugin,
    id: clap_id,
    value: f64,
    buf: *mut c_char,
    cap: u32,
) -> bool {
    if id != FAULT || buf.is_null() || cap < 8 {
        return false;
    }
    let text: &CStr = match value.round() as i64 {
        0 => c"None",
        1 => c"NaN",
        _ => c"Error",
    };
    // SAFETY: the host provides `cap` (>= 8) writable bytes; every label fits with its NUL.
    let dst = unsafe { std::slice::from_raw_parts_mut(buf, cap as usize) };
    write_str(dst, text);
    true
}

unsafe extern "C" fn params_flush(
    p: *const clap_plugin,
    inp: *const clap_input_events,
    _out: *const clap_output_events,
) {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return };
    // SAFETY: the host's event list, valid for the call.
    let Some(ev) = (unsafe { inp.as_ref() }) else { return };
    let (Some(size), Some(get)) = (ev.size, ev.get) else { return };
    // SAFETY: valid list.
    for i in 0..unsafe { size(inp) } {
        // SAFETY: index below the size.
        if let Some(h) = unsafe { get(inp, i).as_ref() } {
            pl.apply_event(h);
        }
    }
}

static PARAMS: clap_plugin_params = clap_plugin_params {
    count: Some(params_count),
    get_info: Some(params_get_info),
    get_value: Some(params_get_value),
    value_to_text: Some(params_value_to_text),
    text_to_value: None,
    flush: Some(params_flush),
};

// ---- audio ports ----

unsafe extern "C" fn ports_count(p: *const clap_plugin, is_input: bool) -> u32 {
    // SAFETY: the host passes back the instance it created.
    match unsafe { this(p) } {
        Some(pl) if pl.kind == Kind::Synth && is_input => 0,
        Some(_) => 1,
        None => 0,
    }
}

unsafe extern "C" fn ports_get(
    p: *const clap_plugin,
    index: u32,
    is_input: bool,
    info: *mut clap_audio_port_info,
) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    // SAFETY: the host passes a writable struct (or null, handled).
    let Some(info) = (unsafe { info.as_mut() }) else { return false };
    if index != 0 || (pl.kind == Kind::Synth && is_input) {
        return false;
    }
    info.id = u32::from(is_input);
    write_str(&mut info.name, c"main");
    info.flags = CLAP_AUDIO_PORT_IS_MAIN;
    info.channel_count = if pl.kind == Kind::Surround { 6 } else { 2 };
    info.port_type = std::ptr::null();
    info.in_place_pair = CLAP_INVALID_ID;
    true
}

static PORTS: clap_plugin_audio_ports =
    clap_plugin_audio_ports { count: Some(ports_count), get: Some(ports_get) };

// ---- latency and state ----

unsafe extern "C" fn latency_get(_p: *const clap_plugin) -> u32 {
    LATENCY
}

static LATENCY_EXT: clap_plugin_latency = clap_plugin_latency { get: Some(latency_get) };

unsafe extern "C" fn state_save(p: *const clap_plugin, stream: *const clap_ostream) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    // SAFETY: the host's stream, valid for the call.
    let Some(write) = (unsafe { stream.as_ref() }).and_then(|s| s.write) else { return false };
    let mut bytes = [0u8; 12];
    bytes[..4].copy_from_slice(STATE_MAGIC);
    bytes[4..].copy_from_slice(&load_f64(&pl.gain).to_le_bytes());
    // Two writes, to make the host append.
    // SAFETY: valid stream; each slice is readable for the length given.
    let a = unsafe { write(stream, bytes.as_ptr().cast(), 3) };
    // SAFETY: as above.
    let b = unsafe { write(stream, bytes[3..].as_ptr().cast(), 9) };
    a == 3 && b == 9
}

unsafe extern "C" fn state_load(p: *const clap_plugin, stream: *const clap_istream) -> bool {
    // SAFETY: the host passes back the instance it created.
    let Some(pl) = (unsafe { this(p) }) else { return false };
    // SAFETY: the host's stream, valid for the call.
    let Some(read) = (unsafe { stream.as_ref() }).and_then(|s| s.read) else { return false };
    let mut bytes = [0u8; 13];
    let mut got = 0usize;
    while got < bytes.len() {
        let Some(rest) = bytes.get_mut(got..) else { break };
        // SAFETY: valid stream; `rest` is writable for its length.
        let n = unsafe { read(stream, rest.as_mut_ptr().cast(), rest.len() as u64) };
        if n <= 0 {
            break;
        }
        got += n as usize;
    }
    if got != 12 || &bytes[..4] != STATE_MAGIC {
        return false;
    }
    let mut g = [0u8; 8];
    g.copy_from_slice(&bytes[4..12]);
    let gain = f64::from_le_bytes(g);
    if !(0.0..=2.0).contains(&gain) {
        return false;
    }
    store_f64(&pl.gain, gain);
    true
}

static STATE: clap_plugin_state = clap_plugin_state { save: Some(state_save), load: Some(state_load) };

unsafe extern "C" fn plugin_get_extension(p: *const clap_plugin, id: *const c_char) -> *const c_void {
    if id.is_null() {
        return std::ptr::null();
    }
    // SAFETY: extension ids are NUL-terminated strings (CLAP contract).
    let id = unsafe { CStr::from_ptr(id) };
    // SAFETY: the host passes back the instance it created.
    let kind = match unsafe { this(p) } {
        Some(pl) => pl.kind,
        None => return std::ptr::null(),
    };
    if id == CLAP_EXT_AUDIO_PORTS {
        (&PORTS as *const clap_plugin_audio_ports).cast()
    } else if id == CLAP_EXT_PARAMS {
        (&PARAMS as *const clap_plugin_params).cast()
    } else if id == CLAP_EXT_LATENCY && kind == Kind::Gain {
        (&LATENCY_EXT as *const clap_plugin_latency).cast()
    } else if id == CLAP_EXT_STATE && kind == Kind::Gain {
        (&STATE as *const clap_plugin_state).cast()
    } else {
        std::ptr::null()
    }
}

unsafe extern "C" fn plugin_on_main_thread(_p: *const clap_plugin) {}

// ---- factory and entry ----

unsafe extern "C" fn factory_count(_f: *const clap_plugin_factory) -> u32 {
    3
}

unsafe extern "C" fn factory_descriptor(
    _f: *const clap_plugin_factory,
    index: u32,
) -> *const clap_plugin_descriptor {
    match index {
        0 => &GAIN_DESC.0,
        1 => &SURROUND_DESC.0,
        2 => &SYNTH_DESC.0,
        _ => std::ptr::null(),
    }
}

unsafe extern "C" fn factory_create(
    _f: *const clap_plugin_factory,
    host: *const clap_host,
    id: *const c_char,
) -> *const clap_plugin {
    if id.is_null() || host.is_null() {
        return std::ptr::null();
    }
    // SAFETY: the plugin id is a NUL-terminated string (CLAP contract).
    let id = unsafe { CStr::from_ptr(id) };
    let (desc, kind) = if id == c"org.djcraft.test.gain" {
        (&GAIN_DESC.0, Kind::Gain)
    } else if id == c"org.djcraft.test.surround" {
        (&SURROUND_DESC.0, Kind::Surround)
    } else if id == c"org.djcraft.test.synth" {
        (&SYNTH_DESC.0, Kind::Synth)
    } else {
        return std::ptr::null();
    };
    let plugin = Box::into_raw(Box::new(Plugin {
        clap: clap_plugin {
            desc,
            plugin_data: std::ptr::null_mut(),
            init: Some(plugin_init),
            destroy: Some(plugin_destroy),
            activate: Some(plugin_activate),
            deactivate: Some(plugin_deactivate),
            start_processing: Some(plugin_start_processing),
            stop_processing: Some(plugin_stop_processing),
            reset: Some(plugin_reset),
            process: Some(plugin_process),
            get_extension: Some(plugin_get_extension),
            on_main_thread: Some(plugin_on_main_thread),
        },
        host,
        kind,
        gain: AtomicU64::new(1.0f64.to_bits()),
        fault: AtomicU32::new(0),
        tempo_seen: AtomicU64::new(0),
        thread_errors: AtomicU32::new(0),
        active: AtomicBool::new(false),
        processing: AtomicBool::new(false),
    }));
    // SAFETY: `plugin` was just allocated by `Box::into_raw` and is uniquely ours until returned.
    unsafe {
        (*plugin).clap.plugin_data = plugin.cast();
        &(*plugin).clap
    }
}

static FACTORY: clap_plugin_factory = clap_plugin_factory {
    get_plugin_count: Some(factory_count),
    get_plugin_descriptor: Some(factory_descriptor),
    create_plugin: Some(factory_create),
};

unsafe extern "C" fn entry_init(_path: *const c_char) -> bool {
    true
}

unsafe extern "C" fn entry_deinit() {}

unsafe extern "C" fn entry_get_factory(id: *const c_char) -> *const c_void {
    if id.is_null() {
        return std::ptr::null();
    }
    // SAFETY: factory ids are NUL-terminated strings (CLAP contract).
    if unsafe { CStr::from_ptr(id) } == CLAP_PLUGIN_FACTORY_ID {
        (&FACTORY as *const clap_plugin_factory).cast()
    } else {
        std::ptr::null()
    }
}

/// The CLAP entry point the host looks up by name.
#[no_mangle]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(entry_init),
    deinit: Some(entry_deinit),
    get_factory: Some(entry_get_factory),
};
