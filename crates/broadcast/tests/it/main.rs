//! Integration tests of the broadcaster against an in-process fake Icecast server on localhost.
//!
//! Timings are generous on purpose: a refused connection can take about two seconds on Windows.

mod decode;
mod server;

use djcraft_broadcast::{BroadcastConfig, BroadcastState, BroadcastStatus, Broadcaster, Codec, Timing};
use server::{FakeServer, Reply};
use std::time::{Duration, Instant};

const USER: &str = "source";
const PASSWORD: &str = "s3cret:pa ss";
const TONE: f32 = 440.0;

fn fast() -> Timing {
    Timing {
        connect_timeout: Duration::from_secs(3),
        response_timeout: Duration::from_millis(800),
        stall_timeout: Duration::from_secs(3),
        backoff_min: Duration::from_millis(100),
        backoff_max: Duration::from_millis(400),
        buffer_secs: 10.0,
    }
}

fn config(port: u16, codec: Codec) -> BroadcastConfig {
    BroadcastConfig {
        host: "127.0.0.1".into(),
        port,
        mount: "/live".into(),
        user: USER.into(),
        password: PASSWORD.into(),
        name: "Test stream".into(),
        codec,
        bitrate: codec.default_bitrate(),
        ..Default::default()
    }
}

/// Polls `f` until it holds or `secs` pass.
fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// The engine side of the tap: a ring and a sine generator.
struct Feed {
    tx: rtrb::Producer<f32>,
    rate: u32,
    at: u64,
}

impl Feed {
    fn new(rate: u32) -> (Feed, rtrb::Consumer<f32>) {
        let (tx, rx) = rtrb::RingBuffer::new(1 << 19);
        (Feed { tx, rate, at: 0 }, rx)
    }

    /// Pushes `secs` of a 440 Hz tone at once (whole frames, as far as the ring has room).
    fn push(&mut self, secs: f32) {
        let frames = (self.rate as f32 * secs) as u64;
        for _ in 0..frames {
            if self.tx.slots() < 2 {
                break;
            }
            let t = self.at as f32 / self.rate as f32;
            let v = (t * TONE * std::f32::consts::TAU).sin() * 0.5;
            let _ = self.tx.push(v);
            let _ = self.tx.push(v);
            self.at += 1;
        }
    }

    /// Waits until the broadcaster has taken everything pushed.
    fn drained(&self) -> bool {
        wait_until(10, || self.tx.slots() == self.tx.buffer().capacity())
    }
}

fn live(b: &Broadcaster) -> bool {
    wait_until(10, || b.status().state == BroadcastState::Live)
}

/// Checks a decoded channel is the test tone: about as loud, and the tone, not noise.
fn assert_tone(left: &[f32], rate: u32, what: &str) {
    assert!(left.len() > rate as usize / 2, "{what}: only {} samples", left.len());
    // Skip the codec's start-up.
    let mid = &left[left.len() / 4..left.len() * 3 / 4];
    let level = decode::rms(mid);
    let input = 0.5 / 2f32.sqrt();
    assert!((level - input).abs() < input * 0.2, "{what}: level {level} vs {input}");
    let tone = decode::power_at(mid, rate, TONE);
    let off = decode::power_at(mid, rate, TONE * 2.37);
    assert!(tone > off * 1000.0, "{what}: tone {tone} vs elsewhere {off}");
}

/// Streams `secs` of tone with `codec` at `rate` and returns what the server recorded.
fn stream_tone(codec: Codec, rate: u32, secs: f32) -> (Vec<u8>, BroadcastStatus) {
    let server = FakeServer::start(USER, PASSWORD, true, vec![]);
    let (mut feed, tap) = Feed::new(rate);
    let b = Broadcaster::start_with(config(server.port, codec), rate, tap, fast()).map_err(|e| e.0).unwrap();
    assert!(live(&b), "{:?}", b.status());
    feed.push(secs);
    assert!(feed.drained());
    let status = b.status();
    assert!(b.stop().is_some(), "the tap comes back");
    assert!(wait_until(10, || server.conns().first().is_some_and(|c| c.closed)));
    let conn = server.conns().remove(0);
    assert!(conn.authorized);
    assert_eq!(conn.method, "PUT");
    assert_eq!(conn.target, "/live");
    assert_eq!(conn.header("Content-Type"), Some(codec.content_type()));
    assert_eq!(conn.header("Ice-Name"), Some("Test stream"));
    (conn.body, status)
}

