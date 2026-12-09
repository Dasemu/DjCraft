//! `djcraft-cli stems`: separate a file into four WAV files to audition the separator.

use djcraft_analysis::stems::dsp::DspSeparator;
use djcraft_analysis::stems::{SeparationControl, Stem, StemError, StemSeparator, StemSink};
use djcraft_i18n::{en, msg, trf};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

type Writer = hound::WavWriter<BufWriter<File>>;

/// Streams the stems into four 32-bit float WAV files as they are finished.
struct WavSink {
    writers: Vec<Writer>,
}

impl StemSink for WavSink {
    fn write(&mut self, chunk: [&[f32]; 4]) -> Result<(), StemError> {
        for (w, samples) in self.writers.iter_mut().zip(chunk) {
            for s in samples {
                w.write_sample(*s).map_err(|e| StemError::Sink(e.to_string()))?;
            }
        }
        Ok(())
    }
}

/// Separate `file` and write `<name>.<stem>.wav` into `out_dir`. Returns the written paths.
pub fn run(file: &Path, out_dir: &Path, quiet: bool) -> Result<Vec<PathBuf>, String> {
    let audio =
        djcraft_analysis::decode::decode_file(file).map_err(|e| format!("{}: {e}", file.display()))?;
    std::fs::create_dir_all(out_dir)
        .map_err(|e| en!("cannot create {path}: {e}", path = out_dir.display(), e = e))?;
    let name = file.file_stem().map_or_else(|| "track".to_string(), |s| s.to_string_lossy().to_string());
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: audio.sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let paths: Vec<PathBuf> =
        Stem::ALL.iter().map(|s| out_dir.join(format!("{name}.{}.wav", s.id()))).collect();
    let mut writers = Vec::with_capacity(4);
    for p in &paths {
        writers.push(
            hound::WavWriter::create(p, spec)
                .map_err(|e| en!("cannot write {path}: {e}", path = p.display(), e = e))?,
        );
    }
    let separator = DspSeparator::new();
    if !quiet {
        println!(
            "{}",
            trf!(
                "separating {path} ({seconds} s)",
                path = file.display(),
                seconds = format!("{:.1}", audio.duration_secs())
            )
        );
        println!("{}", trf!("note: {description}", description = msg(separator.description())));
    }
    let started = std::time::Instant::now();
    let mut sink = WavSink { writers };
    separator
        .separate(&audio.samples, audio.sample_rate, &SeparationControl::new(), &mut sink)
        .map_err(|e| e.to_string())?;
    for (w, p) in sink.writers.into_iter().zip(&paths) {
        w.finalize().map_err(|e| en!("cannot write {path}: {e}", path = p.display(), e = e))?;
    }
    if !quiet {
        for p in &paths {
            println!("{}", trf!("wrote {path}", path = p.display()));
        }
        println!("{}", trf!("took {seconds} s", seconds = format!("{:.1}", started.elapsed().as_secs_f64())));
    }
    Ok(paths)
}
