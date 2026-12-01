//! End-to-end tests against fake Icecast / Shoutcast servers on 127.0.0.1.

use djcraft_broadcast::protocol::send_metadata;
use djcraft_broadcast::{BroadcastConfig, BroadcastState, Broadcaster, ReconnectPolicy, ServerType};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const RATE: u32 = 48_000;

fn policy() -> ReconnectPolicy {
    ReconnectPolicy {
        initial_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(200),
        connect_timeout: Duration::from_secs(2),
        stall_timeout: Duration::from_secs(2),
    }
}

fn config(port: u16) -> BroadcastConfig {
    BroadcastConfig {
        host: "127.0.0.1".into(),
        port,
        mount: "/live".into(),
        user: "source".into(),
        password: "hackme".into(),
        name: "Test Radio".into(),
        description: "Unit test".into(),
        genre: "Techno".into(),
        url: "https://example.org".into(),
        public: true,
        bitrate: 128,
        ..Default::default()
    }
}

/// Feeds a 440 Hz sine into the ring at roughly real time until dropped.
struct Feeder {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Feeder {
    fn start(mut tx: rtrb::Producer<f32>) -> Feeder {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut i = 0u64;
            while !s2.load(Ordering::Relaxed) {
                for _ in 0..480 {
                    let v = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / RATE as f32).sin() * 0.5;
                    i += 1;
                    let _ = tx.push(v);
                    let _ = tx.push(v);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Feeder { stop, handle: Some(handle) }
    }
}

impl Drop for Feeder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn start(cfg: BroadcastConfig) -> (Broadcaster, Feeder) {
    let (tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 18);
    let feeder = Feeder::start(tx);
    let b = Broadcaster::start_with_policy(cfg, RATE, rx, policy()).map_err(|(e, _)| e).unwrap();
    (b, feeder)
}

fn read_head(s: &mut TcpStream) -> String {
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut data = Vec::new();
    let mut b = [0u8; 1];
    while !data.ends_with(b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(1) => data.push(b[0]),
            _ => break,
        }
    }
    String::from_utf8(data).unwrap()
}

fn read_line(s: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut b = [0u8; 1];
    while !data.ends_with(b"\r\n") {
        match s.read(&mut b) {
            Ok(1) => data.push(b[0]),
            _ => break,
        }
    }
    String::from_utf8(data).unwrap()
}

fn read_bytes(s: &mut TcpStream, n: usize) -> Vec<u8> {
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut out = vec![0u8; n];
    s.read_exact(&mut out).unwrap();
    out
}

fn wait_for(b: &Broadcaster, what: &str, f: impl Fn(&djcraft_broadcast::StatusSnapshot) -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if f(&b.status()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}: {:?}", b.status());
}

fn assert_ogg_vorbis(bytes: &[u8]) {
    assert_eq!(&bytes[..4], b"OggS", "stream starts with an Ogg page");
    assert!(bytes.windows(7).any(|w| w == b"\x01vorbis"), "Vorbis identification header");
}

#[test]
fn icecast_put_handshake_and_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let head = read_head(&mut s);
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        let bytes = read_bytes(&mut s, 6000);
        (head, bytes, s)
    });
    let (b, _feeder) = start(config(port));
    let (head, bytes, _sock) = server.join().unwrap();
    assert!(head.starts_with("PUT /live HTTP/1.1\r\n"), "{head}");
    assert!(head.contains(&format!("Host: 127.0.0.1:{port}\r\n")));
    assert!(head.contains("Authorization: Basic c291cmNlOmhhY2ttZQ==\r\n"));
    assert!(head.contains("Content-Type: application/ogg\r\n"));
    assert!(head.contains("Ice-Name: Test Radio\r\n"));
    assert!(head.contains("Ice-Description: Unit test\r\n"));
    assert!(head.contains("Ice-Genre: Techno\r\n"));
    assert!(head.contains("Ice-Url: https://example.org\r\n"));
    assert!(head.contains("Ice-Public: 1\r\n"));
    assert!(head.contains("Expect: 100-continue\r\n"));
    assert!(!head.contains("hackme"), "password only travels base64-encoded in the auth header");
    assert_ogg_vorbis(&bytes);
    wait_for(&b, "live", |s| s.state == BroadcastState::Live && s.bytes_sent >= 6000);
    assert!(b.status().uptime.is_some());
    assert!(b.stop().is_some(), "consumer handed back");
}

