//! Integration tests: synthetic movies with frame numbers in the pictures, decoded through the
//! public API, checking that the picture shown at a time is the right one.

use djcraft_video::synth::{frame_number, h264_mov, h264_mov_with, mjpeg_mkv};
use djcraft_video::{FrameDecoder, Media, PlayerConfig, VideoError, VideoPlayer};
use std::time::{Duration, Instant};

const FPS: u32 = 25;

fn number_at(dec: &mut FrameDecoder, secs: f64) -> u32 {
    let i = dec.media().index_at(secs);
    let f = dec.frame(i).unwrap();
    frame_number(&f).unwrap()
}

#[test]
fn both_containers_report_their_pictures() {
    let mkv = Media::from_bytes(mjpeg_mkv(30, FPS).unwrap()).unwrap();
    let mov = Media::from_bytes(h264_mov(30, 10, FPS, true).unwrap()).unwrap();
    assert!(mov.info().has_audio && !mkv.info().has_audio);
    for m in [&mkv, &mov] {
        let info = m.info();
        assert!(info.decodable(), "{info:?}");
        assert_eq!(info.frame_count, 30);
        assert!((info.frame_rate - f64::from(FPS)).abs() < 0.5, "{info:?}");
        assert!((info.duration - 30.0 / f64::from(FPS)).abs() < 0.1, "{info:?}");
    }
}

#[test]
fn forward_play_shows_each_picture_at_its_time() {
    for bytes in [mjpeg_mkv(40, FPS).unwrap(), h264_mov(40, 12, FPS, false).unwrap()] {
        let mut dec = FrameDecoder::new(Media::from_bytes(bytes).unwrap(), 1920, 1080, 16);
        for k in 0..40u32 {
            // Middle of picture k's display interval.
            let t = (f64::from(k) + 0.5) / f64::from(FPS);
            assert_eq!(number_at(&mut dec, t), k);
        }
    }
}

#[test]
fn sequential_play_does_not_redecode_from_the_keyframe() {
    let mut dec =
        FrameDecoder::new(Media::from_bytes(h264_mov(60, 60, FPS, false).unwrap()).unwrap(), 1920, 1080, 8);
    for i in 0..60 {
        dec.frame(i).unwrap();
    }
    let s = dec.stats();
    assert_eq!(s.restarts, 1, "{s:?}");
    assert!(s.fed <= 61, "playing forward fed {} samples for 60 pictures", s.fed);
}

#[test]
fn jumps_and_reverse_land_on_the_right_picture() {
    let mut dec =
        FrameDecoder::new(Media::from_bytes(h264_mov(100, 20, FPS, false).unwrap()).unwrap(), 1920, 1080, 16);
    // Cue jump forward, then back (hot cue), then a far jump.
    for k in [5u32, 77, 3, 99, 41, 40, 39] {
        assert_eq!(number_at(&mut dec, (f64::from(k) + 0.2) / f64::from(FPS)), k);
    }
    // Reverse play: every picture from 70 down to 45.
    for k in (45..=70u32).rev() {
        assert_eq!(number_at(&mut dec, (f64::from(k) + 0.5) / f64::from(FPS)), k);
    }
}

#[test]
fn delayed_codec_output_is_kept_for_the_next_pictures() {
    let bytes = h264_mov_with(60, 60, FPS, false, false).unwrap();
    let mut dec = FrameDecoder::new(Media::from_bytes(bytes).unwrap(), 1920, 1080, 8);
    for i in 0..60 {
        assert_eq!(frame_number(&dec.frame(i).unwrap()), Some(i as u32));
    }
    let s = dec.stats();
    assert_eq!(s.restarts, 1, "{s:?}");
    assert!(s.fed <= 61, "{s:?}");
}

#[test]
fn a_seek_starts_from_the_keyframe_before_the_target() {
    let mut dec =
        FrameDecoder::new(Media::from_bytes(h264_mov(100, 20, FPS, false).unwrap()).unwrap(), 1920, 1080, 4);
    dec.frame(90).unwrap();
    let s = dec.stats();
    // Keyframe 80 to picture 90: 11 samples, not the 91 from the start.
    assert!(s.fed <= 12, "{s:?}");
}

#[test]
fn reverse_play_reuses_the_cached_window() {
    let mut dec =
        FrameDecoder::new(Media::from_bytes(h264_mov(60, 60, FPS, false).unwrap()).unwrap(), 1920, 1080, 32);
    let mut cancel = || false;
    dec.frame_keeping(50, 30..=50, &mut cancel).unwrap();
    let fed = dec.stats().fed;
    for i in (31..50).rev() {
        assert!(dec.is_cached(i), "picture {i} was not kept");
        dec.frame(i).unwrap();
    }
    assert_eq!(dec.stats().fed, fed, "reverse steps inside the window decoded again");
}

