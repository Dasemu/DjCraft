//! Times the CPU compositor at 720p and 1080p: `cargo run --release -p djcraft-video --example
//! composite_bench`. Prints milliseconds per composed picture for each kind of blend.

use djcraft_video::composite::{Compositor, Key, KeyMode, LumaPattern};
use djcraft_video::mix::Cover;
use djcraft_video::Frame;
use std::time::Instant;

fn gradient(w: u32, h: u32, seed: u32) -> Frame {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / w + y * 255 / h + seed) as u8;
            rgba.extend_from_slice(&[v, v.wrapping_mul(3), 255 - v, 255]);
        }
    }
    Frame { width: w, height: h, rgba, index: 0, time: 0.0 }
}

fn main() {
    let green = Key { mode: KeyMode::Chroma, color: [0, 255, 0], tolerance: 0.3 };
    let black = Key { mode: KeyMode::Luma, color: [0, 0, 0], tolerance: 0.2 };
    for (w, h) in [(1280, 720), (1920, 1080)] {
        let (a, b) = (gradient(w, h, 0), gradient(w, h, 90));
        let mut c = Compositor::new();
        let cases: Vec<(String, Cover, LumaPattern, Key)> = vec![
            ("fade (no key)".into(), Cover::Mix(0.4), LumaPattern::Linear, Key::OFF),
            ("additive".into(), Cover::Add(0.4), LumaPattern::Linear, Key::OFF),
            ("pattern, diagonal".into(), Cover::Luma(0.4), LumaPattern::Linear, Key::OFF),
            ("pattern, clock sweep".into(), Cover::Luma(0.4), LumaPattern::Clock, Key::OFF),
            ("pattern, noise".into(), Cover::Luma(0.4), LumaPattern::Noise, Key::OFF),
            ("brightness key on B".into(), Cover::Side(true), LumaPattern::Linear, black),
            ("colour key on B".into(), Cover::Side(true), LumaPattern::Linear, green),
        ];
        for (name, cover, pattern, key) in cases {
            // The first call builds the pattern; time the steady state.
            let first = Instant::now();
            drop(c.compose(&a, &b, cover, pattern, Key::OFF, key));
            let first_ms = first.elapsed().as_secs_f64() * 1000.0;
            let runs = 30;
            let t = Instant::now();
            for _ in 0..runs {
                drop(c.compose(&a, &b, cover, pattern, Key::OFF, key));
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
            println!("{w}x{h}  {name:<24} {ms:6.2} ms/picture   (first call {first_ms:.1} ms)");
        }
    }
}
