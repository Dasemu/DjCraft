//! The host side of CLAP: the callbacks a plugin may call, and the extensions DjCraft offers
//! (`clap.log`, `clap.thread-check`, `clap.params`, `clap.state`, `clap.latency`).
//!
//! Adapted from SoundCraft's `crates/clap-host/src/ffi/host.rs` (storytold/soundcraft at
//! a67a0632809021f7745cd20ddfb0ef1389759717, Copyright (c) 2026 ArtCraft Team and the SoundCraft
//! contributors, MIT OR Apache-2.0); see `../ffi.rs` for what changed.

use super::{read_cstr, role, ROLE_AUDIO, ROLE_MAIN};
use clap_sys::ext::latency::{clap_host_latency, CLAP_EXT_LATENCY};
use clap_sys::ext::log::{
    clap_host_log, clap_log_severity, CLAP_LOG_ERROR, CLAP_LOG_FATAL, CLAP_LOG_WARNING,
};
use clap_sys::ext::log::{CLAP_EXT_LOG, CLAP_LOG_HOST_MISBEHAVING, CLAP_LOG_PLUGIN_MISBEHAVING};
use clap_sys::ext::params::{
    clap_host_params, clap_param_clear_flags, clap_param_rescan_flags, CLAP_EXT_PARAMS,
};
use clap_sys::ext::state::{clap_host_state, CLAP_EXT_STATE};
use clap_sys::ext::thread_check::{clap_host_thread_check, CLAP_EXT_THREAD_CHECK};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Flags a plugin raises through the host callbacks (from any thread), read on the main thread.
#[derive(Default)]
pub(crate) struct HostState {
    /// `request_restart`: the plugin wants to be deactivated and activated again.
    pub restart: AtomicBool,
    /// `request_callback`: call `on_main_thread`.
    pub callback: AtomicBool,
    /// `clap_host_latency.changed`.
    pub latency_changed: AtomicBool,
    /// `clap_host_params.rescan`.
    pub params_rescan: AtomicBool,
    /// `clap_host_state.mark_dirty`.
    pub dirty: AtomicBool,
    /// Log messages dropped because they were sent from the audio thread.
    pub log_dropped: AtomicU32,
}

/// SAFETY contract: `host` is null or one of our `clap_host` structs, whose `host_data` points
/// to the `HostState` owned by the same `Instance`.
unsafe fn state<'a>(host: *const clap_host) -> Option<&'a HostState> {
    if host.is_null() {
        return None;
    }
    // SAFETY: non-null host created by `Bundle::instantiate` (contract above).
    let data = unsafe { (*host).host_data } as *const HostState;
    // SAFETY: `host_data` points to the `HostState`, alive as long as the instance.
    unsafe { data.as_ref() }
}

fn raise(host: *const clap_host, flag: impl Fn(&HostState) -> &AtomicBool) {
    // SAFETY: the plugin passes back the host pointer we gave it.
    if let Some(s) = unsafe { state(host) } {
        flag(s).store(true, Ordering::Relaxed);
    }
}

pub(super) unsafe extern "C" fn host_request_restart(host: *const clap_host) {
    raise(host, |s| &s.restart);
}

/// DjCraft processes every active slot every block, so a request to process needs no action.
pub(super) unsafe extern "C" fn host_request_process(_host: *const clap_host) {}

pub(super) unsafe extern "C" fn host_request_callback(host: *const clap_host) {
    raise(host, |s| &s.callback);
}

unsafe extern "C" fn host_log(host: *const clap_host, severity: clap_log_severity, msg: *const c_char) {
    // The audio thread must not log (logging locks and allocates): count the message instead.
    if role() == ROLE_AUDIO {
        // SAFETY: the plugin passes back the host pointer we gave it.
        if let Some(s) = unsafe { state(host) } {
            s.log_dropped.fetch_add(1, Ordering::Relaxed);
        }
        return;
    }
    // SAFETY: CLAP passes a NUL-terminated message (or null, handled).
    let m = unsafe { read_cstr(msg) }.unwrap_or_default();
    match severity {
        CLAP_LOG_ERROR | CLAP_LOG_FATAL | CLAP_LOG_HOST_MISBEHAVING => log::error!("CLAP plugin: {m}"),
        CLAP_LOG_WARNING | CLAP_LOG_PLUGIN_MISBEHAVING => log::warn!("CLAP plugin: {m}"),
        _ => log::debug!("CLAP plugin: {m}"),
    }
}

unsafe extern "C" fn host_is_main_thread(_host: *const clap_host) -> bool {
    role() == ROLE_MAIN
}

unsafe extern "C" fn host_is_audio_thread(_host: *const clap_host) -> bool {
    role() == ROLE_AUDIO
}

unsafe extern "C" fn host_params_rescan(host: *const clap_host, _flags: clap_param_rescan_flags) {
    raise(host, |s| &s.params_rescan);
}

unsafe extern "C" fn host_params_clear(
    _host: *const clap_host,
    _id: clap_id,
    _flags: clap_param_clear_flags,
) {
}

/// Parameters are flushed by the next `process`, which runs every block.
unsafe extern "C" fn host_params_request_flush(_host: *const clap_host) {}

unsafe extern "C" fn host_latency_changed(host: *const clap_host) {
    raise(host, |s| &s.latency_changed);
}

unsafe extern "C" fn host_state_mark_dirty(host: *const clap_host) {
    raise(host, |s| &s.dirty);
}

static HOST_LOG: clap_host_log = clap_host_log { log: Some(host_log) };

static HOST_THREAD_CHECK: clap_host_thread_check = clap_host_thread_check {
    is_main_thread: Some(host_is_main_thread),
    is_audio_thread: Some(host_is_audio_thread),
};

static HOST_PARAMS: clap_host_params = clap_host_params {
    rescan: Some(host_params_rescan),
    clear: Some(host_params_clear),
    request_flush: Some(host_params_request_flush),
};

static HOST_LATENCY: clap_host_latency = clap_host_latency { changed: Some(host_latency_changed) };

static HOST_STATE: clap_host_state = clap_host_state { mark_dirty: Some(host_state_mark_dirty) };

pub(super) unsafe extern "C" fn host_get_extension(
    _host: *const clap_host,
    id: *const c_char,
) -> *const c_void {
    if id.is_null() {
        return std::ptr::null();
    }
    // SAFETY: extension ids are NUL-terminated strings (CLAP contract); non-null checked above.
    let id = unsafe { CStr::from_ptr(id) };
    if id == CLAP_EXT_LOG {
        (&HOST_LOG as *const clap_host_log).cast()
    } else if id == CLAP_EXT_THREAD_CHECK {
        (&HOST_THREAD_CHECK as *const clap_host_thread_check).cast()
    } else if id == CLAP_EXT_PARAMS {
        (&HOST_PARAMS as *const clap_host_params).cast()
    } else if id == CLAP_EXT_LATENCY {
        (&HOST_LATENCY as *const clap_host_latency).cast()
    } else if id == CLAP_EXT_STATE {
        (&HOST_STATE as *const clap_host_state).cast()
    } else {
        // Everything else (GUI, note ports, …) is not offered: CLAP allows null.
        std::ptr::null()
    }
}