#[test]
fn ogg_vorbis_stream_decodes_back_to_the_input() {
    let (body, status) = stream_tone(Codec::Vorbis, 48_000, 2.0);
    assert_eq!(status.method, Some("PUT"));
    let chains = decode::ogg_chains(&body);
    assert_eq!(chains.len(), 1);
    let c = &chains[0];
    assert_eq!(c.sample_rate, 48_000);
    // All of the input, no more (the last granule trims the padding).
    assert!(c.left.len() as f32 > 48_000.0 * 1.9 && c.left.len() <= 96_000, "{}", c.left.len());
    assert_tone(&c.left, c.sample_rate, "Vorbis");
}

#[test]
fn ogg_opus_stream_from_44k1_decodes_back_to_the_input() {
    let (body, _) = stream_tone(Codec::Opus, 44_100, 2.0);
    let chains = decode::ogg_chains(&body);
    assert_eq!(chains.len(), 1);
    let c = &chains[0];
    // Resampled to Opus's 48 kHz; a resampler block may still be pending at the end.
    assert!(c.left.len() as f32 > 48_000.0 * 1.8 && c.left.len() <= 96_000, "{}", c.left.len());
    assert_tone(&c.left, 48_000, "Opus");
}

#[test]
fn mp3_stream_decodes_back_to_the_input() {
    let (body, _) = stream_tone(Codec::Mp3, 48_000, 2.0);
    let (left, rate) = decode::mp3(&body);
    assert_eq!(rate, 48_000);
    assert!(left.len() as f32 > 48_000.0 * 1.9, "{}", left.len());
    assert_tone(&left, rate, "MP3");
}

#[test]
fn a_new_title_starts_a_new_ogg_chain_carrying_it() {
    let server = FakeServer::start(USER, PASSWORD, true, vec![]);
    let (mut feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(server.port, Codec::Vorbis), 48_000, tap, fast())
        .map_err(|e| e.0)
        .unwrap();
    let first = "Ünïcode Artist - Song = \"quoted\" & more";
    b.set_now_playing(first);
    assert!(live(&b));
    feed.push(1.0);
    assert!(feed.drained());
    b.set_now_playing("Second - Track");
    assert!(wait_until(10, || b.status().now_playing.as_deref() == Some("Second - Track")));
    feed.push(1.0);
    assert!(feed.drained());
    assert!(b.stop().is_some());
    assert!(wait_until(10, || server.conns().first().is_some_and(|c| c.closed)));
    let chains = decode::ogg_chains(&server.conns()[0].body);
    assert_eq!(chains.len(), 2);
    assert_eq!(chains[0].title.as_deref(), Some(first));
    assert_eq!(chains[1].title.as_deref(), Some("Second - Track"));
    assert_ne!(chains[0].serial, chains[1].serial);
    let total: usize = chains.iter().map(|c| c.left.len()).sum();
    assert!(total as f32 > 48_000.0 * 1.9, "{total}");
}

#[test]
fn mp3_titles_go_through_the_metadata_request_escaped() {
    let server = FakeServer::start(USER, PASSWORD, true, vec![]);
    let (mut feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(server.port, Codec::Mp3), 48_000, tap, fast())
        .map_err(|e| e.0)
        .unwrap();
    assert!(live(&b));
    let title = "AC/DC & Friends - 100% Fun? mode=kill #1 Ü";
    b.set_now_playing(title);
    feed.push(0.5);
    assert!(wait_until(10, || !server.metadata().is_empty()), "{:?}", b.status());
    let query = server.metadata().remove(0);
    let params: Vec<(String, String)> = query
        .split('&')
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap();
            (k.to_string(), percent_decode(v))
        })
        .collect();
    let keys: Vec<&str> = params.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["mount", "mode", "song", "charset"]);
    assert_eq!(params[0].1, "/live");
    assert_eq!(params[2].1, title);
    assert!(wait_until(5, || b.status().metadata_error.is_none()));
    assert!(b.stop().is_some());
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[test]
fn servers_without_put_get_the_source_method() {
    let server = FakeServer::start(USER, PASSWORD, false, vec![]);
    let (mut feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(server.port, Codec::Vorbis), 48_000, tap, fast())
        .map_err(|e| e.0)
        .unwrap();
    assert!(live(&b), "{:?}", b.status());
    assert_eq!(b.status().method, Some("SOURCE"));
    feed.push(0.5);
    assert!(feed.drained());
    assert!(b.stop().is_some());
    assert!(wait_until(10, || server.conns().iter().any(|c| c.method == "SOURCE" && c.closed)));
    let conn = server.conns().into_iter().find(|c| c.method == "SOURCE").unwrap();
    assert_eq!(decode::ogg_chains(&conn.body).len(), 1);
}

