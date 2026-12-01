//! The engine: owns decks, mixer, sampler, master FX and drives them from the
//! audio callback. See the crate docs for the threading model.

use crate::commands::{Command, DeckId, FxTarget};
use crate::deck::Deck;
use crate::mixer::Mixer;
use crate::recorder::Recorder;
use crate::sampler::Sampler;
use crate::state::SharedState;
use crate::track::Track;
use djcraft_dsp::effects::{FxContext, FxSlot};
use djcraft_dsp::plugin::PluginEffect;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

/// Number of decks.
pub const NUM_DECKS: usize = 4;
/// Effect slots per chain (deck and master).
pub const NUM_FX_SLOTS: usize = 3;
/// Sampler pads.
pub const NUM_SAMPLER_PADS: usize = 12;
/// Largest block processed at once; bigger callbacks are split.
pub const MAX_BLOCK_FRAMES: usize = 4096;
const COMMAND_QUEUE: usize = 2048;
const GARBAGE_QUEUE: usize = 256;
/// Hosted plugins waiting to be dropped on the UI thread.
const PLUGIN_GARBAGE_QUEUE: usize = 64;
/// Recording ring: ~10 s at 48 kHz stereo.
const RECORD_RING: usize = 1 << 20;
/// Broadcast ring: ~10 s at 48 kHz stereo (absorbs encoder/network hiccups).
const BROADCAST_RING: usize = 1 << 20;

/// Snapshot of engine configuration (immutable after construction).
#[derive(Debug, Clone, Copy)]
pub struct EngineSnapshot {
    /// Sample rate.
    pub sample_rate: u32,
    /// Number of decks.
    pub decks: usize,
}

/// The real-time engine. Lives on the audio thread after construction.
pub struct Engine {
    sample_rate: u32,
    decks: Vec<Deck>,
    mixer: Mixer,
    sampler: Sampler,
    master_fx: Vec<FxSlot>,
    cmd_rx: rtrb::Consumer<Command>,
    garbage_tx: rtrb::Producer<Arc<Track>>,
    rec_tx: rtrb::Producer<f32>,
    recording: bool,
    recorded_frames: u64,
    bc_tx: rtrb::Producer<f32>,
    broadcasting: bool,
    bc_dropped: u64,
    shared: Arc<SharedState>,
    deck_bufs: Vec<Vec<f32>>,
    sampler_buf: Vec<f32>,
    master_buf: Vec<f32>,
    cue_buf: Vec<f32>,
    pfl: Vec<bool>,
    master_deck: Option<DeckId>,
    dvs: crate::dvs::Dvs,
    // ---- hosted plugins (CLAP) ----
    /// Plugins leaving a slot, dropped on the UI thread (never on the audio thread).
    plugin_garbage_tx: rtrb::Producer<Box<dyn PluginEffect>>,
}

/// UI-side handle: sends commands, reads state, manages recording and garbage.
pub struct EngineHandle {
    cmd_tx: Mutex<rtrb::Producer<Command>>,
    garbage_rx: Mutex<rtrb::Consumer<Arc<Track>>>,
    rec_rx: Mutex<Option<rtrb::Consumer<f32>>>,
    recorder: Mutex<Option<Recorder>>,
    bc_rx: Mutex<Option<rtrb::Consumer<f32>>>,
    shared: Arc<SharedState>,
    sample_rate: u32,
    dvs_input: crate::dvs::DvsInputPort,
    // ---- hosted plugins (CLAP) ----
    plugin_garbage_rx: Mutex<rtrb::Consumer<Box<dyn PluginEffect>>>,
}