#[test]
fn a_loop_wraps_to_its_start_picture() {
    let mut dec = FrameDecoder::new(Media::from_bytes(mjpeg_mkv(50, FPS).unwrap()).unwrap(), 1920, 1080, 16);
    // A two-beat loop from picture 20 to 30, played twice.
    for _ in 0..2 {
        for k in 20..30u32 {
            assert_eq!(number_at(&mut dec, (f64::from(k) + 0.5) / f64::from(FPS)), k);
        }
    }
}

#[test]
fn times_outside_the_track_hold_the_nearest_picture() {
    let mut dec = FrameDecoder::new(Media::from_bytes(mjpeg_mkv(10, FPS).unwrap()).unwrap(), 1920, 1080, 4);
    assert_eq!(number_at(&mut dec, -3.0), 0);
    assert_eq!(number_at(&mut dec, 1000.0), 9);
    assert_eq!(number_at(&mut dec, f64::NAN), 0);
}

#[test]
fn frames_are_downscaled_to_the_output_size() {
    let mut dec =
        FrameDecoder::new(Media::from_bytes(h264_mov(3, 1, FPS, false).unwrap()).unwrap(), 128, 128, 4);
    let f = dec.frame(2).unwrap();
    assert!(f.width <= 128 && f.height <= 128);
    assert_eq!(frame_number(&f), Some(2));
}

fn wait_for(player: &VideoPlayer, want: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some((_, f)) = player.latest() {
            if frame_number(&f) == Some(want) {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

#[test]
fn the_player_thread_follows_the_requested_time() {
    let media = Media::from_bytes(h264_mov(80, 16, FPS, false).unwrap()).unwrap();
    let player = VideoPlayer::with_media(media, PlayerConfig::default()).unwrap();
    for k in [0u32, 1, 2, 60, 59, 10, 79] {
        player.request((f64::from(k) + 0.5) / f64::from(FPS));
        assert!(wait_for(&player, k), "picture {k} never shown; status {:?}", player.status());
    }
    // Fast scrubbing: only the last position matters.
    for k in 0..70u32 {
        player.request((f64::from(k) + 0.5) / f64::from(FPS));
    }
    assert!(wait_for(&player, 69));
    let st = player.status();
    assert!(st.info.as_ref().is_some_and(|i| i.decodable()) && st.error.is_none(), "{st:?}");
}

#[test]
fn an_unknown_picture_codec_is_reported_not_fatal() {
    use craft_media::matroska::{MkvWriter, MuxOptions, TrackKind, TrackSpec};
    let mut v = TrackSpec::new(TrackKind::Video, "V_THEORA");
    v.video_size = Some((64, 48));
    let mut a = TrackSpec::new(TrackKind::Audio, "A_PCM/INT/LIT");
    a.audio = Some((48_000.0, 2, Some(16)));
    let mut w = MkvWriter::new(std::io::Cursor::new(Vec::new()), vec![v, a], MuxOptions::default()).unwrap();
    for i in 0..5i64 {
        w.write_frame(0, i * 40_000_000, true, &[1, 2, 3, 4], Some(40_000_000)).unwrap();
        w.write_frame(1, i * 40_000_000, true, &[0u8; 64], None).unwrap();
    }
    let media = Media::from_bytes(w.finish().unwrap().into_inner()).unwrap();
    let why = media.info().unsupported.clone().unwrap();
    assert!(why.contains("not supported"), "{why}");
    let mut dec = FrameDecoder::new(media, 64, 64, 4);
    assert!(matches!(dec.frame(0), Err(VideoError::Unsupported(_))));
}

#[test]
fn hostile_input_never_panics() {
    let good = h264_mov(12, 4, FPS, true).unwrap();
    let mkv = mjpeg_mkv(12, FPS).unwrap();
    let mut inputs: Vec<Vec<u8>> =
        vec![Vec::new(), vec![0; 3], b"\x1a\x45\xdf\xa3".to_vec(), b"\0\0\0\x08ftyp".to_vec()];
    for src in [&good, &mkv] {
        for cut in [16, 64, src.len() / 3, src.len() / 2, src.len() - 7] {
            inputs.push(src.get(..cut).unwrap_or_default().to_vec());
        }
        // Flip bytes throughout (headers, indexes and picture data).
        for step in [7usize, 31, 101] {
            let mut b = src.clone();
            for i in (0..b.len()).step_by(step) {
                b[i] ^= 0x5a;
            }
            inputs.push(b);
        }
    }
    // The lyrics reader gets the same damaged bytes, and LRC-shaped junk.
    inputs.push(b"[00:01.00]a\n[99:99]b\n[offset:-9e9]\n<00:01>[".to_vec());
    inputs.push(vec![b'['; 70_000]);
    for bytes in inputs {
        let _ = djcraft_video::lyrics::parse(&bytes);
        if let Ok(media) = Media::from_bytes(bytes) {
            let n = media.len();
            let mut dec = FrameDecoder::new(media, 320, 240, 4);
            for i in [0, n / 2, n.saturating_sub(1), n + 5] {
                let _ = dec.frame(i);
            }
        }
    }
}
