//! Video decks in the window: the decoding, clock, routing and mixer state live on the session
//! (`djcraft_session::video`); here each deck's newest picture is uploaded to one egui texture,
//! only when a new picture arrives, and the window-only state (mixer panel shown, library
//! markers, output frame rate) is kept.

use crate::app::DjCraftApp;
use djcraft_engine::NUM_DECKS;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Events per second over the last second.
#[derive(Debug, Default)]
pub struct RateCounter {
    times: VecDeque<Instant>,
}

impl RateCounter {
    /// Count one event now.
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.times.push_back(now);
        while self.times.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(1)) {
            self.times.pop_front();
        }
    }

    /// Events in the last second.
    pub fn per_second(&self) -> usize {
        let now = Instant::now();
        self.times.iter().filter(|t| now.duration_since(**t) <= Duration::from_secs(1)).count()
    }
}

/// A deck's picture on the GPU.
pub struct DeckTexture {
    /// The session's movie this texture belongs to.
    movie: u64,
    serial: u64,
    /// Replaced in place when a new picture is decoded.
    pub texture: egui::TextureHandle,
    /// Width / height of the current picture.
    pub aspect: f32,
    /// New pictures uploaded per second.
    pub uploads: RateCounter,
}

/// The composed picture (pattern transition, additive dissolve, keys) on the GPU.
pub struct MixTexture {
    serial: u64,
    /// Replaced in place when a new picture is composed.
    pub texture: egui::TextureHandle,
    /// Width / height of the canvas.
    pub aspect: f32,
}

/// Where the output window is in moving to another screen (view state; the request itself is
/// `video.output.place` on the session).
#[derive(Debug, Clone, Copy)]
pub struct Moving {
    /// Left and top to move to, in points.
    pub to: [f32; 2],
    /// Waiting for full screen to end before the window can move.
    pub leaving_fullscreen: bool,
    /// Frames since the window was asked to move or to leave full screen.
    pub frames: u32,
}

/// The window's video state.
pub struct VideoApp {
    /// The composed picture, while the plan needs one.
    pub mix: Option<MixTexture>,
    /// Text being typed in the overlay box (committed with Enter or when the box loses focus).
    pub overlay_edit: String,
    /// The session's overlay text the box was last filled from.
    pub overlay_synced: String,
    /// The last output window move request this window acted on.
    pub moved_serial: u64,
    /// A move in progress.
    pub moving: Option<Moving>,
    /// Per deck, its picture texture.
    pub textures: Vec<Option<DeckTexture>>,
    /// The video mixer panel is open.
    pub show_mixer: bool,
    /// Library tracks that have pictures.
    pub library_ids: HashSet<i64>,
    ids_refreshed: Option<(Instant, u64)>,
    /// Frames the output window drew per second.
    pub output_fps: RateCounter,
}

impl Default for VideoApp {
    fn default() -> Self {
        Self {
            mix: None,
            overlay_edit: String::new(),
            overlay_synced: String::new(),
            moved_serial: 0,
            moving: None,
            textures: (0..NUM_DECKS).map(|_| None).collect(),
            show_mixer: false,
            library_ids: HashSet::new(),
            ids_refreshed: None,
            output_fps: RateCounter::default(),
        }
    }
}

/// Upload new pictures and refresh the library markers.
pub fn tick(app: &mut DjCraftApp, ctx: &egui::Context) {
    refresh_library_ids(app);
    upload_mix(app, ctx);
    for d in 0..NUM_DECKS {
        let movie = app.session.video.decks.get(d).and_then(Option::as_ref);
        let Some(slot) = app.video.textures.get_mut(d) else { continue };
        let Some(movie) = movie else {
            *slot = None;
            continue;
        };
        if slot.as_ref().is_some_and(|t| t.movie != movie.id) {
            *slot = None;
        }
        let Some((serial, frame)) = movie.latest() else { continue };
        if slot.as_ref().is_some_and(|t| t.serial == serial) {
            continue;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [frame.width as usize, frame.height as usize],
            &frame.rgba,
        );
        let aspect = frame.width as f32 / frame.height.max(1) as f32;
        match slot.as_mut() {
            Some(t) => {
                t.texture.set(image, egui::TextureOptions::LINEAR);
                t.serial = serial;
                t.aspect = aspect;
                t.uploads.tick();
            }
            None => {
                let texture =
                    ctx.load_texture(format!("video-deck-{d}"), image, egui::TextureOptions::LINEAR);
                let mut uploads = RateCounter::default();
                uploads.tick();
                *slot = Some(DeckTexture { movie: movie.id, serial, texture, aspect, uploads });
            }
        }
    }
}

/// Upload the session's composed picture when there is a new one.
fn upload_mix(app: &mut DjCraftApp, ctx: &egui::Context) {
    let Some(m) = app.session.video.fx.composite.as_ref() else {
        app.video.mix = None;
        return;
    };
    if app.video.mix.as_ref().is_some_and(|t| t.serial == m.serial) {
        return;
    }
    let f = &m.frame;
    let image = egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.rgba);
    let aspect = f.width as f32 / f.height.max(1) as f32;
    match app.video.mix.as_mut() {
        Some(t) => {
            t.texture.set(image, egui::TextureOptions::LINEAR);
            t.serial = m.serial;
            t.aspect = aspect;
        }
        None => {
            let texture = ctx.load_texture("video-mix", image, egui::TextureOptions::LINEAR);
            app.video.mix = Some(MixTexture { serial: m.serial, texture, aspect });
        }
    }
}

fn refresh_library_ids(app: &mut DjCraftApp) {
    let count = app.browser.track_count;
    let stale =
        app.video.ids_refreshed.is_none_or(|(t, c)| c != count || t.elapsed() > Duration::from_secs(5));
    if !stale {
        return;
    }
    let ids = app.library.try_lock().map(|lib| lib.video_track_ids());
    if let Some(ids) = ids {
        if let Ok(ids) = ids {
            app.video.library_ids = ids;
        }
        app.video.ids_refreshed = Some((Instant::now(), count));
    }
}