impl Engine {
    /// Create an engine and its handle.
    pub fn new(sample_rate: u32) -> (Engine, EngineHandle) {
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(COMMAND_QUEUE);
        let (garbage_tx, garbage_rx) = rtrb::RingBuffer::<Arc<Track>>::new(GARBAGE_QUEUE);
        let (rec_tx, rec_rx) = rtrb::RingBuffer::<f32>::new(RECORD_RING);
        let (bc_tx, bc_rx) = rtrb::RingBuffer::<f32>::new(BROADCAST_RING);
        let shared = Arc::new(SharedState::new(NUM_DECKS, NUM_SAMPLER_PADS, sample_rate));
        let (dvs, dvs_input) = crate::dvs::Dvs::new(sample_rate, MAX_BLOCK_FRAMES, NUM_DECKS, shared.clone());
        // Hosted plugins (CLAP).
        let (plugin_garbage_tx, plugin_garbage_rx) = rtrb::RingBuffer::new(PLUGIN_GARBAGE_QUEUE);
        let engine = Engine {
            sample_rate,
            decks: (0..NUM_DECKS).map(|_| Deck::new(sample_rate, MAX_BLOCK_FRAMES)).collect(),
            mixer: Mixer::new(NUM_DECKS, sample_rate),
            sampler: Sampler::new(NUM_SAMPLER_PADS),
            master_fx: (0..NUM_FX_SLOTS).map(|_| FxSlot::new(sample_rate as f32, MAX_BLOCK_FRAMES)).collect(),
            cmd_rx,
            garbage_tx,
            rec_tx,
            recording: false,
            recorded_frames: 0,
            bc_tx,
            broadcasting: false,
            bc_dropped: 0,
            shared: shared.clone(),
            deck_bufs: (0..NUM_DECKS).map(|_| vec![0.0; MAX_BLOCK_FRAMES * 2]).collect(),
            sampler_buf: vec![0.0; MAX_BLOCK_FRAMES * 2],
            master_buf: vec![0.0; MAX_BLOCK_FRAMES * 2],
            cue_buf: vec![0.0; MAX_BLOCK_FRAMES * 2],
            pfl: vec![false; NUM_DECKS],
            master_deck: None,
            dvs,
            plugin_garbage_tx,
        };
        let handle = EngineHandle {
            cmd_tx: Mutex::new(cmd_tx),
            garbage_rx: Mutex::new(garbage_rx),
            rec_rx: Mutex::new(Some(rec_rx)),
            recorder: Mutex::new(None),
            bc_rx: Mutex::new(Some(bc_rx)),
            shared,
            sample_rate,
            dvs_input,
            plugin_garbage_rx: Mutex::new(plugin_garbage_rx),
        };
        (engine, handle)
    }

    /// Sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Direct deck access (tests / offline rendering).
    pub fn deck(&self, id: DeckId) -> Option<&Deck> {
        self.decks.get(id)
    }

    /// Mutable deck access.
    pub fn deck_mut(&mut self, id: DeckId) -> Option<&mut Deck> {
        self.decks.get_mut(id)
    }

    /// Current sync master.
    pub fn master_deck(&self) -> Option<DeckId> {
        self.master_deck
    }

    fn discard(&mut self, old: Option<Arc<Track>>) {
        if let Some(t) = old {
            // If the garbage queue is full we have no choice but to drop here.
            let _ = self.garbage_tx.push(t);
        }
    }

