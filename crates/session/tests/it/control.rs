//! The control channel over a real localhost socket.

use crate::session;
use djcraft_session::control::{handle_session, ControlServer};
use djcraft_session::FileAccess;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn request(
    port: u16,
    token: &str,
    method: &str,
    params: Value,
    s: &mut djcraft_session::Session,
    server: &ControlServer,
) -> Value {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .write_all(craft_control_protocol::request_line(1, Some(token), method, &params).as_bytes())
        .unwrap();
    stream.set_nonblocking(false).unwrap();
    let reader_stream = stream.try_clone().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(reader_stream).read_line(&mut line);
        let _ = tx.send(line);
    });
    // Answer on this thread, as the app's UI thread does.
    let start = Instant::now();
    loop {
        server.poll(|m, p| {
            handle_session(s, m, p).unwrap_or_else(|| djcraft_session::control::reply_err("unknown"))
        });
        if let Ok(line) = rx.try_recv() {
            return serde_json::from_str(&line).unwrap_or(Value::Null);
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no reply");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn executes_commands_with_the_token_and_refuses_without() {
    let dir = tempfile::tempdir().unwrap();
    let token_file = dir.path().join("token");
    let server = ControlServer::start(0, &token_file).unwrap();
    let token = std::fs::read_to_string(&token_file).unwrap();
    let mut s = session(FileAccess::Unconfined);

    let r = request(
        server.port,
        &token,
        "engine.execute",
        json!({"command": "mixer.crossfader.set", "params": {"value": 0.2}}),
        &mut s,
        &server,
    );
    assert_eq!(r["ok"], true, "{r}");
    assert!((s.mixer.crossfader - 0.2).abs() < 1e-6);

    let r = request(server.port, &token, "session.inspect", json!({}), &mut s, &server);
    assert!((r["result"]["mixer"]["crossfader"].as_f64().unwrap() - 0.2).abs() < 1e-6);

    let r = request(
        server.port,
        &token,
        "engine.execute",
        json!({"command": "mixer.crossfader.set", "params": {"value": 7}}),
        &mut s,
        &server,
    );
    assert_eq!(r["ok"], false);

    let r = request(
        server.port,
        &"0".repeat(64),
        "engine.execute",
        json!({"command": "mixer.crossfader.set", "params": {"value": 0.9}}),
        &mut s,
        &server,
    );
    assert_eq!(r["ok"], false);
    assert!((s.mixer.crossfader - 0.2).abs() < 1e-6, "unauthenticated request ran");
}

#[test]
fn the_channel_listens_on_loopback_only() {
    let dir = tempfile::tempdir().unwrap();
    let server = ControlServer::start(0, &dir.path().join("token")).unwrap();
    assert!(server.addr.is_ipv4() && server.addr.ip().is_loopback(), "{}", server.addr);
    assert_eq!(server.addr.port(), server.port);
}
