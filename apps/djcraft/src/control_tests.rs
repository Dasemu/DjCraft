//! The control channel is confined to the `--automation-*-root` folders (or to no files at all),
//! while the operator's own clicks and keys are not.

use crate::app::DjCraftApp;
use crate::CliArgs;
use djcraft_session::{AudioMode, LibraryLocation, Session, SessionOptions};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Rig {
    _tmp: tempfile::TempDir,
    app: DjCraftApp,
    port: u16,
    token: String,
    /// `in/` (read root), `out/` (write root), `elsewhere/` (neither).
    read: PathBuf,
    write: PathBuf,
    outside: PathBuf,
}

/// A 0.2 s stereo WAV, enough for the loader to accept.
fn write_wav(path: &Path) {
    let frames = 8_820u32;
    let data = frames * 4;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&44_100u32.to_le_bytes());
    b.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.extend(std::iter::repeat_n(0u8, data as usize));
    std::fs::write(path, b).expect("write wav");
}

/// An app on a silent live session; `roots` gives the control channel read and write roots.
fn rig(with_roots: bool) -> Rig {
    let tmp = tempfile::tempdir().expect("temp dir");
    let (read, write, outside) =
        (tmp.path().join("in"), tmp.path().join("out"), tmp.path().join("elsewhere"));
    for d in [&read, &write, &outside] {
        std::fs::create_dir(d).expect("dir");
    }
    write_wav(&read.join("ok.wav"));
    write_wav(&outside.join("secret.wav"));
    let mut opts = SessionOptions::headless(LibraryLocation::Memory, djcraft_session::FileAccess::Unconfined);
    opts.audio = AudioMode::Silent;
    opts.paths =
        djcraft_session::Paths { config_dir: tmp.path().join("config"), data_dir: tmp.path().join("data") };
    let session = Session::open(opts).expect("session");
    let cli = if with_roots {
        CliArgs { read_roots: vec![read.clone()], write_roots: vec![write.clone()], ..Default::default() }
    } else {
        CliArgs::default()
    };
    let mut app = DjCraftApp::build(&egui::Context::default(), session, cli);
    let token_file = tmp.path().join("control-token");
    app.start_control(0, &token_file);
    let port = app.control.as_ref().expect("control channel").port;
    let token = std::fs::read_to_string(&token_file).expect("token");
    Rig { _tmp: tmp, app, port, token, read, write, outside }
}

