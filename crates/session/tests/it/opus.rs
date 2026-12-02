//! Opus sound: a music video whose audio is Opus loads on a deck, with its pictures.

use crate::{run, session};
use craft_audio::craft_media::matroska::{Demuxer, MkvWriter, MuxOptions, TrackKind, TrackSpec};
use craft_audio::{AudioBuffer, CodecId, EncodeOptions, PacketEncoder};
use djcraft_session::FileAccess;
use serde_json::json;
use std::io::Cursor;

const SECS: f64 = 3.0;
const FPS: u32 = 25;

/// djcraft-video's synthetic Motion JPEG movie, remuxed with an Opus tone as its sound.
fn music_video() -> Vec<u8> {
    let pictures = djcraft_video::synth::mjpeg_mkv((SECS * f64::from(FPS)) as usize, FPS).unwrap();
    let mut demux = Demuxer::from_reader(Cursor::new(pictures)).unwrap();
    let mut frames = Vec::new();
    while let Some(p) = demux.next_packet().unwrap() {
        frames.push((p.pts_ns, p.data));
    }

    let n = (48_000.0 * SECS) as usize;
    let tone: Vec<f32> =
        (0..n).map(|i| 0.3 * (i as f32 * std::f32::consts::TAU * 330.0 / 48_000.0).sin()).collect();
    let buf = AudioBuffer { sample_rate: 48_000, channels: vec![tone.clone(), tone] };
    let mut enc = PacketEncoder::new(CodecId::Opus, &EncodeOptions::default(), 48_000, 2).unwrap();
    let mut packets = enc.encode(&buf.channels, n).unwrap();
    packets.extend(enc.finish().unwrap());
    let ns = |samples: u64| samples * 1_000_000_000 / 48_000;

    let mut video = TrackSpec::new(TrackKind::Video, "V_MJPEG");
    video.video_size = Some((128, 32));
    video.default_duration_ns = Some(1_000_000_000 / u64::from(FPS));
    let mut audio = TrackSpec::new(TrackKind::Audio, "A_OPUS");
    audio.codec_private = enc.codec_params().extradata.clone();
    audio.audio = Some((48_000.0, 2, None));
    audio.codec_delay_ns = ns(u64::from(enc.priming()));
    let mut w = MkvWriter::new(Cursor::new(Vec::new()), vec![video, audio], MuxOptions::default()).unwrap();
    let mut pics = frames.iter().peekable();
    for p in &packets {
        let at = ns(p.pts) as i64;
        while let Some((pts, data)) = pics.next_if(|(pts, _)| *pts <= at) {
            w.write_frame(0, *pts, true, data, None).unwrap();
        }
        w.write_frame(1, at, true, &p.data, Some(ns(u64::from(p.duration)))).unwrap();
    }
    for (pts, data) in pics {
        w.write_frame(0, *pts, true, data, None).unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn a_music_video_with_opus_sound_loads_on_a_deck() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.mkv");
    std::fs::write(&file, music_video()).unwrap();
    let mut s = session(FileAccess::Unconfined);
    let out = run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    assert_eq!(out["loading"], false, "{out}");
    let st = run(&mut s, "deck.state", json!({"deck": 1}));
    let secs = st["duration_secs"].as_f64().unwrap_or(0.0);
    assert!((secs - SECS).abs() < 0.05, "deck holds {secs} s of sound: {st}");
    run(&mut s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    let pos = run(&mut s, "deck.state", json!({"deck": 1}))["position_secs"].as_f64().unwrap();
    assert!(pos > 0.5, "the deck does not play: {pos}");
    // The picture opens on the player's own thread, and the session reads the player's status
    // when it ticks: give the thread time on a busy machine, and tick before looking again.
    let mut video = run(&mut s, "video.state", json!({}));
    for _ in 0..100 {
        if video["decks"][0]["opening"] != true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        run(&mut s, "session.advance", json!({"seconds": 0.01}));
        video = run(&mut s, "video.state", json!({}));
    }
    assert_eq!(video["decks"][0]["decodable"], true, "{video}");
}