    /// Apply one command.
    pub fn apply(&mut self, cmd: Command) {
        use Command::*;
        match cmd {
            LoadTrack(d, t) => {
                if let Some(deck) = self.decks.get_mut(d) {
                    let old = deck.load(t);
                    self.discard(old);
                }
            }
            Eject(d) => {
                if let Some(deck) = self.decks.get_mut(d) {
                    let old = deck.eject();
                    self.discard(old);
                }
            }
            Play(d) => self.with_deck(d, |k| k.play()),
            Pause(d) => self.with_deck(d, |k| k.pause()),
            TogglePlay(d) => self.with_deck(d, |k| k.toggle_play()),
            Cue(d) => self.with_deck(d, |k| k.cue_press()),
            CuePreview(d, held) => {
                if held {
                    self.with_deck(d, |k| k.cue_press());
                } else {
                    self.with_deck(d, |k| k.cue_release());
                }
            }
            CuePlay(d) => self.with_deck(d, |k| k.cue_play()),
            Seek(d, f) => self.with_deck(d, |k| k.seek(f)),
            SeekFraction(d, f) => self.with_deck(d, |k| k.seek_fraction(f)),
            SeekRelative(d, f) => self.with_deck(d, |k| k.seek_relative(f)),
            BeatJump(d, n) => self.with_deck(d, |k| k.beat_jump(n)),

            SetTempo(d, r) => {
                self.with_deck(d, |k| {
                    k.set_tempo(r);
                    k.set_synced(false);
                });
            }
            ResetTempo(d) => self.with_deck(d, |k| {
                k.reset_tempo();
                k.set_synced(false);
            }),
            SetKeyLock(d, on) => self.with_deck(d, |k| k.set_keylock(on)),
            SetPitchSemitones(d, s) => self.with_deck(d, |k| k.set_pitch_semitones(s)),
            SetBend(d, m) => self.with_deck(d, |k| k.set_bend(m)),
            SetScratching(d, on) => self.with_deck(d, |k| k.set_scratching(on)),
            ScratchVelocity(d, v) => self.with_deck(d, |k| k.set_scratch_velocity(v)),
            SetReverse(d, on) => self.with_deck(d, |k| k.set_reverse(on)),
            SetSlip(d, on) => self.with_deck(d, |k| k.set_slip(on)),
            Sync(d) => self.sync_deck(d, true),
            PhaseAlign(d) => self.sync_deck(d, false),
            SetMaster(d) => self.set_master(d),
            SetBpm(d, bpm) => self.with_deck(d, |k| k.set_bpm(bpm)),
            SetGridAnchorHere(d) => self.with_deck(d, |k| k.set_grid_anchor_here()),

            SetCueHere(d) => self.with_deck(d, |k| k.set_cue_here()),
            SetCue(d, f) => self.with_deck(d, |k| k.set_cue(f)),
            HotCue(d, n) => self.with_deck(d, |k| k.hot_cue(n)),
            DeleteHotCue(d, n) => self.with_deck(d, |k| k.delete_hot_cue(n)),
            SetHotCue(d, n, f) => self.with_deck(d, |k| k.set_hot_cue(n, f)),
            LoopIn(d) => self.with_deck(d, |k| k.loop_in()),
            LoopOut(d) => self.with_deck(d, |k| k.loop_out()),
            AutoLoop(d, beats) => self.with_deck(d, |k| k.auto_loop(beats)),
            LoopHalve(d) => self.with_deck(d, |k| k.loop_halve()),
            LoopDouble(d) => self.with_deck(d, |k| k.loop_double()),
            Reloop(d) => self.with_deck(d, |k| k.reloop()),
            LoopExit(d) => self.with_deck(d, |k| k.exit_loop()),
            SetQuantize(d, on) => self.with_deck(d, |k| k.set_quantize(on)),

            // ---- performance pads / grid ----
            ShiftGrid(d, frames) => self.with_deck(d, |k| k.shift_grid(frames)),
            ScaleBpm(d, factor) => self.with_deck(d, |k| k.scale_bpm(factor)),
            AdjustBpm(d, delta) => self.with_deck(d, |k| k.adjust_bpm(delta)),
            RecallLoop(d, s, e) => self.with_deck(d, |k| k.recall_loop(s, e)),
            LoopRoll(d, beats) => self.with_deck(d, |k| k.loop_roll(beats)),
            LoopRollRelease(d) => self.with_deck(d, |k| k.loop_roll_release()),
            SliceJump(d, n) => self.with_deck(d, |k| k.slice_jump(n)),
            KeyCue(d, cue, semis) => self.with_deck(d, |k| k.key_cue(cue, semis)),
            KeyCueEnd(d) => self.with_deck(d, |k| k.key_cue_end()),

            SetGain(d, db) => self.with_deck(d, |k| k.set_trim_db(db)),
            SetVolume(d, v) => self.mixer.set_volume(d, v),
            SetEq(d, l, m, h) => self.with_deck(d, |k| k.set_eq(l, m, h)),
            SetFilter(d, p) => self.with_deck(d, |k| k.set_filter(p)),
            SetPfl(d, on) => self.with_deck(d, |k| k.set_pfl(on)),
            SetCrossfader(p) => self.mixer.set_crossfader(p),
            SetCrossfaderCurve(c) => self.mixer.set_curve(c),
            SetCrossfaderAssign(d, side) => self.mixer.set_xfader_assign(d, side),
            SetMasterVolume(v) => self.mixer.set_master_volume(v),
            SetHeadphoneVolume(v) => self.mixer.set_headphone_volume(v),
            SetHeadphoneMix(v) => self.mixer.set_headphone_mix(v),
            SetLimiter(on) => self.mixer.set_limiter(on),

            FxSelect(t, slot, kind) => {
                if let Some(s) = self.fx_slot(t, slot) {
                    s.set_kind(kind);
                }
            }
            FxEnable(t, slot, on) => {
                if let Some(s) = self.fx_slot(t, slot) {
                    s.set_enabled(on);
                }
            }
            FxParam(t, slot, idx, v) => {
                if let Some(s) = self.fx_slot(t, slot) {
                    s.set_param(idx, v);
                }
            }
            FxMix(t, slot, v) => {
                if let Some(s) = self.fx_slot(t, slot) {
                    s.set_mix(v);
                }
            }
            // ---- hosted plugins (CLAP) ----
            FxLoadPlugin(t, slot, p) => self.load_plugin(t, slot, p),
            FxUnloadPlugin(t, slot) => self.unload_plugin(t, slot),
            FxPluginParam(t, slot, id, v) => {
                if let Some(s) = self.fx_slot(t, slot) {
                    s.set_plugin_param(id, v);
                }
            }
            FxPluginRetry(t, slot) => {
                if let Some(s) = self.fx_slot(t, slot) {
                    s.retry_plugin();
                }
            }

            SamplerLoad(p, t) => {
                let old = self.sampler.load(p, t);
                self.discard(old);
            }
            SamplerTrigger(p) => self.sampler.trigger(p),
            SamplerStop(p) => self.sampler.stop(p),
            SamplerVolume(p, v) => self.sampler.set_volume(p, v),
            SamplerLoop(p, on) => self.sampler.set_loop(p, on),
            SamplerMasterVolume(v) => self.sampler.set_master_volume(v),

            SetRecording(on) => {
                if on && !self.recording {
                    self.recorded_frames = 0;
                }
                self.recording = on;
            }
            SetBroadcasting(on) => self.broadcasting = on,

            // ---- DVS / inputs ----
            SetDvsMode(d, m) => self.dvs.set_mode(d, m, &mut self.decks),
            CycleDvsMode(d) => self.dvs.cycle_mode(d, &mut self.decks),
            SetDvsConfig(d, c) => self.dvs.set_config(d, c),

            // ---- stems ----
            SetStemGain(d, st, g) => self.with_deck(d, |k| k.stem_mix_mut().set_gain(st, g)),
            SetStemMute(d, st, on) => self.with_deck(d, |k| k.stem_mix_mut().set_mute(st, on)),
            SetStemSolo(d, st, on) => self.with_deck(d, |k| k.stem_mix_mut().set_solo(st, on)),
            StemShortcut(d, sc) => self.with_deck(d, |k| k.stem_mix_mut().shortcut(sc)),

            StopAll => {
                for d in self.decks.iter_mut() {
                    d.pause();
                }
                self.sampler.stop_all();
            }
        }
    }

