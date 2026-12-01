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

/// The window's video state.
pub struct VideoApp {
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