#[test]
fn wrong_password_stops_without_retrying() {
    let server = FakeServer::start(USER, "other", true, vec![]);
    let (_feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(server.port, Codec::Vorbis), 48_000, tap, fast())
        .map_err(|e| e.0)
        .unwrap();
    assert!(wait_until(10, || b.status().state == BroadcastState::Error), "{:?}", b.status());
    let s = b.status();
    assert!(s.last_error.as_deref().is_some_and(|e| e.contains("password")), "{s:?}");
    // Several backoff periods later, still one attempt.
    std::thread::sleep(fast().backoff_max * 3);
    assert_eq!(server.conns().len(), 1);
    assert!(!s.message.contains(PASSWORD) && !s.last_error.unwrap_or_default().contains(PASSWORD));
    assert!(b.stop().is_some());
}

#[test]
fn a_dropped_connection_reconnects_with_a_fresh_stream() {
    let server = FakeServer::start(USER, PASSWORD, true, vec![Reply::DropAfter(6000)]);
    let (mut feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(server.port, Codec::Vorbis), 48_000, tap, fast())
        .map_err(|e| e.0)
        .unwrap();
    assert!(live(&b));
    // Keep audio coming until the server has hung up and the stream is back.
    let back = wait_until(20, || {
        feed.push(0.05);
        let s = b.status();
        s.reconnects >= 1 && s.state == BroadcastState::Live && server.conns().len() >= 2
    });
    assert!(back, "{:?}", b.status());
    assert!(b.status().last_error.is_some());
    feed.push(0.5);
    assert!(feed.drained());
    assert!(b.stop().is_some());
    assert!(wait_until(10, || server.conns().get(1).is_some_and(|c| c.closed)));
    let second = &server.conns()[1].body;
    // A self-contained stream: it opens with a beginning-of-stream page and decodes.
    assert!(second.starts_with(b"OggS") && second[5] & 2 != 0);
    assert_eq!(decode::ogg_chains(second).len(), 1);
}

#[test]
fn a_busy_mount_keeps_retrying() {
    let server = FakeServer::start(USER, PASSWORD, true, vec![Reply::MountInUse; 100]);
    let (_feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(server.port, Codec::Vorbis), 48_000, tap, fast())
        .map_err(|e| e.0)
        .unwrap();
    assert!(wait_until(15, || server.conns().len() >= 3), "{:?}", b.status());
    let s = b.status();
    assert_ne!(s.state, BroadcastState::Error);
    assert!(s.reconnects >= 2);
    assert!(s.last_error.is_some_and(|e| e.contains("403")));
    assert!(b.stop().is_some());
}

#[test]
fn garbage_silence_and_endless_replies_are_survived() {
    for reply in [Reply::Garbage, Reply::Silent, Reply::Endless] {
        let server = FakeServer::start(USER, PASSWORD, true, vec![reply.clone(); 100]);
        let (_feed, tap) = Feed::new(48_000);
        let b = Broadcaster::start_with(config(server.port, Codec::Vorbis), 48_000, tap, fast())
            .map_err(|e| e.0)
            .unwrap();
        assert!(
            wait_until(15, || b.status().last_error.is_some() && server.conns().len() >= 2),
            "{reply:?}: {:?}",
            b.status()
        );
        let s = b.status();
        assert_ne!(s.state, BroadcastState::Live, "{reply:?}");
        assert_ne!(s.state, BroadcastState::Error, "{reply:?} is worth retrying");
        assert!(b.stop().is_some(), "{reply:?}");
    }
}

#[test]
fn an_unreachable_server_is_retried_and_stop_returns_the_tap() {
    // A port nobody listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (_feed, tap) = Feed::new(48_000);
    let b = Broadcaster::start_with(config(port, Codec::Mp3), 48_000, tap, fast()).map_err(|e| e.0).unwrap();
    assert!(wait_until(20, || b.status().last_error.is_some()), "{:?}", b.status());
    assert_eq!(b.status().state, BroadcastState::Reconnecting);
    assert!(b.stop().is_some());
}

#[test]
fn tls_to_a_plain_server_fails_cleanly() {
    let server = FakeServer::start(USER, PASSWORD, true, vec![]);
    let (_feed, tap) = Feed::new(48_000);
    let cfg = BroadcastConfig { tls: true, ..config(server.port, Codec::Vorbis) };
    let b = Broadcaster::start_with(cfg, 48_000, tap, fast()).map_err(|e| e.0).unwrap();
    assert!(wait_until(15, || b.status().last_error.is_some()), "{:?}", b.status());
    assert_ne!(b.status().state, BroadcastState::Live);
    assert!(b.stop().is_some());
}

#[test]
fn invalid_settings_are_refused_and_the_tap_returned() {
    let (_feed, tap) = Feed::new(48_000);
    let cfg = BroadcastConfig { password: String::new(), ..config(8000, Codec::Vorbis) };
    let (msg, _tap) = Broadcaster::start(cfg, 48_000, tap).err().unwrap();
    assert!(msg.contains("password"));
}