impl Rig {
    /// One control request, answered on this thread as the UI thread does between frames.
    fn control(&mut self, command: &str, params: Value) -> Value {
        let line = json!({"id": 1, "token": self.token, "method": "engine.execute",
            "params": {"command": command, "params": params}});
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).expect("connect");
        stream.write_all(format!("{line}\n").as_bytes()).expect("send");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reply = String::new();
            let _ = BufReader::new(stream).read_line(&mut reply);
            let _ = tx.send(reply);
        });
        let start = Instant::now();
        loop {
            self.app.poll_control();
            if let Ok(reply) = rx.try_recv() {
                return serde_json::from_str(&reply).expect("a JSON reply");
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no reply");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn refused(&mut self, command: &str, params: Value) -> String {
        let r = self.control(command, params.clone());
        assert_eq!(r["ok"], json!(false), "{command} {params} was not refused: {r}");
        r["error"].as_str().unwrap_or_default().to_string()
    }

    fn allowed(&mut self, command: &str, params: Value) {
        let r = self.control(command, params.clone());
        assert_eq!(r["ok"], json!(true), "{command} {params} was refused: {r}");
    }
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

#[test]
fn without_roots_the_channel_reads_and_writes_no_files() {
    let mut r = rig(false);
    let file = r.read.join("ok.wav");
    for (command, params) in [
        ("deck.load", json!({"deck": 1, "path": s(&file)})),
        ("sampler.pad.load", json!({"pad": 1, "path": s(&file)})),
        ("library.scan", json!({"path": s(&r.read)})),
        ("video.lyrics.load", json!({"deck": 1, "path": s(&file)})),
        ("library.import", json!({"kind": "m3u", "path": s(&file)})),
        ("record.toggle", json!({"path": s(&r.write.join("rec.wav"))})),
        ("render.start", json!({"path": s(&r.write.join("render.wav"))})),
        ("fx.plugin.scan", json!({"path": s(&r.read)})),
        ("midi.mapping.load", json!({"path": s(&file)})),
        ("hid.mapping.load", json!({"path": s(&file)})),
        ("hid.mapping.save", json!({"path": s(&r.write.join("pad.hid.toml"))})),
        ("midi.mapping.export", json!({"path": s(&r.write.join("map.toml"))})),
        ("ui.theme.export", json!({"path": s(&r.write.join("theme.toml"))})),
        ("dvs.timecode.generate", json!({"path": s(&r.write.join("tc.wav")), "minutes": 0.01})),
    ] {
        let why = r.refused(command, params);
        assert!(why.contains("no file access") || why.contains("not available"), "{command}: {why}");
    }
    assert!(!r.write.join("rec.wav").exists());
    assert!(!r.write.join("tc.wav").exists());
    // Controls that touch no file work as before.
    r.allowed("mixer.crossfader.set", json!({"value": 0.25}));
    assert!((r.app.mixer.crossfader - 0.25).abs() < 1e-6);
}

#[test]
fn with_roots_the_channel_stays_inside_them() {
    let mut r = rig(true);
    let ok = r.read.join("ok.wav");
    let secret = r.outside.join("secret.wav");
    r.allowed("deck.load", json!({"deck": 1, "path": s(&ok)}));

    // An absolute path outside, `..` out of a root, and a link inside a root to the outside.
    let dotdot = r.read.join("..").join("elsewhere").join("secret.wav");
    // Symlinks need a privilege on Windows, so the link case runs on Unix only.
    #[cfg(unix)]
    let link = {
        let link = r.read.join("link.wav");
        std::os::unix::fs::symlink(&secret, &link).expect("symlink");
        Some(s(&link))
    };
    #[cfg(not(unix))]
    let link: Option<String> = None;
    let escapes: Vec<String> = [Some(s(&secret)), Some(s(&dotdot)), link].into_iter().flatten().collect();
    for path in &escapes {
        let why = r.refused("deck.load", json!({"deck": 2, "path": path}));
        assert!(why.contains("outside the read roots"), "{path}: {why}");
        let why = r.refused("sampler.pad.load", json!({"pad": 1, "path": path}));
        assert!(why.contains("outside the read roots"), "{path}: {why}");
        let why = r.refused("library.import", json!({"kind": "m3u", "path": path}));
        assert!(why.contains("outside the read roots"), "{path}: {why}");
        let why = r.refused("library.scan", json!({"path": path}));
        assert!(why.contains("outside the read roots"), "{path}: {why}");
        let why = r.refused("hid.mapping.load", json!({"path": path}));
        assert!(why.contains("outside the read roots"), "{path}: {why}");
        let why = r.refused("video.lyrics.load", json!({"deck": 1, "path": path}));
        assert!(why.contains("outside the read roots"), "{path}: {why}");
    }
    assert!(r.app.decks[1].path.is_none(), "deck B must not have taken a path outside the roots");

    // Writes: only inside the write root, also through `..` and absolute paths.
    let in_out = r.write.join("rec.wav");
    let write_escapes = [
        s(&r.outside.join("rec.wav")),
        s(&r.write.join("..").join("elsewhere").join("rec.wav")),
        s(&r.read.join("rec.wav")),
    ];
    for path in &write_escapes {
        let why = r.refused("record.toggle", json!({"path": path}));
        assert!(why.contains("outside the write roots"), "{path}: {why}");
        let why = r.refused("hid.mapping.save", json!({"path": path}));
        assert!(why.contains("outside the write roots") || why.contains("no mapping"), "{path}: {why}");
        let why = r.refused("dvs.timecode.generate", json!({"path": path, "minutes": 0.01}));
        assert!(why.contains("outside the write roots"), "{path}: {why}");
    }
    assert!(!r.outside.join("rec.wav").exists());
    // The file is written in the background (this session is live): wait for the job.
    r.allowed("dvs.timecode.generate", json!({"path": s(&r.write.join("tc.wav")), "minutes": 0.01}));
    let start = Instant::now();
    while r.control("dvs.timecode.state", json!({}))["result"]["state"] != json!("done") {
        r.app.session.tick();
        assert!(start.elapsed() < Duration::from_secs(20), "the timecode job did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(r.write.join("tc.wav").exists(), "timecode inside the write root is written");
    assert!(!r.write.join("tc.wav.djcraft-partial").exists(), "no temporary file is left");
    // Nothing runs now, so there is nothing to cancel.
    let why = r.refused("dvs.timecode.cancel", json!({}));
    assert!(why.contains("no timecode file"), "{why}");
    assert!(!r.outside.join("rec.wav").exists() && !r.read.join("rec.wav").exists());
    r.allowed("record.toggle", json!({"path": s(&in_out)}));
    r.allowed("record.toggle", json!({}));
    assert!(in_out.exists(), "a recording inside the write root is made");

    // Export a playlist: inside the write root only.
    r.allowed("library.playlist.create", json!({"name": "Set"}));
    r.app.refresh_browser();
    let playlist = r.app.browser.playlists.first().map(|p| p.id).expect("playlist");
    for path in &write_escapes {
        let why = r.refused("library.export", json!({"playlist": playlist, "path": path}));
        assert!(why.contains("outside the write roots"), "{path}: {why}");
    }
    r.allowed("library.export", json!({"playlist": playlist, "path": s(&r.write.join("set.m3u8"))}));
    assert!(r.write.join("set.m3u8").exists());
}

#[test]
fn the_operators_own_clicks_are_not_confined() {
    let mut r = rig(true);
    let secret = r.outside.join("secret.wav");
    // A control request first (which confines), then the window's own command: not confined.
    r.refused("deck.load", json!({"deck": 1, "path": s(&secret)}));
    assert!(!r.app.session.access.is_confined(), "the operator's access is restored after a request");
    r.app.run("deck.load", json!({"deck": 1, "path": s(&secret)}));
    assert_eq!(r.app.decks[0].path.as_deref(), Some(secret.as_path()));
}
