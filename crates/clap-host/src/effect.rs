//! A loaded CLAP effect, split along the CLAP threading rules: [`ClapEffect`] is the audio-thread
//! half the engine owns (it implements [`PluginEffect`]); [`PluginHandle`] is the main-thread half
//! the application keeps for parameters, state, latency and fault reporting.

use crate::discovery::PluginDescriptor;
use crate::ffi::{Bundle, Instance, PortInfo, Processor, Transport};
use crate::ClapError;
use clap_sys::ext::params::{
    CLAP_PARAM_IS_BYPASS, CLAP_PARAM_IS_HIDDEN, CLAP_PARAM_IS_READONLY, CLAP_PARAM_IS_STEPPED,
};
use djcraft_dsp::effects::FxContext;
use djcraft_dsp::plugin::{PluginEffect, PluginFault, PluginStatus};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Highest sample rate a plugin is activated at.
const MAX_SAMPLE_RATE: f64 = 768_000.0;
/// Largest block a plugin is activated for.
const MAX_BLOCK: usize = 1 << 16;

/// How the engine will run the plugin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectSettings {
    /// Engine sample rate in Hz.
    pub sample_rate: f64,
    /// Largest block the engine hands an effect slot, in frames.
    pub max_block: usize,
}

/// One plugin parameter, for a generic editor.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamInfo {
    /// The plugin's own parameter id.
    pub id: u32,
    /// Display name (`module/name` when the plugin groups its parameters).
    pub name: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// Only whole steps between `min` and `max` are meaningful.
    pub stepped: bool,
    /// The plugin reports this value but does not accept changes.
    pub read_only: bool,
    /// The plugin's own bypass switch.
    pub bypass: bool,
}

/// What the plugin asked for since the last [`PluginHandle::service`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostRequests {
    /// The plugin wants to be restarted (deactivated and activated); the application reloads it.
    pub restart: bool,
    /// The plugin's state changed (save it again).
    pub dirty: bool,
    /// The parameter list or values changed (re-read with [`PluginHandle::params`]).
    pub params_changed: bool,
}

/// The instance both halves share.
struct Core {
    inst: Instance,
    /// Serialises main-thread calls. The audio thread never takes it.
    main: Mutex<()>,
    fault: AtomicU8,
}

