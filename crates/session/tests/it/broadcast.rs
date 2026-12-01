//! Live streaming through the command registry, without the window: settings, going live
//! against a minimal source endpoint on localhost, status, and the title override.

use crate::{run, session};
use djcraft_session::{commands as cmds, FileAccess};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

/// Accepts one source connection: answers `100 Continue` and reads the stream until it ends.
/// Returns the request head.
fn one_source(listener: TcpListener) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && sock.read(&mut b).unwrap_or(0) == 1 {
            head.push(b[0]);
        }
        sock.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        let mut sink = [0u8; 4096];
        while sock.read(&mut sink).unwrap_or(0) > 0 {}
        String::from_utf8_lossy(&head).into_owned()
    })
}

#[test]
fn streaming_is_configured_started_and_watched_through_commands() {
    let mut s = session(FileAccess::Unconfined);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = one_source(listener);

    // Not ready without a password: going live is refused with the reason.
    run(&mut s, "broadcast.configure", json!({"host": "127.0.0.1", "port": port, "password": ""}));
    let refused = cmds::execute(&mut s, "broadcast.toggle", &json!({"on": true}));
    assert!(refused.is_err());
    // Header injection is refused when set, not at connect time.
    assert!(cmds::execute(&mut s, "broadcast.configure", &json!({"name": "a\r\nX-Evil: 1"})).is_err());

    let cfg = run(
        &mut s,
        "broadcast.configure",
        json!({"password": "hunter2", "mount": "headless", "format": "opus", "bitrate": 100}),
    );
    assert_eq!(cfg["ready"], json!(true));
    assert_eq!(cfg["format"], json!("opus"));
    assert!(cfg.to_string().find("hunter2").is_none(), "the password never comes back");

    run(&mut s, "broadcast.toggle", json!({"on": true}));
    // Settings are locked while live.
    assert!(cmds::execute(&mut s, "broadcast.configure", &json!({"port": 1})).is_err());
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut status = run(&mut s, "broadcast.status", json!({}));
    while status["state"] != json!("live") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        status = run(&mut s, "broadcast.status", json!({}));
    }
    assert_eq!(status["state"], json!("live"), "{status}");
    assert_eq!(status["method"], json!("PUT"));

    run(&mut s, "broadcast.now_playing", json!({"text": "Manual - Title"}));
    let state = run(&mut s, "session.state", json!({}));
    assert_eq!(state["engine"]["broadcast"]["now_playing"], json!("Manual - Title"), "{}", state["engine"]);

    run(&mut s, "broadcast.toggle", json!({"on": false}));
    let head = server.join().unwrap();
    assert!(head.starts_with("PUT /headless HTTP/1.1"), "{head}");
    assert!(head.contains("Content-Type: application/ogg"));
    assert_eq!(run(&mut s, "broadcast.status", json!({}))["state"], json!("idle"));
    // The engine's tap came back: going live again is possible.
    assert!(!s.engine.broadcast_tap_active());
}