    #[inline]
    fn with_deck(&mut self, d: DeckId, f: impl FnOnce(&mut Deck)) {
        if let Some(deck) = self.decks.get_mut(d) {
            f(deck);
        }
    }

    fn fx_slot(&mut self, target: FxTarget, slot: usize) -> Option<&mut FxSlot> {
        match target {
            FxTarget::Deck(d) => self.decks.get_mut(d).and_then(|k| k.fx_mut(slot)),
            FxTarget::Master => self.master_fx.get_mut(slot),
        }
    }

    fn set_master(&mut self, d: DeckId) {
        if d >= self.decks.len() {
            return;
        }
        for (i, deck) in self.decks.iter_mut().enumerate() {
            deck.set_sync_master(i == d);
            if i == d {
                deck.set_synced(false);
            }
        }
        self.master_deck = Some(d);
    }

    /// Pick the deck other decks should sync to.
    fn resolve_master(&self, exclude: DeckId) -> Option<DeckId> {
        if let Some(m) = self.master_deck {
            if m != exclude && self.decks[m].grid().is_some() && self.decks[m].track().is_some() {
                return Some(m);
            }
        }
        // Otherwise: the first other playing deck with a grid, else any loaded deck with a grid.
        self.decks
            .iter()
            .enumerate()
            .filter(|(i, k)| *i != exclude && k.grid().is_some() && k.is_playing())
            .map(|(i, _)| i)
            .next()
            .or_else(|| {
                self.decks
                    .iter()
                    .enumerate()
                    .filter(|(i, k)| *i != exclude && k.grid().is_some())
                    .map(|(i, _)| i)
                    .next()
            })
    }

    fn sync_deck(&mut self, d: DeckId, tempo_too: bool) {
        if d >= self.decks.len() || self.decks[d].grid().is_none() {
            return;
        }
        let Some(m) = self.resolve_master(d) else {
            // Nobody to sync to: become the master.
            self.set_master(d);
            return;
        };
        let master_bpm = self.decks[m].effective_bpm();
        let master_phase = self.decks[m].beat_phase();
        let deck_grid = self.decks[d].grid().unwrap();
        let deck = &mut self.decks[d];
        if tempo_too && master_bpm > 0.0 {
            deck.set_tempo(master_bpm / deck_grid.bpm);
            deck.set_synced(true);
        }
        // Phase align by the shortest path.
        let phase = deck.beat_phase();
        let mut delta = master_phase - phase;
        if delta > 0.5 {
            delta -= 1.0;
        } else if delta < -0.5 {
            delta += 1.0;
        }
        let bf = deck_grid.beat_frames(self.sample_rate);
        if delta.abs() > 1e-4 {
            deck.seek_relative(delta * bf);
        }
        if self.master_deck.is_none() {
            self.set_master(m);
        }
    }