impl Core {
    fn main(&self) -> MutexGuard<'_, ()> {
        self.main.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The audio-thread half of a loaded effect. Move it into the engine
/// (`Command::FxLoadPlugin`); it comes back through the engine's plugin garbage queue and must be
/// dropped on the main thread.
pub struct ClapEffect {
    core: Arc<Core>,
    proc: Processor,
    /// Channel count of every input port (to silence the ports we do not feed).
    in_ports: Vec<u32>,
    in_port: usize,
    in_ch: usize,
    out_port: usize,
    out_ch: usize,
    max_block: usize,
}

/// The main-thread half of a loaded effect.
pub struct PluginHandle {
    core: Arc<Core>,
    descriptor: PluginDescriptor,
    params: Vec<ParamInfo>,
    latency: u32,
    state_warning: Option<String>,
}

fn pick_main(ports: &[PortInfo]) -> Option<usize> {
    ports.iter().position(|p| p.main && p.channels > 0).or_else(|| ports.iter().position(|p| p.channels > 0))
}

fn param_infos(inst: &Instance) -> Vec<ParamInfo> {
    inst.params()
        .into_iter()
        .filter(|p| p.flags & CLAP_PARAM_IS_HIDDEN == 0)
        .map(|p| ParamInfo {
            id: p.id,
            name: match (p.module.is_empty(), p.name.is_empty()) {
                (_, true) => format!("Parameter {}", p.id),
                (true, false) => p.name,
                (false, false) => format!("{}/{}", p.module, p.name),
            },
            min: p.min,
            max: p.max,
            default: p.default,
            stepped: p.flags & CLAP_PARAM_IS_STEPPED != 0,
            read_only: p.flags & CLAP_PARAM_IS_READONLY != 0,
            bypass: p.flags & CLAP_PARAM_IS_BYPASS != 0,
        })
        .collect()
}

/// Loads, initialises and activates an effect plugin on the calling (main) thread.
///
/// `state` is a blob from [`PluginHandle::save_state`] to restore; `params` are parameter values
/// to apply on the first block (for plugins without saved state). Only plugins whose main audio
/// ports are mono or stereo on both sides are accepted; extra input ports (side-chains) get
/// silence and extra output ports are ignored.
pub fn instantiate(
    descriptor: &PluginDescriptor,
    settings: EffectSettings,
    state: Option<&[u8]>,
    params: &[(u32, f64)],
) -> Result<(ClapEffect, PluginHandle), ClapError> {
    let unsupported = |m: String| ClapError::Unsupported(format!("{}: {m}", descriptor.name));
    if !(settings.sample_rate.is_finite()
        && settings.sample_rate > 0.0
        && settings.sample_rate <= MAX_SAMPLE_RATE)
    {
        return Err(ClapError::Activate(format!("invalid sample rate {}", settings.sample_rate)));
    }
    let max_block = settings.max_block.clamp(1, MAX_BLOCK);
    let bundle = Bundle::load(&descriptor.path)?;
    let inst = bundle.instantiate(&descriptor.id)?;
    if !inst.has_audio_ports() {
        return Err(unsupported("it does not describe its audio ports".into()));
    }
    let ins = inst.audio_ports(true)?;
    let outs = inst.audio_ports(false)?;
    let in_port = pick_main(&ins)
        .ok_or_else(|| unsupported("it has no audio input (instruments are not supported)".into()))?;
    let out_port = pick_main(&outs).ok_or_else(|| unsupported("it has no audio output".into()))?;
    let channels = |ports: &[PortInfo], i: usize| ports.get(i).map_or(0, |p| p.channels as usize);
    let (in_ch, out_ch) = (channels(&ins, in_port), channels(&outs, out_port));
    if !(1..=2).contains(&in_ch) || !(1..=2).contains(&out_ch) {
        return Err(unsupported(format!(
            "its main ports have {in_ch} input and {out_ch} output channels; DjCraft hosts mono and stereo effects"
        )));
    }
    let mut state_warning = None;
    if let Some(blob) = state {
        if !inst.has_state() {
            state_warning = Some("the plugin cannot restore saved state".to_string());
        } else if !inst.load_state(blob) {
            state_warning =
                Some("the plugin refused its saved state; it starts from its defaults".to_string());
        }
    }
    let max_frames = u32::try_from(max_block).unwrap_or(u32::MAX);
    inst.activate(settings.sample_rate, 1, max_frames)?;
    let infos = param_infos(&inst);
    let latency = inst.latency();
    let in_ports: Vec<u32> = ins.iter().map(|p| p.channels).collect();
    let out_ports: Vec<u32> = outs.iter().map(|p| p.channels).collect();
    let mut proc = Processor::new(&in_ports, &out_ports, max_block);
    for &(id, v) in params {
        if let Some(p) = infos.iter().find(|p| p.id == id && !p.read_only) {
            if v.is_finite() {
                proc.queue_param(id, v.clamp(p.min, p.max));
            }
        }
    }
    let core = Arc::new(Core { inst, main: Mutex::new(()), fault: AtomicU8::new(PluginFault::None.to_u8()) });
    let effect =
        ClapEffect { core: Arc::clone(&core), proc, in_ports, in_port, in_ch, out_port, out_ch, max_block };
    let handle = PluginHandle { core, descriptor: descriptor.clone(), params: infos, latency, state_warning };
    Ok((effect, handle))
}

impl ClapEffect {
    /// Copies `n` interleaved stereo frames into the plugin's main input (mono ports get the sum)
    /// and silences the other input ports.
    fn feed(&mut self, chunk: &[f32], n: usize) {
        for (port, &chs) in self.in_ports.iter().enumerate() {
            if port == self.in_port {
                continue;
            }
            for c in 0..chs as usize {
                if let Some(d) = self.proc.input_mut(port, c) {
                    d.iter_mut().take(n).for_each(|s| *s = 0.0);
                }
            }
        }
        if self.in_ch == 2 {
            for c in 0..2 {
                if let Some(d) = self.proc.input_mut(self.in_port, c) {
                    for (dst, frame) in d.iter_mut().zip(chunk.as_chunks::<2>().0.iter()).take(n) {
                        *dst = frame[c];
                    }
                }
            }
        } else if let Some(d) = self.proc.input_mut(self.in_port, 0) {
            for (dst, frame) in d.iter_mut().zip(chunk.as_chunks::<2>().0.iter()).take(n) {
                *dst = 0.5 * (frame[0] + frame[1]);
            }
        }
    }

