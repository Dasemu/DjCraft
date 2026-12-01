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
