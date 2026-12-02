//! Video decks without the window: a movie on a deck follows the deck's position, and the video
//! mixer is driven by its commands.

use crate::{run, session};
use djcraft_session::{commands as cmds, FileAccess, Session};
use serde_json::json;
use std::time::{Duration, Instant};

const FPS: u32 = 25;

/// The frame number drawn into the deck's newest picture, once it shows the one for `want`.
fn wait_for_picture(s: &mut Session, deck: usize, want: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        s.tick();
        let shown = s.video.decks[deck]
            .as_ref()
            .and_then(|v| v.latest())
            .and_then(|(_, f)| djcraft_video::synth::frame_number(&f));
        if shown == Some(want) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

fn movie_session(dir: &std::path::Path) -> Session {
    let file = dir.join("clip.mov");
    std::fs::write(&file, djcraft_video::synth::h264_mov(100, 25, FPS, true).unwrap()).unwrap();
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    s
}

#[test]
fn a_movie_follows_its_deck_and_reaches_the_mix() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = movie_session(dir.path());
    assert!(
        wait_for_picture(&mut s, 0, 0),
        "first picture never shown: {}",
        run(&mut s, "video.state", json!({}))
    );
    run(&mut s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(&mut s, "session.advance", json!({"seconds": 2.0}));
    run(&mut s, "deck.play", json!({"deck": 1, "state": "pause"}));
    let pos = run(&mut s, "deck.state", json!({"deck": 1}))["position_secs"].as_f64().unwrap();
    let want = (pos * f64::from(FPS)).floor() as u32;
    assert!(want > 0);
    assert!(wait_for_picture(&mut s, 0, want), "picture {want} for {pos} s never shown");
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(st["decks"][0]["decodable"], true, "{st}");
    assert_eq!(st["dominant_deck"], 1, "{st}");
    // session.state carries the same section.
    assert_eq!(run(&mut s, "session.state", json!({}))["video"]["dominant_deck"], 1);
}

#[test]
fn mixer_commands_change_the_mix() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "video.transition.set", json!({"transition": "wipe_left"}));
    assert_eq!(run(&mut s, "video.state", json!({}))["transition"], "wipe_left");
    let next = run(&mut s, "video.transition.next", json!({}));
    assert_ne!(next["transition"], "wipe_left");
    // Unlinked, the video fader sets the mix position; linked, the crossfader does.
    run(&mut s, "video.link", json!({"on": false}));
    run(&mut s, "video.fader.set", json!({"value": 0.8}));
    run(&mut s, "mixer.crossfader.set", json!({"value": 0.1}));
    assert!((run(&mut s, "video.state", json!({}))["position"].as_f64().unwrap() - 0.8).abs() < 1e-6);
    run(&mut s, "video.link", json!({}));
    assert!((run(&mut s, "video.state", json!({}))["position"].as_f64().unwrap() - 0.1).abs() < 1e-6);
    run(&mut s, "video.delay.set", json!({"ms": -120}));
    run(&mut s, "video.caption", json!({"on": false}));
    run(&mut s, "video.decode_size.set", json!({"height": "720"}));
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(
        (st["delay_ms"].as_f64(), st["caption"].as_bool(), st["decode_height"].as_u64()),
        (Some(-120.0), Some(false), Some(720))
    );
    // A headless session has no output window: refused, not pretended.
    assert!(cmds::execute(&mut s, "video.output.show", &json!({})).is_err());
    assert!(cmds::execute(&mut s, "video.transition.set", &json!({"transition": "spin"})).is_err());
}

fn two_movies_session(dir: &std::path::Path) -> Session {
    let file = dir.join("clip.mov");
    std::fs::write(&file, djcraft_video::synth::h264_mov(100, 25, FPS, true).unwrap()).unwrap();
    let mut s = session(FileAccess::Unconfined);
    for deck in [1, 2] {
        run(&mut s, "deck.load", json!({"deck": deck, "path": file}));
    }
    s
}