    /// Keep synced decks following the master's tempo changes.
    fn follow_master(&mut self) {
        let Some(m) = self.master_deck else {
            return;
        };
        let master_bpm = self.decks.get(m).map(|k| k.effective_bpm()).unwrap_or(0.0);
        if master_bpm <= 0.0 {
            return;
        }
        for (i, deck) in self.decks.iter_mut().enumerate() {
            if i == m || !deck.is_synced() {
                continue;
            }
            if let Some(g) = deck.grid() {
                let want = master_bpm / g.bpm;
                if (want - deck.tempo()).abs() > 1e-6 {
                    deck.set_tempo(want);
                }
            }
        }
    }

    /// Effective BPM of the master (or first playing) deck for master FX sync.
    fn master_bpm_phase(&self) -> (f32, f32) {
        let id = self
            .master_deck
            .filter(|m| self.decks[*m].grid().is_some())
            .or_else(|| self.decks.iter().position(|k| k.is_playing() && k.grid().is_some()));
        match id {
            Some(i) => (self.decks[i].effective_bpm() as f32, self.decks[i].beat_phase() as f32),
            None => (128.0, 0.0),
        }
    }

    /// Drain the command queue.
    pub fn drain_commands(&mut self) {
        while let Ok(cmd) = self.cmd_rx.pop() {
            self.apply(cmd);
        }
    }

    /// Render `frames` of interleaved output with `channels` channels into `out`.
    ///
    /// Channel layout: 0/1 master, 2/3 headphones (if present). Mono devices get a
    /// master downmix.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        let start = Instant::now();
        let channels = channels.max(1);
        let total_frames = out.len() / channels;
        self.drain_commands();
        self.follow_master();

        let mut done = 0usize;
        while done < total_frames {
            let n = (total_frames - done).min(MAX_BLOCK_FRAMES);
            self.render_block(n);
            // Interleave into the device buffer.
            let dst = &mut out[done * channels..(done + n) * channels];
            match channels {
                1 => {
                    for (i, f) in dst.iter_mut().enumerate() {
                        *f = 0.5 * (self.master_buf[i * 2] + self.master_buf[i * 2 + 1]);
                    }
                }
                2 => dst.copy_from_slice(&self.master_buf[..n * 2]),
                _ => {
                    for (i, frame) in dst.chunks_exact_mut(channels).enumerate() {
                        frame[0] = self.master_buf[i * 2];
                        frame[1] = self.master_buf[i * 2 + 1];
                        if channels >= 4 {
                            frame[2] = self.cue_buf[i * 2];
                            frame[3] = self.cue_buf[i * 2 + 1];
                        }
                        for s in frame.iter_mut().skip(4) {
                            *s = 0.0;
                        }
                    }
                }
            }
            done += n;
        }