    /// Copies the plugin's main output back (a mono port feeds both sides).
    fn collect(&self, chunk: &mut [f32], n: usize) {
        for c in 0..2 {
            let src_ch = if self.out_ch == 2 { c } else { 0 };
            if let Some(src) = self.proc.output(self.out_port, src_ch) {
                for (frame, s) in chunk.as_chunks_mut::<2>().0.iter_mut().zip(src.iter()).take(n) {
                    frame[c] = *s;
                }
            }
        }
    }
}

impl PluginEffect for ClapEffect {
    fn process(&mut self, buf: &mut [f32], ctx: &FxContext) -> PluginStatus {
        let total = buf.len() / 2;
        let tempo = if ctx.bpm.is_finite() && ctx.bpm > 0.0 { f64::from(ctx.bpm) } else { 0.0 };
        let beat_frames = if tempo > 0.0 { f64::from(ctx.sample_rate) * 60.0 / tempo } else { 0.0 };
        let mut beats = ctx.beat_position;
        let mut done = 0;
        while done < total {
            let n = (total - done).min(self.max_block);
            let Some(chunk) = buf.get_mut(done * 2..(done + n) * 2) else { return PluginStatus::Error };
            self.feed(chunk, n);
            let transport = Transport { tempo, beats, playing: ctx.playing };
            if self.proc.run(&self.core.inst, n, transport).is_err() {
                return PluginStatus::Error;
            }
            self.collect(chunk, n);
            if ctx.playing && beat_frames > 0.0 {
                beats += n as f64 / beat_frames;
            }
            done += n;
        }
        PluginStatus::Ok
    }

    fn set_param(&mut self, id: u32, value: f64) {
        if value.is_finite() {
            // A full list drops the change; the next one for the same parameter gets through.
            let _ = self.proc.queue_param(id, value);
        }
    }

    fn reset(&mut self) {
        self.core.inst.reset();
    }

    fn stop(&mut self) {
        self.core.inst.stop_processing();
    }

    fn report_fault(&mut self, fault: PluginFault) {
        self.core.fault.store(fault.to_u8(), Ordering::Relaxed);
    }
}

impl PluginHandle {
    /// What was loaded.
    pub fn descriptor(&self) -> &PluginDescriptor {
        &self.descriptor
    }

    /// The visible parameters (hidden ones are left out).
    pub fn params(&self) -> &[ParamInfo] {
        &self.params
    }

    /// A parameter's current value as the plugin reports it.
    pub fn value(&self, id: u32) -> Option<f64> {
        let _g = self.core.main();
        self.core.inst.param_value(id)
    }

    /// The plugin's text for a parameter value (`None` when it has none).
    pub fn value_text(&self, id: u32, value: f64) -> Option<String> {
        let _g = self.core.main();
        self.core.inst.value_text(id, value)
    }

    /// The plugin's state as an opaque blob (`None` when it has no `clap.state` or fails).
    pub fn save_state(&self) -> Option<Vec<u8>> {
        let _g = self.core.main();
        self.core.inst.save_state()
    }

    /// Why saved state could not be restored at load time, if it could not.
    pub fn state_warning(&self) -> Option<&str> {
        self.state_warning.as_deref()
    }

    /// The latency the plugin reports, in samples.
    pub fn latency(&self) -> u32 {
        self.latency
    }

    /// The latest fault the effect slot reported.
    pub fn fault(&self) -> PluginFault {
        PluginFault::from_u8(self.core.fault.load(Ordering::Relaxed))
    }

    /// Forget the reported fault (the slot is being retried).
    pub fn clear_fault(&self) {
        self.core.fault.store(PluginFault::None.to_u8(), Ordering::Relaxed);
    }

    /// Main-thread housekeeping, once per UI frame: runs the callback the plugin asked for and
    /// re-reads parameters and latency when the plugin says they changed.
    pub fn service(&mut self) -> HostRequests {
        let _g = self.core.main();
        let inst = &self.core.inst;
        inst.service_callback();
        let hs = inst.host_state();
        let params_changed = hs.params_rescan.swap(false, Ordering::Relaxed);
        if params_changed {
            self.params = param_infos(inst);
        }
        if hs.latency_changed.swap(false, Ordering::Relaxed) {
            self.latency = inst.latency();
        }
        HostRequests {
            restart: hs.restart.swap(false, Ordering::Relaxed),
            dirty: hs.dirty.swap(false, Ordering::Relaxed),
            params_changed,
        }
    }
}

impl Drop for ClapEffect {
    fn drop(&mut self) {
        // Normally stopped on the audio thread already (`PluginEffect::stop`).
        if self.core.inst.is_processing() {
            self.core.inst.stop_processing();
        }
    }
}