#[test]
fn pattern_transitions_and_keys_compose_the_two_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = two_movies_session(dir.path());
    assert!(wait_for_picture(&mut s, 0, 0) && wait_for_picture(&mut s, 1, 0));
    // The compositor runs only for an open output window.
    s.video.output_open = true;
    run(&mut s, "video.link", json!({"on": false}));
    run(&mut s, "video.transition.set", json!({"transition": "pattern"}));
    run(&mut s, "video.pattern.set", json!({"pattern": "radial"}));
    let composed = |s: &mut Session, fader: f64| {
        run(s, "video.fader.set", json!({"value": fader}));
        s.tick();
        s.video.fx.composite.clone()
    };
    // Between the ends the pictures are blended on one canvas the size of the pictures.
    let mid = composed(&mut s, 0.5).expect("a composed picture");
    let (w, h) = {
        let (_, f) = s.video.decks[0].as_ref().unwrap().latest().unwrap();
        (f.width, f.height)
    };
    assert_eq!((mid.frame.width, mid.frame.height), (w, h));
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(st["composite"]["needed"], true, "{st}");
    assert_eq!(st["pattern"], "radial");
    // At the ends one picture shows alone: the texture path, no composition.
    assert!(composed(&mut s, 0.0).is_none());
    assert!(composed(&mut s, 1.0).is_none());
    // A key needs both pictures even at the end of the fader.
    run(&mut s, "video.transition.set", json!({"transition": "fade"}));
    assert!(composed(&mut s, 1.0).is_none());
    run(
        &mut s,
        "video.key.set",
        json!({"side": "b", "mode": "chroma", "color": "#00ff00", "tolerance": 0.4}),
    );
    assert!(composed(&mut s, 1.0).is_some());
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(st["key"]["b"]["mode"], "chroma");
    assert_eq!(st["key"]["b"]["color"], "#00ff00");
    run(&mut s, "video.key.set", json!({"side": "b", "mode": "off"}));
    assert!(composed(&mut s, 1.0).is_none());
    // A closed output window does no work.
    run(&mut s, "video.key.set", json!({"side": "a", "mode": "luma"}));
    s.video.output_open = false;
    assert!(composed(&mut s, 0.5).is_none());
}

#[test]
fn a_cut_on_the_beat_cuts_at_once_when_no_beat_is_coming() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = two_movies_session(dir.path());
    assert!(wait_for_picture(&mut s, 0, 0) && wait_for_picture(&mut s, 1, 0));
    run(&mut s, "video.transition.set", json!({"transition": "beat_cut"}));
    run(&mut s, "video.link", json!({"on": false}));
    run(&mut s, "video.fader.set", json!({"value": 0.0}));
    s.tick();
    assert_eq!(run(&mut s, "video.state", json!({}))["beat_cut"]["showing"], "A");
    // Neither deck is playing, so no beat will come and the cut happens now.
    run(&mut s, "video.fader.set", json!({"value": 1.0}));
    s.tick();
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(st["beat_cut"]["showing"], "B", "{st}");
    assert_eq!(st["dominant_deck"], 2);
}

#[test]
fn overlay_commands_set_the_text_and_style() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "video.overlay.text", json!({"text": "Happy birthday\nKim"}));
    run(
        &mut s,
        "video.overlay.style",
        json!({"position": "top", "size": "large", "color": "warn", "ticker": true}),
    );
    run(&mut s, "video.overlay.show", json!({"on": true}));
    let o = run(&mut s, "video.state", json!({}))["overlay"].clone();
    assert_eq!(o["text"], "Happy birthday Kim");
    assert_eq!(
        (
            o["visible"].clone(),
            o["position"].clone(),
            o["size"].clone(),
            o["color"].clone(),
            o["ticker"].clone()
        ),
        (json!(true), json!("top"), json!("large"), json!("warn"), json!(true))
    );
    // Without `on` it toggles (what the controller button does); long text is cut.
    run(&mut s, "video.overlay.show", json!({}));
    assert!(!s.config.video.overlay.visible);
    run(&mut s, "video.overlay.text", json!({"text": "x".repeat(3000)}));
    assert!(s.config.video.overlay.text.chars().count() <= djcraft_session::video_fx::MAX_OVERLAY_CHARS);
    for (id, p) in [
        ("video.overlay.style", json!({"position": "left"})),
        ("video.key.set", json!({"side": "b", "color": "green"})),
        ("video.key.set", json!({"side": "c"})),
        ("video.key.set", json!({"side": "a", "tolerance": 2})),
        ("video.pattern.set", json!({"pattern": "spiral"})),
    ] {
        assert!(cmds::execute(&mut s, id, &p).is_err(), "{id} {p}");
    }
    // The window placement commands need the desktop app.
    for id in ["video.output.place", "video.output.next_screen", "video.output.remember"] {
        assert!(cmds::execute(&mut s, id, &json!({"x": 0, "y": 0})).is_err(), "{id}");
    }
}

