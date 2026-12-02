//! Decoding every supported format, Opus in each container it comes in, and hostile files.

use crate::files::{encoded, mp4_opus, ogg_opus, opus, signal, webm_opus};
use craft_audio::EncodeFormat;
use djcraft_analysis::decode::{decode_file, DecodeError};
use djcraft_analysis::DecodedAudio;
use std::path::{Path, PathBuf};

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn rms(audio: &DecodedAudio, ch: usize) -> f32 {
    let n = audio.frames().max(1);
    (audio.samples.iter().skip(ch).step_by(2).map(|s| s * s).sum::<f32>() / n as f32).sqrt()
}

/// Each file decodes at its own rate, about as long as what was encoded, with its channels in
/// order (the louder tone on the left).
fn assert_like_signal(name: &str, audio: &DecodedAudio, rate: u32, secs: f64, slack_secs: f64) {
    assert_eq!(audio.sample_rate, rate, "{name}");
    assert!(
        (audio.duration_secs() - secs).abs() <= slack_secs,
        "{name}: {} s, not {secs} s",
        audio.duration_secs()
    );
    let (l, r) = (rms(audio, 0), rms(audio, 1));
    assert!(l > 2.0 * r && r > 0.01, "{name}: left {l}, right {r}");
}

#[test]
fn every_format_decodes_to_stereo_at_its_rate() {
    let dir = tempfile::tempdir().unwrap();
    let secs = 2.0;
    let cd = signal(44_100, secs, 120.0);
    let dvd = signal(48_000, secs, 120.0);
    let o = opus(&dvd);
    // (file, rate, slack): the lossy streams with no length field (MP3, AC-3) carry their
    // encoder's delay and pad to a whole frame; Opus in WebM and MP4 keeps its last packet's padding.
    let cases = [
        (write(dir.path(), "t.wav", &encoded(&cd, EncodeFormat::Wav)), 44_100, 0.0),
        (write(dir.path(), "t.flac", &encoded(&cd, EncodeFormat::Flac)), 44_100, 0.0),
        (write(dir.path(), "t.mp3", &encoded(&cd, EncodeFormat::Mp3)), 44_100, 0.08),
        (write(dir.path(), "t.ac3", &encoded(&dvd, EncodeFormat::Ac3)), 48_000, 0.08),
        (write(dir.path(), "t.opus", &ogg_opus(&o)), 48_000, 0.0),
        (write(dir.path(), "t.webm", &webm_opus(&o)), 48_000, 0.03),
        (write(dir.path(), "t.mp4", &mp4_opus(&o)), 48_000, 0.03),
    ];
    for (path, rate, slack) in &cases {
        let audio = decode_file(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_like_signal(&path.display().to_string(), &audio, *rate, secs, *slack + 1e-9);
        assert!(djcraft_analysis::decode::is_supported(path), "{}", path.display());
    }
}

/// Opus files go through the whole analysis, not just the decoder.
#[test]
fn an_opus_track_is_analysed() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "beat.opus", &ogg_opus(&opus(&signal(48_000, 12.0, 128.0))));
    let a = djcraft_analysis::analyze_file(&path).unwrap();
    let bpm = a.bpm.expect("tempo found");
    assert!((bpm - 128.0).abs() < 0.6, "bpm {bpm}");
    assert!((a.duration_secs - 12.0).abs() < 1e-6, "{}", a.duration_secs);
    assert!(!a.waveform.is_empty() && a.loudness_lufs.is_some());
}

/// Truncated and corrupted copies of every format give an error or some audio, never a panic,
/// and a missing file is an I/O error.
#[test]
fn hostile_files_give_errors_not_panics() {
    let dir = tempfile::tempdir().unwrap();
    let cd = signal(44_100, 0.5, 120.0);
    let dvd = signal(48_000, 0.5, 120.0);
    let o = opus(&dvd);
    let files: [(&str, Vec<u8>); 7] = [
        ("wav", encoded(&cd, EncodeFormat::Wav)),
        ("flac", encoded(&cd, EncodeFormat::Flac)),
        ("mp3", encoded(&cd, EncodeFormat::Mp3)),
        ("ac3", encoded(&dvd, EncodeFormat::Ac3)),
        ("opus", ogg_opus(&o)),
        ("webm", webm_opus(&o)),
        ("mp4", mp4_opus(&o)),
    ];
    let mut seed = 0x2545_F491u32;
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for (ext, bytes) in &files {
        let len = bytes.len();
        let mut variants: Vec<Vec<u8>> = [0, 1, 4, 12, 44, 100, 300, len / 3, len / 2, len - 1]
            .iter()
            .map(|&n| bytes[..n.min(len)].to_vec())
            .collect();
        for round in 0..24 {
            let mut v = bytes.clone();
            // Few flips in the headers, more through the body.
            let (span, flips) = if round % 2 == 0 { (len.min(256), 1 + round % 4) } else { (len, 8 + round) };
            for _ in 0..flips {
                let at = rand() % span;
                v[at] ^= (rand() % 255 + 1) as u8;
            }
            variants.push(v);
        }
        // Size fields claiming the most they can.
        let mut huge = bytes.clone();
        for b in huge.iter_mut().skip(4).take(40) {
            if *b == 0 {
                *b = 0xFF;
            }
        }
        variants.push(huge);
        for (i, v) in variants.iter().enumerate() {
            let path = write(dir.path(), &format!("h{i}.{ext}"), v);
            if let Ok(a) = decode_file(&path) {
                assert!(a.sample_rate > 0 && a.samples.len() % 2 == 0, "{ext} variant {i}");
            }
        }
    }
    assert!(matches!(decode_file(&dir.path().join("missing.opus")), Err(DecodeError::Io(_))));
}
