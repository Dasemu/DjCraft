//! Write a synthetic music video (H.264 pictures with their frame number drawn in, a PCM tone)
//! for trying video decks without a real file.
//!
//! `cargo run -p djcraft-video --example test_clip -- OUT.mov [SECONDS]`

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(out) = args.first() else {
        eprintln!("usage: test_clip OUT.mov [SECONDS]");
        std::process::exit(2);
    };
    let secs: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let fps = 25;
    match djcraft_video::synth::h264_mov(secs * fps as usize, 50, fps, true) {
        Ok(bytes) => {
            if let Err(e) = std::fs::write(out, bytes) {
                eprintln!("test_clip: {e}");
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("test_clip: {e}");
            std::process::exit(1);
        }
    }
}