fn lyrics_session(dir: &std::path::Path, lrc: &str) -> Session {
    let track = dir.join("song.wav");
    crate::write_click_track(&track, 120.0, 20);
    if !lrc.is_empty() {
        std::fs::write(dir.join("song.lrc"), lrc).unwrap();
    }
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "deck.load", json!({"deck": 1, "path": track}));
    s.tick();
    s
}

fn karaoke(s: &mut Session) -> (serde_json::Value, serde_json::Value) {
    let k = run(s, "video.state", json!({}))["karaoke"].clone();
    (k["current"].clone(), k["next"].clone())
}

#[test]
fn lyrics_beside_the_track_follow_the_deck_position() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = lyrics_session(dir.path(), "[00:01.00]one\n[00:03.00]two\n[00:06.00]three\n");
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(st["karaoke"]["lyrics"][0]["lines"], 3, "{st}");
    run(&mut s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(&mut s, "session.advance", json!({"seconds": 0.2}));
    assert_eq!(karaoke(&mut s), (json!(null), json!("one")));
    run(&mut s, "session.advance", json!({"seconds": 1.5}));
    assert_eq!(karaoke(&mut s), (json!("one"), json!("two")));
    run(&mut s, "session.advance", json!({"seconds": 2.0}));
    assert_eq!(karaoke(&mut s), (json!("two"), json!("three")));
    // A jump back (a scratch, a loop, a cue) goes back in the lyrics.
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": 0.0}));
    run(&mut s, "session.advance", json!({"seconds": 1.5}));
    assert_eq!(karaoke(&mut s).0, json!("one"));
    // Switched off, nothing shows.
    run(&mut s, "video.karaoke", json!({"on": false}));
    assert_eq!(karaoke(&mut s), (json!(null), json!(null)));
}

#[test]
fn no_lyrics_file_means_no_line() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = lyrics_session(dir.path(), "");
    run(&mut s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    let st = run(&mut s, "video.state", json!({}));
    assert_eq!(st["karaoke"]["lyrics"], json!([]));
    assert_eq!(karaoke(&mut s), (json!(null), json!(null)));
    // A file without a single timed line is refused, not shown as text.
    let junk = dir.path().join("junk.lrc");
    std::fs::write(&junk, "just some words\nand more words\n").unwrap();
    assert!(cmds::execute(&mut s, "video.lyrics.load", &json!({"deck": 1, "path": junk})).is_err());
    assert_eq!(karaoke(&mut s), (json!(null), json!(null)));
    // Another file can be loaded by hand, and cleared again.
    let other = dir.path().join("other.lrc");
    std::fs::write(&other, "[00:00.00]hello\n").unwrap();
    run(&mut s, "video.lyrics.load", json!({"deck": 1, "path": other}));
    assert_eq!(karaoke(&mut s).0, json!("hello"));
    run(&mut s, "video.lyrics.clear", json!({"deck": 1}));
    assert_eq!(karaoke(&mut s), (json!(null), json!(null)));
}

#[test]
fn lyrics_are_read_only_inside_the_read_roots_and_only_up_to_a_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let (inside, outside) = (tmp.path().join("in"), tmp.path().join("out"));
    std::fs::create_dir(&inside).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let track = inside.join("song.wav");
    crate::write_click_track(&track, 120.0, 5);
    std::fs::write(outside.join("secret.lrc"), "[00:00.00]secret\n").unwrap();
    // A huge file: timed lines first, then far more bytes than the reader takes.
    let mut big = String::from("[00:00.00]start\n");
    big.push_str(&"x".repeat(4 << 20));
    std::fs::write(inside.join("song.lrc"), big).unwrap();
    let access = FileAccess::roots(std::slice::from_ref(&inside), &[]).unwrap();
    let mut s = session(access);
    run(&mut s, "deck.load", json!({"deck": 1, "path": track}));
    run(&mut s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(&mut s, "session.advance", json!({"seconds": 0.3}));
    assert_eq!(karaoke(&mut s).0, json!("start"));
    let err =
        cmds::execute(&mut s, "video.lyrics.load", &json!({"deck": 1, "path": outside.join("secret.lrc")}))
            .unwrap_err();
    assert!(err.to_string().contains("rejected"), "{err}");
    assert_eq!(karaoke(&mut s).0, json!("start"));
}
