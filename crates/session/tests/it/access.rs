//! File confinement: a confined session reads and writes only inside its roots.

use crate::{session, write_click_track};
use craft_mcp::roots::Roots;
use djcraft_session::{commands, FileAccess};
use serde_json::json;

struct Dirs {
    _tmp: tempfile::TempDir,
    read: std::path::PathBuf,
    write: std::path::PathBuf,
    outside: std::path::PathBuf,
}

fn dirs() -> Dirs {
    let tmp = tempfile::tempdir().unwrap();
    let read = tmp.path().join("in");
    let write = tmp.path().join("out");
    let outside = tmp.path().join("elsewhere");
    for d in [&read, &write, &outside] {
        std::fs::create_dir(d).unwrap();
    }
    write_click_track(&read.join("ok.wav"), 120.0, 2);
    write_click_track(&outside.join("secret.wav"), 120.0, 2);
    Dirs { _tmp: tmp, read, write, outside }
}

fn confined(d: &Dirs) -> djcraft_session::Session {
    session(FileAccess::Confined(
        Roots::new(std::slice::from_ref(&d.read), std::slice::from_ref(&d.write)).unwrap(),
    ))
}

#[test]
fn reads_only_inside_the_read_roots() {
    let d = dirs();
    let mut s = confined(&d);
    assert!(
        commands::execute(&mut s, "deck.load", &json!({"deck": 1, "path": d.read.join("ok.wav")})).is_ok()
    );
    for path in [d.outside.join("secret.wav"), d.read.join("..").join("elsewhere").join("secret.wav")] {
        let err = commands::execute(&mut s, "deck.load", &json!({"deck": 2, "path": path})).unwrap_err();
        assert!(err.to_string().contains("rejected"), "{err}");
        assert!(s.decks[1].path.is_none());
    }
    let err = commands::execute(
        &mut s,
        "sampler.pad.load",
        &json!({"pad": 1, "path": d.outside.join("secret.wav")}),
    );
    assert!(err.is_err());
    assert!(commands::execute(&mut s, "library.scan", &json!({"path": d.outside})).is_err());
    assert!(commands::execute(
        &mut s,
        "library.import",
        &json!({"kind": "m3u", "path": d.outside.join("x.m3u")})
    )
    .is_err());
    // A library track whose file lies outside cannot be loaded either.
    let id =
        s.library.lock().upsert_track(&d.outside.join("secret.wav"), &Default::default(), 1, 1).unwrap().0;
    assert!(commands::execute(&mut s, "deck.load", &json!({"deck": 3, "track_id": id})).is_err());
}

#[test]
fn writes_only_inside_the_write_roots() {
    let d = dirs();
    let mut s = confined(&d);
    for path in [d.outside.join("mix.wav"), d.read.join("mix.wav"), d.write.join("..").join("mix.wav")] {
        assert!(
            commands::execute(&mut s, "render.start", &json!({"path": path})).is_err(),
            "{}",
            path.display()
        );
        assert!(!path.exists());
    }
    assert!(commands::execute(&mut s, "render.start", &json!({"path": d.write.join("mix.wav")})).is_ok());
    assert!(commands::execute(&mut s, "render.stop", &json!({})).is_ok());
    assert!(d.write.join("mix.wav").exists());
}

#[cfg(unix)]
#[test]
fn symlinks_out_of_a_root_are_refused() {
    let d = dirs();
    std::os::unix::fs::symlink(d.outside.join("secret.wav"), d.read.join("link.wav")).unwrap();
    std::os::unix::fs::symlink(&d.outside, d.write.join("escape")).unwrap();
    let mut s = confined(&d);
    assert!(
        commands::execute(&mut s, "deck.load", &json!({"deck": 1, "path": d.read.join("link.wav")})).is_err()
    );
    let target = d.write.join("escape").join("mix.wav");
    assert!(commands::execute(&mut s, "render.start", &json!({"path": target})).is_err());
    assert!(!d.outside.join("mix.wav").exists());
}
