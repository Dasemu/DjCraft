//! Offline render of the master to a WAV file (32-bit float, stereo).

use djcraft_i18n::en;
use serde::Serialize;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// What a finished render wrote.
#[derive(Debug, Clone, Serialize)]
pub struct RenderSummary {
    pub path: PathBuf,
    pub frames: u64,
    pub seconds: f64,
    /// Highest absolute sample value (1.0 = full scale).
    pub peak: f32,
}

struct Active {
    writer: hound::WavWriter<BufWriter<File>>,
    path: PathBuf,
    frames: u64,
    peak: f32,
    sample_rate: u32,
}

/// The render file being written, if any.
#[derive(Default)]
pub struct Render {
    active: Option<Active>,
}

impl Render {
    pub fn start(&mut self, path: &Path, sample_rate: u32) -> Result<(), String> {
        if self.active.is_some() {
            return Err(en!("a render is already running; stop it first"));
        }
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let writer = hound::WavWriter::create(path, spec).map_err(|e| format!("{}: {e}", path.display()))?;
        self.active = Some(Active { writer, path: path.to_path_buf(), frames: 0, peak: 0.0, sample_rate });
        Ok(())
    }

    /// Append interleaved stereo samples.
    pub fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        let Some(a) = self.active.as_mut() else {
            return Ok(());
        };
        for s in samples {
            a.peak = a.peak.max(s.abs());
            a.writer.write_sample(*s).map_err(|e| en!("render: {e}", e = e))?;
        }
        a.frames += (samples.len() / 2) as u64;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<Option<RenderSummary>, String> {
        let Some(a) = self.active.take() else {
            return Ok(None);
        };
        a.writer.finalize().map_err(|e| en!("render: {e}", e = e))?;
        Ok(Some(RenderSummary {
            path: a.path,
            frames: a.frames,
            seconds: a.frames as f64 / f64::from(a.sample_rate.max(1)),
            peak: a.peak,
        }))
    }

    pub fn path(&self) -> Option<&Path> {
        self.active.as_ref().map(|a| a.path.as_path())
    }
}
