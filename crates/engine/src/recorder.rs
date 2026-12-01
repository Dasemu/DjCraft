//! Master-bus recording to WAV. The audio thread pushes into a lock-free ring and a
//! writer thread drains it to disk.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

/// Background WAV writer.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    handle: Option<JoinHandle<Result<rtrb::Consumer<f32>, String>>>,
    path: PathBuf,
}

impl Recorder {
    /// Start writing `consumer` to `path` as 32-bit float stereo WAV.
    pub fn start(
        path: &Path,
        sample_rate: u32,
        mut consumer: rtrb::Consumer<f32>,
    ) -> Result<Recorder, String> {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicU64::new(0));
        let stop2 = stop.clone();
        let frames2 = frames.clone();
        let handle = std::thread::Builder::new()
            .name("djcraft-recorder".into())
            .spawn(move || {
                let mut written: u64 = 0;
                loop {
                    let mut drained = 0usize;
                    while let Ok(s) = consumer.pop() {
                        if writer.write_sample(s).is_err() {
                            return Err("write failed".to_string());
                        }
                        drained += 1;
                    }
                    written += (drained / 2) as u64;
                    frames2.store(written, Ordering::Relaxed);
                    if stop2.load(Ordering::Relaxed) && consumer.is_empty() {
                        break;
                    }
                    if drained == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                }
                writer.finalize().map_err(|e| e.to_string())?;
                Ok(consumer)
            })
            .map_err(|e| e.to_string())?;
        Ok(Recorder { stop, frames, handle: Some(handle), path: path.to_path_buf() })
    }

    /// Frames written so far.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// Output path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Stop, finalise the file and return the ring consumer for reuse.
    pub fn stop(mut self) -> Result<rtrb::Consumer<f32>, String> {
        self.stop.store(true, Ordering::Relaxed);
        match self.handle.take() {
            Some(h) => h.join().map_err(|_| "recorder thread panicked".to_string())?,
            None => Err("already stopped".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rec.wav");
        let (mut prod, cons) = rtrb::RingBuffer::<f32>::new(1 << 16);
        let rec = Recorder::start(&path, 48_000, cons).unwrap();
        for i in 0..2000 {
            prod.push((i as f32) * 0.0001).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let cons = rec.stop().unwrap();
        assert!(cons.is_empty());
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.len(), 2000);
        assert_eq!(reader.spec().sample_rate, 48_000);
    }
}