#[test]
fn put_rejected_falls_back_to_source() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let first = read_head(&mut s);
        s.write_all(b"HTTP/1.0 405 Method Not Allowed\r\n\r\n").unwrap();
        drop(s);
        let (mut s, _) = listener.accept().unwrap();
        let second = read_head(&mut s);
        s.write_all(b"HTTP/1.0 200 OK\r\n\r\n").unwrap();
        let bytes = read_bytes(&mut s, 2000);
        (first, second, bytes, s)
    });
    let (b, _feeder) = start(config(port));
    let (first, second, bytes, _sock) = server.join().unwrap();
    assert!(first.starts_with("PUT /live "));
    assert!(second.starts_with("SOURCE /live HTTP/1.0\r\n"), "{second}");
    assert!(second.contains("Authorization: Basic c291cmNlOmhhY2ttZQ==\r\n"));
    assert!(!second.contains("Expect:"));
    assert_ogg_vorbis(&bytes);
    wait_for(&b, "live", |s| s.state == BroadcastState::Live);
    b.stop();
}

#[test]
fn auth_failure_is_reported_and_not_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (b, _feeder) = start(config(port));
    let (mut s, _) = listener.accept().unwrap();
    let _ = read_head(&mut s);
    s.write_all(b"HTTP/1.1 401 Authentication Required\r\n\r\n").unwrap();
    drop(s);
    wait_for(&b, "error", |s| s.state == BroadcastState::Error);
    assert!(b.status().message.contains("authentication"), "{}", b.status().message);
    // No further attempts.
    listener.set_nonblocking(true).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert!(listener.accept().is_err(), "no reconnect after an auth failure");
    b.stop();
}

#[test]
fn mount_in_use_is_reported_and_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (b, _feeder) = start(config(port));
    for _ in 0..2 {
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_head(&mut s);
        s.write_all(b"HTTP/1.0 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nMountpoint in use").unwrap();
    }
    wait_for(&b, "reconnecting", |s| s.state == BroadcastState::Reconnecting && s.message.contains("in use"));
    b.stop();
}

#[test]
fn connection_refused_is_reported() {
    // Grab a free port and close it again so nothing listens there.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    // Windows retries a refused loopback connect for about two seconds before reporting it, so
    // the connect timeout must be longer than that or the attempt ends as a timeout instead.
    let policy = ReconnectPolicy { connect_timeout: Duration::from_secs(8), ..policy() };
    let (tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 18);
    let _feeder = Feeder::start(tx);
    let b = Broadcaster::start_with_policy(config(port), RATE, rx, policy).map_err(|(e, _)| e).unwrap();
    wait_for(&b, "refused", |s| s.state == BroadcastState::Reconnecting && s.message.contains("refused"));
    b.stop();
}

#[test]
fn reconnects_after_server_closes_the_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (b, _feeder) = start(config(port));
    {
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_head(&mut s);
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        let bytes = read_bytes(&mut s, 1000);
        assert_ogg_vorbis(&bytes);
    } // server hangs up
    let (mut s, _) = listener.accept().unwrap();
    let head = read_head(&mut s);
    assert!(head.starts_with("PUT /live "));
    s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
    // A fresh session starts a fresh Ogg stream with headers.
    let bytes = read_bytes(&mut s, 1000);
    assert_ogg_vorbis(&bytes);
    wait_for(&b, "reconnected", |s| s.state == BroadcastState::Live && s.reconnects >= 1);
    b.stop();
}