        self.publish(total_frames, start);
    }

    fn render_block(&mut self, n: usize) {
        self.dvs.begin_block(n, &mut self.decks);
        for (i, deck) in self.decks.iter_mut().enumerate() {
            if !self.dvs.render_through(i, deck, &mut self.deck_bufs[i][..n * 2]) {
                deck.process(&mut self.deck_bufs[i][..n * 2]);
            }
            self.pfl[i] = deck.pfl();
        }
        self.sampler.process(&mut self.sampler_buf[..n * 2]);

        {
            let deck_slices: [&[f32]; NUM_DECKS] = std::array::from_fn(|i| &self.deck_bufs[i][..n * 2]);
            let extra: [&[f32]; 1] = [&self.sampler_buf[..n * 2]];
            self.mixer.mix(
                &deck_slices,
                &self.pfl,
                &extra,
                &mut self.master_buf[..n * 2],
                &mut self.cue_buf[..n * 2],
            );
        }

        let (bpm, phase) = self.master_bpm_phase();
        // Hosted plugins (CLAP): the master chain follows the master deck's transport.
        let (beat_position, playing) = self.master_transport();
        let ctx = FxContext {
            sample_rate: self.sample_rate as f32,
            bpm,
            beat_phase: phase,
            beat_position,
            playing,
        };
        for fx in self.master_fx.iter_mut() {
            fx.process(&mut self.master_buf[..n * 2], &ctx);
        }
        self.mixer.finalize(&mut self.master_buf[..n * 2], &mut self.cue_buf[..n * 2]);

        if self.recording {
            let mut pushed = 0;
            for s in &self.master_buf[..n * 2] {
                if self.rec_tx.push(*s).is_err() {
                    break;
                }
                pushed += 1;
            }
            self.recorded_frames += (pushed / 2) as u64;
        }
        if self.broadcasting {
            self.push_broadcast(n);
        }
    }

    /// Copy the finished master block into the broadcast ring. Push-or-drop:
    /// only whole frames are written so L/R never get out of step.
    fn push_broadcast(&mut self, n: usize) {
        let want = n * 2;
        let fit = want.min(self.bc_tx.slots()) & !1;
        for s in &self.master_buf[..fit] {
            // Cannot fail: `fit` slots were free and we are the only producer.
            let _ = self.bc_tx.push(*s);
        }
        self.bc_dropped += (want - fit) as u64;
    }

    fn publish(&self, frames: usize, start: Instant) {
        let st = &self.shared;
        for (i, deck) in self.decks.iter().enumerate() {
            deck.publish(&st.decks[i]);
        }
        self.dvs.publish(&st.dvs);
        for (i, pad) in st.pads.iter().enumerate() {
            let (loaded, playing, progress) = self.sampler.pad_status(i);
            pad.loaded.store(loaded, Ordering::Relaxed);
            pad.playing.store(playing, Ordering::Relaxed);
            pad.progress.set(progress);
        }
        let hold = self.mixer.master_meter().hold();
        st.master_peak_l.set(hold[0]);
        st.master_peak_r.set(hold[1]);
        if self.mixer.master_meter().clipped() {
            st.master_clip.store(true, Ordering::Relaxed);
        }
        st.limiter_gr_db.set(self.mixer.limiter_gr_db());
        st.recording.store(self.recording, Ordering::Relaxed);
        st.recorded_frames.store(self.recorded_frames, Ordering::Relaxed);
        st.broadcasting.store(self.broadcasting, Ordering::Relaxed);
        st.broadcast_dropped_samples.store(self.bc_dropped, Ordering::Relaxed);
        st.buffer_frames.store(frames as u32, Ordering::Relaxed);

        let elapsed = start.elapsed().as_secs_f32();
        let budget = frames as f32 / self.sample_rate as f32;
        let load = if budget > 0.0 { elapsed / budget } else { 0.0 };
        // Smooth the displayed load a little.
        let prev = st.cpu_load.get();
        st.cpu_load.set(prev * 0.8 + load * 0.2);
        if load > 1.0 {
            st.xruns.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl EngineHandle {
    /// Send a command. Returns `false` if the queue was full (command dropped).
    pub fn send(&self, cmd: Command) -> bool {
        match self.cmd_tx.lock().push(cmd) {
            Ok(()) => true,
            Err(_) => {
                self.shared.dropped_commands.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Shared state for the UI.
    pub fn shared(&self) -> &Arc<SharedState> {
        &self.shared
    }

    /// Engine sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// DVS input port: lend its feeder to an audio input stream.
    pub fn dvs_input(&self) -> &crate::dvs::DvsInputPort {
        &self.dvs_input
    }

    /// Drop tracks the audio thread has released. Call once per UI frame.
    pub fn collect_garbage(&self) -> usize {
        // Hosted plugins (CLAP) leave the engine the same way.
        self.collect_plugin_garbage();
        let mut rx = self.garbage_rx.lock();
        let mut n = 0;
        while rx.pop().is_ok() {
            n += 1;
        }
        n
    }

    /// Start recording the master bus to a WAV file.
    pub fn start_recording(&self, path: &Path) -> Result<(), String> {
        let mut rec = self.recorder.lock();
        if rec.is_some() {
            return Err("already recording".into());
        }
        let consumer = self.rec_rx.lock().take().ok_or_else(|| "recording ring unavailable".to_string())?;
        // Flush stale samples from a previous session.
        let mut consumer = consumer;
        while consumer.pop().is_ok() {}
        let r = Recorder::start(path, self.sample_rate, consumer)?;
        *rec = Some(r);
        self.send(Command::SetRecording(true));
        Ok(())
    }

    /// Stop recording. Returns the path written, if any.
    pub fn stop_recording(&self) -> Result<Option<PathBuf>, String> {
        self.send(Command::SetRecording(false));
        let rec = self.recorder.lock().take();
        match rec {
            None => Ok(None),
            Some(r) => {
                let path = r.path().to_path_buf();
                // Give the audio thread a moment to see the stop command.
                std::thread::sleep(std::time::Duration::from_millis(30));
                let consumer = r.stop()?;
                *self.rec_rx.lock() = Some(consumer);
                Ok(Some(path))
            }
        }
    }

    /// Whether a recording is in progress.
    pub fn is_recording(&self) -> bool {
        self.recorder.lock().is_some()
    }

    /// Frames written by the recorder so far.
    pub fn recording_frames(&self) -> u64 {
        self.recorder.lock().as_ref().map(|r| r.frames()).unwrap_or(0)
    }

    /// Take the broadcast ring consumer and enable the master-bus broadcast tap.
    ///
    /// The ring carries interleaved stereo `f32` at the engine sample rate. Stale
    /// samples from a previous session are flushed. Hand the consumer back with
    /// [`EngineHandle::return_broadcast_tap`] when done. Independent of recording.
    pub fn take_broadcast_tap(&self) -> Result<rtrb::Consumer<f32>, String> {
        let mut consumer =
            self.bc_rx.lock().take().ok_or_else(|| "broadcast tap already in use".to_string())?;
        while consumer.pop().is_ok() {}
        self.send(Command::SetBroadcasting(true));
        Ok(consumer)
    }

    /// Disable the broadcast tap and give the ring consumer back to the handle.
    pub fn return_broadcast_tap(&self, consumer: rtrb::Consumer<f32>) {
        self.send(Command::SetBroadcasting(false));
        *self.bc_rx.lock() = Some(consumer);
    }

    /// Whether the broadcast consumer is currently checked out.
    pub fn broadcast_tap_active(&self) -> bool {
        self.bc_rx.lock().is_none()
    }
}

/// Hosted plugins (CLAP) in effect slots.
mod hosted_fx;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::BeatGrid;

    fn tone_track(sr: u32, secs: f64, bpm: f64, freq: f32) -> Arc<Track> {
        let frames = (sr as f64 * secs) as usize;
        let mut t = Track::silent(frames, sr);
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * freq * i as f32 / sr as f32).sin() * 0.5;
            t.samples[i * 2] = s;
            t.samples[i * 2 + 1] = s;
        }
        t.beatgrid = Some(BeatGrid { bpm, first_beat_frame: 0.0 });
        Arc::new(t)
    }

    #[test]
    fn headless_render_and_commands() {
        let (mut engine, handle) = Engine::new(48_000);
        handle.send(Command::LoadTrack(0, tone_track(48_000, 2.0, 120.0, 440.0)));
        handle.send(Command::Play(0));
        handle.send(Command::SetCrossfader(0.0));
        handle.send(Command::SetMasterVolume(1.0));
        let mut out = vec![0.0f32; 512 * 2];
        for _ in 0..20 {
            engine.process(&mut out, 2);
        }
        let rms = (out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32).sqrt();
        assert!(rms > 0.2, "rms {rms}");
        let st = handle.shared();
        assert!(st.decks[0].playing.load(Ordering::Relaxed));
        assert!(st.decks[0].position.get() > 5000.0);
        assert!((st.decks[0].bpm.get() - 120.0).abs() < 0.01);
        // Replacing the track hands the old Arc back for off-thread drop.
        handle.send(Command::LoadTrack(0, tone_track(48_000, 1.0, 100.0, 220.0)));
        engine.process(&mut out, 2);
        assert_eq!(handle.collect_garbage(), 1);
    }

    #[test]
    fn four_channel_output_has_cue_bus() {
        let (mut engine, handle) = Engine::new(48_000);
        handle.send(Command::LoadTrack(1, tone_track(48_000, 2.0, 120.0, 440.0)));
        handle.send(Command::Play(1));
        handle.send(Command::SetVolume(1, 0.0)); // fader down → silent on master
        handle.send(Command::SetPfl(1, true)); // but audible in headphones
        handle.send(Command::SetHeadphoneVolume(1.0));
        let mut out = vec![0.0f32; 512 * 4];
        for _ in 0..30 {
            engine.process(&mut out, 4);
        }
        let master: f32 = out.as_chunks::<4>().0.iter().map(|f| f[0].abs()).sum::<f32>() / 512.0;
        let cue: f32 = out.as_chunks::<4>().0.iter().map(|f| f[2].abs()).sum::<f32>() / 512.0;
        assert!(master < 1e-3, "master {master}");
        assert!(cue > 0.2, "cue {cue}");
    }

    #[test]
    fn sync_matches_tempo_and_phase() {
        let (mut engine, handle) = Engine::new(48_000);
        handle.send(Command::LoadTrack(0, tone_track(48_000, 10.0, 128.0, 440.0)));
        handle.send(Command::LoadTrack(1, tone_track(48_000, 10.0, 120.0, 330.0)));
        handle.send(Command::Play(0));
        handle.send(Command::SetMaster(0));
        handle.send(Command::Seek(1, 1234.0));
        handle.send(Command::Play(1));
        handle.send(Command::Sync(1));
        let mut out = vec![0.0f32; 256 * 2];
        engine.process(&mut out, 2);
        let d1 = engine.deck(1).unwrap();
        assert!((d1.effective_bpm() - 128.0).abs() < 1e-6, "{}", d1.effective_bpm());
        let d0 = engine.deck(0).unwrap();
        let mut diff = (d0.beat_phase() - d1.beat_phase()).abs();
        if diff > 0.5 {
            diff = 1.0 - diff;
        }
        assert!(diff < 0.01, "phase diff {diff}");
        assert!(d1.is_synced());
        // Master tempo change is followed.
        handle.send(Command::SetTempo(0, 1.1));
        engine.process(&mut out, 2);
        let d1 = engine.deck(1).unwrap();
        assert!((d1.effective_bpm() - 128.0 * 1.1).abs() < 1e-3, "{}", d1.effective_bpm());
    }

    #[test]
    fn recording_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut engine, handle) = Engine::new(48_000);
        handle.send(Command::LoadTrack(0, tone_track(48_000, 2.0, 120.0, 440.0)));
        handle.send(Command::Play(0));
        handle.start_recording(&path).unwrap();
        let mut out = vec![0.0f32; 512 * 2];
        for _ in 0..40 {
            engine.process(&mut out, 2);
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
        let written = handle.stop_recording().unwrap();
        assert_eq!(written.as_deref(), Some(path.as_path()));
        let reader = hound::WavReader::open(&path).unwrap();
        assert!(reader.len() >= 512 * 2 * 30, "len {}", reader.len());
        assert!(!handle.is_recording());
    }

    #[test]
    fn broadcast_tap_runs_alongside_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut engine, handle) = Engine::new(48_000);
        handle.send(Command::LoadTrack(0, tone_track(48_000, 2.0, 120.0, 440.0)));
        handle.send(Command::Play(0));
        let mut tap = handle.take_broadcast_tap().unwrap();
        assert!(handle.take_broadcast_tap().is_err(), "only one consumer at a time");
        handle.start_recording(&path).unwrap();
        let mut out = vec![0.0f32; 512 * 2];
        for _ in 0..10 {
            engine.process(&mut out, 2);
        }
        // The tap carries exactly what went to the output, in order.
        assert_eq!(tap.slots(), 512 * 2 * 10);
        let mut last = Vec::new();
        while let Ok(s) = tap.pop() {
            last.push(s);
        }
        assert_eq!(&last[last.len() - 1024..], &out[..]);
        let st = handle.shared();
        assert!(st.broadcasting.load(Ordering::Relaxed));
        assert!(st.recording.load(Ordering::Relaxed));
        assert_eq!(st.broadcast_dropped_samples.load(Ordering::Relaxed), 0);

        // Nobody drains: the ring fills, the engine drops whole frames and counts them.
        let blocks = BROADCAST_RING / 1024 + 4;
        for _ in 0..blocks {
            engine.process(&mut out, 2);
        }
        let dropped = st.broadcast_dropped_samples.load(Ordering::Relaxed);
        assert!(dropped > 0);
        assert_eq!(dropped % 2, 0, "only whole frames are dropped");
        assert_eq!(tap.slots() as u64 + dropped, (blocks * 1024) as u64);

        handle.return_broadcast_tap(tap);
        engine.process(&mut out, 2);
        assert!(!st.broadcasting.load(Ordering::Relaxed));
        assert!(!handle.broadcast_tap_active());
        handle.stop_recording().unwrap();
        // Re-taking flushes the stale samples.
        let tap = handle.take_broadcast_tap().unwrap();
        assert_eq!(tap.slots(), 0);
    }
}
