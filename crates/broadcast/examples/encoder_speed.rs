//! Measures how fast each stream encoder runs on one core, as a real-time factor (seconds of
//! audio encoded per second of wall time). Streaming needs well above 1.
//!
//! `cargo run --release -p djcraft-broadcast --example encoder_speed`

use djcraft_broadcast::{Codec, StreamEncoder};
use std::time::Instant;

fn main() {
    for rate in [44_100u32, 48_000] {
        measure(rate);
    }
}

/// Encodes 20 s of synthetic music at the engine rate `rate` with every format.
fn measure(rate: u32) {
    let secs = 20usize;
    let n = rate as usize * secs;
    // A chord with a little noise, like music: tonal and noisy parts for the psychoacoustics.
    let mut seed = 0x1234_5678u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / rate as f32;
        let tone: f32 = [220.0f32, 277.2, 329.6, 440.0]
            .iter()
            .map(|f| (t * f * std::f32::consts::TAU).sin())
            .sum::<f32>()
            * 0.12;
        left.push(tone + noise() * 0.05);
        right.push(tone * 0.9 + noise() * 0.05);
    }
    for codec in Codec::ALL {
        let kbps = codec.default_bitrate();
        let Ok(mut enc) = StreamEncoder::new(codec, kbps, rate, "speed test") else {
            println!("{}: encoder refused {rate} Hz", codec.label());
            continue;
        };
        let start = Instant::now();
        let mut bytes = enc.begin().len();
        for (l, r) in left.chunks(1024).zip(right.chunks(1024)) {
            match enc.encode(l, r) {
                Ok(out) => bytes += out.len(),
                Err(e) => {
                    println!("{}: {e}", codec.label());
                    break;
                }
            }
        }
        bytes += enc.end().len();
        let took = start.elapsed().as_secs_f64();
        println!(
            "{} {kbps} kbit/s from {rate} Hz: {:.1}x real time, {:.0} kbit/s produced",
            codec.label(),
            secs as f64 / took.max(1e-9),
            bytes as f64 * 8.0 / secs as f64 / 1000.0
        );
    }
}