/// Two consecutive free ports (Shoutcast uses port and port + 1).
fn port_pair() -> (TcpListener, TcpListener) {
    for _ in 0..50 {
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = a.local_addr().unwrap().port();
        if p == u16::MAX {
            continue;
        }
        if let Ok(b) = TcpListener::bind(("127.0.0.1", p + 1)) {
            return (a, b);
        }
    }
    panic!("no consecutive free ports");
}

#[test]
fn shoutcast_handshake_stream_and_metadata() {
    let (admin, source) = port_pair();
    let port = admin.local_addr().unwrap().port();
    let src = std::thread::spawn(move || {
        let (mut s, _) = source.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let pw = read_line(&mut s);
        s.write_all(b"OK2\r\nicy-caps:11\r\n\r\n").unwrap();
        let head = read_head(&mut s);
        let bytes = read_bytes(&mut s, 1000);
        (pw, head, bytes, s)
    });
    let meta = std::thread::spawn(move || {
        let (mut s, _) = admin.accept().unwrap();
        let req = read_head(&mut s);
        s.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n<html></html>").unwrap();
        req
    });
    let cfg = BroadcastConfig { server: ServerType::Shoutcast, ..config(port) };
    let (tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 18);
    let _feeder = Feeder::start(tx);
    let b = Broadcaster::start_with_policy(cfg, RATE, rx, policy()).map_err(|(e, _)| e).unwrap();
    b.set_now_playing("Artist - Title");
    let (pw, head, bytes, _sock) = src.join().unwrap();
    assert_eq!(pw, "hackme\r\n");
    assert!(head.contains("icy-name:Test Radio\r\n"), "{head}");
    assert!(head.contains("icy-genre:Techno\r\n"));
    assert!(head.contains("icy-pub:1\r\n"));
    assert!(head.contains("icy-br:128\r\n"));
    assert!(head.contains("content-type:application/ogg\r\n"));
    assert_ogg_vorbis(&bytes);
    let req = meta.join().unwrap();
    assert!(
        req.starts_with("GET /admin.cgi?pass=hackme&mode=updinfo&song=Artist%20-%20Title HTTP/1.0\r\n"),
        "{req}"
    );
    wait_for(&b, "metadata", |s| s.now_playing.as_deref() == Some("Artist - Title"));
    b.stop();
}

#[test]
fn icecast_metadata_request_over_the_wire() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let req = read_head(&mut s);
        s.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/xml\r\n\r\n<iceresponse/>").unwrap();
        req
    });
    send_metadata(&config(port), "Daft Punk - One More Time", Duration::from_secs(2)).unwrap();
    let req = server.join().unwrap();
    assert!(
        req.starts_with("GET /admin/metadata?mode=updinfo&mount=%2Flive&song=Daft%20Punk%20-%20One%20More%20Time HTTP/1.0\r\n"),
        "{req}"
    );
    assert!(req.contains("Authorization: Basic c291cmNlOmhhY2ttZQ==\r\n"));

    // A rejected update is an error, not a silent success.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_head(&mut s);
        s.write_all(b"HTTP/1.0 401 Unauthorized\r\n\r\n").unwrap();
    });
    let err = send_metadata(&config(port), "x", Duration::from_secs(2)).unwrap_err();
    server.join().unwrap();
    assert_eq!(err, djcraft_broadcast::BroadcastError::AuthFailed);
}

#[test]
fn ogg_metadata_goes_in_band_on_icecast() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (b, _feeder) = start(config(port));
    let (mut s, _) = listener.accept().unwrap();
    let _ = read_head(&mut s);
    s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
    let _ = read_bytes(&mut s, 500);
    b.set_now_playing("New - Track");
    let t = Instant::now();
    let mut seen = Vec::new();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    while t.elapsed() < Duration::from_secs(5) && !seen.windows(11).any(|w| w == b"New - Track") {
        let mut chunk = [0u8; 4096];
        let n = s.read(&mut chunk).unwrap();
        seen.extend_from_slice(&chunk[..n]);
    }
    assert!(seen.windows(11).any(|w| w == b"New - Track"), "chained Ogg stream carries the title");
    wait_for(&b, "now playing", |s| s.now_playing.as_deref() == Some("New - Track"));
    b.stop();
}
