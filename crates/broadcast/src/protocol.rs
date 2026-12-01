//! Source-client protocols (Icecast 2 `PUT` / legacy `SOURCE`, Shoutcast v1 "ICY")
//! and the out-of-band metadata requests. Blocking `std::net` only.
//!
//! Everything the server sends is treated as untrusted: reads are bounded and
//! nothing here panics on malformed input.

use crate::config::{BroadcastConfig, ServerType};
use crate::text::{base64, header_value, percent_encode};
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Most bytes we read from a server response head (status line + headers + a bit of body).
const MAX_RESPONSE: usize = 16 * 1024;

/// Why a connection attempt or a session failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BroadcastError {
    /// Settings are incomplete or invalid (not retried).
    Config(String),
    /// Host name could not be resolved.
    Resolve(String),
    /// Nothing listens on that host/port.
    ConnectionRefused,
    /// Connect or handshake timed out.
    Timeout,
    /// Wrong user/password (not retried).
    AuthFailed,
    /// Another source is already streaming to this mount point.
    MountInUse,
    /// The server answered with an error status.
    Rejected(u16, String),
    /// The server spoke something we do not understand.
    Protocol(String),
    /// Socket error.
    Io(String),
    /// The encoder failed (not retried).
    Encoder(String),
}

impl BroadcastError {
    /// Whether retrying cannot help (wrong password, bad settings, encoder failure).
    pub fn is_fatal(&self) -> bool {
        matches!(self, BroadcastError::Config(_) | BroadcastError::AuthFailed | BroadcastError::Encoder(_))
    }

    fn from_io(e: &std::io::Error) -> Self {
        match e.kind() {
            ErrorKind::ConnectionRefused => BroadcastError::ConnectionRefused,
            ErrorKind::TimedOut | ErrorKind::WouldBlock => BroadcastError::Timeout,
            _ => BroadcastError::Io(e.to_string()),
        }
    }
}

impl fmt::Display for BroadcastError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BroadcastError::Config(m) => write!(f, "settings: {m}"),
            BroadcastError::Resolve(m) => write!(f, "cannot resolve host: {m}"),
            BroadcastError::ConnectionRefused => write!(f, "connection refused (is the server running?)"),
            BroadcastError::Timeout => write!(f, "connection timed out"),
            BroadcastError::AuthFailed => write!(f, "authentication failed (check user/password)"),
            BroadcastError::MountInUse => write!(f, "mount point already in use by another source"),
            BroadcastError::Rejected(code, why) => write!(f, "server rejected the stream: {code} {why}"),
            BroadcastError::Protocol(m) => write!(f, "protocol error: {m}"),
            BroadcastError::Io(m) => write!(f, "network error: {m}"),
            BroadcastError::Encoder(m) => write!(f, "encoder error: {m}"),
        }
    }
}

impl std::error::Error for BroadcastError {}

/// Stream parameters announced to the server.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamInfo {
    pub content_type: &'static str,
    pub sample_rate: u32,
    pub kbps: u32,
}

/// "Artist - Title", or whichever of the two is non-empty.
pub fn format_song(artist: &str, title: &str) -> String {
    let (a, t) = (artist.trim(), title.trim());
    match (a.is_empty(), t.is_empty()) {
        (false, false) => format!("{a} - {t}"),
        (true, false) => t.to_string(),
        (false, true) => a.to_string(),
        (true, true) => String::new(),
    }
}

fn user_agent() -> String {
    format!("DjCraft/{}", env!("CARGO_PKG_VERSION"))
}

fn basic_auth(cfg: &BroadcastConfig) -> String {
    let user = if cfg.user.trim().is_empty() { "source" } else { cfg.user.trim() };
    base64(format!("{user}:{}", cfg.password).as_bytes())
}

fn host_header(cfg: &BroadcastConfig, port: u16) -> String {
    format!("{}:{port}", header_value(cfg.host.trim()))
}

/// Open a TCP connection with a timeout, trying every resolved address.
pub(crate) fn connect_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, BroadcastError> {
    let addrs: Vec<_> = (host.trim(), port)
        .to_socket_addrs()
        .map_err(|e| BroadcastError::Resolve(format!("{host}: {e}")))?
        .collect();
    let mut last = BroadcastError::Resolve(format!("{host}: no address"));
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                s.set_read_timeout(Some(timeout)).map_err(|e| BroadcastError::from_io(&e))?;
                s.set_write_timeout(Some(timeout)).map_err(|e| BroadcastError::from_io(&e))?;
                return Ok(s);
            }
            Err(e) => last = BroadcastError::from_io(&e),
        }
    }
    Err(last)
}

/// Read until the end of a response head (`\r\n\r\n`), EOF, the size cap or `deadline`.
/// After the head, whatever body bytes already arrived are included (error pages).
fn read_head(stream: &mut TcpStream, deadline: Instant) -> Result<String, BroadcastError> {
    let mut data: Vec<u8> = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        if data.windows(4).any(|w| w == b"\r\n\r\n") || data.len() >= MAX_RESPONSE {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            if data.is_empty() {
                return Err(BroadcastError::Timeout);
            }
            break;
        }
        stream.set_read_timeout(Some(left)).map_err(|e| BroadcastError::from_io(&e))?;
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(buf.get(..n).unwrap_or_default()),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if data.is_empty() {
                    return Err(BroadcastError::Timeout);
                }
                break;
            }
            Err(e) => {
                if data.is_empty() {
                    return Err(BroadcastError::from_io(&e));
                }
                break;
            }
        }
    }
    data.truncate(MAX_RESPONSE);
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// Parse `HTTP/1.x 200 OK` (or `ICY 200 OK`). Returns the code and reason phrase.
fn parse_status(head: &str) -> Option<(u16, String)> {
    let line = head.lines().next()?;
    let mut parts = line.splitn(3, ' ');
    let proto = parts.next()?;
    if !(proto.starts_with("HTTP/") || proto == "ICY") {
        return None;
    }
    let code = parts.next()?.trim().parse::<u16>().ok()?;
    Some((code, parts.next().unwrap_or("").trim().to_string()))
}

fn classify(code: u16, reason: &str, head: &str) -> BroadcastError {
    let lower = head.to_ascii_lowercase();
    match code {
        401 => BroadcastError::AuthFailed,
        409 => BroadcastError::MountInUse,
        403 if lower.contains("in use") => BroadcastError::MountInUse,
        _ => BroadcastError::Rejected(code, reason.chars().take(120).collect()),
    }
}

/// Build the Icecast source request (`PUT` or legacy `SOURCE`).
pub(crate) fn icecast_request(cfg: &BroadcastConfig, info: StreamInfo, method_put: bool) -> String {
    let mut r = String::new();
    if method_put {
        r.push_str(&format!("PUT {} HTTP/1.1\r\n", header_value(&cfg.mount_path())));
    } else {
        r.push_str(&format!("SOURCE {} HTTP/1.0\r\n", header_value(&cfg.mount_path())));
    }
    r.push_str(&format!("Host: {}\r\n", host_header(cfg, cfg.port)));
    r.push_str(&format!("Authorization: Basic {}\r\n", basic_auth(cfg)));
    r.push_str(&format!("User-Agent: {}\r\n", user_agent()));
    r.push_str(&format!("Content-Type: {}\r\n", info.content_type));
    r.push_str(&format!("Ice-Name: {}\r\n", header_value(&cfg.name)));
    r.push_str(&format!("Ice-Description: {}\r\n", header_value(&cfg.description)));
    r.push_str(&format!("Ice-Genre: {}\r\n", header_value(&cfg.genre)));
    if !cfg.url.trim().is_empty() {
        r.push_str(&format!("Ice-Url: {}\r\n", header_value(cfg.url.trim())));
    }
    r.push_str(&format!("Ice-Public: {}\r\n", u8::from(cfg.public)));
    r.push_str(&format!(
        "Ice-Audio-Info: ice-samplerate={};ice-bitrate={};ice-channels=2\r\n",
        info.sample_rate, info.kbps
    ));
    if method_put {
        r.push_str("Expect: 100-continue\r\n");
    }
    r.push_str("\r\n");
    r
}

fn icecast_attempt(
    cfg: &BroadcastConfig,
    info: StreamInfo,
    timeout: Duration,
    put: bool,
) -> Result<TcpStream, BroadcastError> {
    let mut s = connect_tcp(&cfg.host, cfg.port, timeout)?;
    s.write_all(icecast_request(cfg, info, put).as_bytes()).map_err(|e| BroadcastError::from_io(&e))?;
    let head = read_head(&mut s, Instant::now() + timeout)?;
    match parse_status(&head) {
        Some((100, _)) | Some((200, _)) => Ok(s),
        Some((code, reason)) => Err(classify(code, &reason, &head)),
        None if head.is_empty() => Err(BroadcastError::Protocol("server closed the connection".into())),
        None => Err(BroadcastError::Protocol(format!(
            "unexpected reply: {}",
            head.lines().next().unwrap_or("").chars().take(80).collect::<String>()
        ))),
    }
}

/// Shoutcast v1 source handshake (password line, then `icy-*` headers).
pub(crate) fn shoutcast_headers(cfg: &BroadcastConfig, info: StreamInfo) -> String {
    let mut r = String::new();
    r.push_str(&format!("icy-name:{}\r\n", header_value(&cfg.name)));
    r.push_str(&format!("icy-genre:{}\r\n", header_value(&cfg.genre)));
    r.push_str(&format!("icy-url:{}\r\n", header_value(cfg.url.trim())));
    r.push_str(&format!("icy-pub:{}\r\n", u8::from(cfg.public)));
    r.push_str(&format!("icy-br:{}\r\n", info.kbps));
    r.push_str(&format!("content-type:{}\r\n", info.content_type));
    r.push_str("\r\n");
    r
}

fn shoutcast_connect(
    cfg: &BroadcastConfig,
    info: StreamInfo,
    timeout: Duration,
) -> Result<TcpStream, BroadcastError> {
    let mut s = connect_tcp(&cfg.host, cfg.source_port(), timeout)?;
    s.write_all(format!("{}\r\n", header_value(&cfg.password)).as_bytes())
        .map_err(|e| BroadcastError::from_io(&e))?;
    let head = read_head(&mut s, Instant::now() + timeout)?;
    let first = head.lines().next().unwrap_or("").trim();
    if first.starts_with("OK") {
        s.write_all(shoutcast_headers(cfg, info).as_bytes()).map_err(|e| BroadcastError::from_io(&e))?;
        Ok(s)
    } else if first.to_ascii_lowercase().contains("password") {
        Err(BroadcastError::AuthFailed)
    } else if first.is_empty() {
        Err(BroadcastError::Protocol("server closed the connection".into()))
    } else {
        Err(BroadcastError::Protocol(format!(
            "unexpected reply: {}",
            first.chars().take(80).collect::<String>()
        )))
    }
}

/// Connect and complete the source handshake. The returned stream is ready for audio.
pub(crate) fn open_source(
    cfg: &BroadcastConfig,
    info: StreamInfo,
    timeout: Duration,
) -> Result<TcpStream, BroadcastError> {
    cfg.validate().map_err(BroadcastError::Config)?;
    match cfg.server {
        ServerType::Icecast => match icecast_attempt(cfg, info, timeout, true) {
            Ok(s) => Ok(s),
            // Servers older than Icecast 2.4 do not know PUT: retry with SOURCE.
            Err(BroadcastError::Rejected(code, _)) if matches!(code, 400 | 405 | 501 | 505) => {
                log::info!("broadcast: PUT rejected ({code}), retrying with SOURCE");
                icecast_attempt(cfg, info, timeout, false)
            }
            Err(BroadcastError::Protocol(m)) => {
                log::info!("broadcast: PUT not understood ({m}), retrying with SOURCE");
                icecast_attempt(cfg, info, timeout, false)
            }
            Err(e) => Err(e),
        },
        ServerType::Shoutcast => shoutcast_connect(cfg, info, timeout),
    }
}

/// The HTTP request that updates "now playing" out of band.
pub fn metadata_request(cfg: &BroadcastConfig, song: &str) -> String {
    match cfg.server {
        ServerType::Icecast => format!(
            "GET /admin/metadata?mode=updinfo&mount={}&song={} HTTP/1.0\r\nHost: {}\r\nAuthorization: Basic {}\r\nUser-Agent: {}\r\n\r\n",
            percent_encode(&cfg.mount_path()),
            percent_encode(song),
            host_header(cfg, cfg.port),
            basic_auth(cfg),
            user_agent()
        ),
        // Shoutcast's admin.cgi only answers browser-like user agents.
        ServerType::Shoutcast => format!(
            "GET /admin.cgi?pass={}&mode=updinfo&song={} HTTP/1.0\r\nHost: {}\r\nUser-Agent: {} (Mozilla compatible)\r\n\r\n",
            percent_encode(&cfg.password),
            percent_encode(song),
            host_header(cfg, cfg.port),
            user_agent()
        ),
    }
}

/// Send a "now playing" update. Blocking; call from a helper thread.
pub fn send_metadata(cfg: &BroadcastConfig, song: &str, timeout: Duration) -> Result<(), BroadcastError> {
    let mut s = connect_tcp(&cfg.host, cfg.port, timeout)?;
    s.write_all(metadata_request(cfg, song).as_bytes()).map_err(|e| BroadcastError::from_io(&e))?;
    let head = read_head(&mut s, Instant::now() + timeout)?;
    match parse_status(&head) {
        Some((200, _)) => Ok(()),
        Some((code, reason)) => Err(classify(code, &reason, &head)),
        // Shoutcast v1 sometimes answers with a bare HTML page.
        None if cfg.server == ServerType::Shoutcast && !head.is_empty() => Ok(()),
        None => Err(BroadcastError::Protocol("no HTTP status in metadata reply".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn song_formatting() {
        assert_eq!(format_song("Artist", "Title"), "Artist - Title");
        assert_eq!(format_song("", "Title"), "Title");
        assert_eq!(format_song(" A ", ""), "A");
        assert_eq!(format_song("", " "), "");
    }

    #[test]
    fn status_parsing() {
        assert_eq!(parse_status("HTTP/1.1 100 Continue\r\n\r\n"), Some((100, "Continue".into())));
        assert_eq!(
            parse_status("HTTP/1.0 401 Authentication Required\r\n"),
            Some((401, "Authentication Required".into()))
        );
        assert_eq!(parse_status("ICY 200 OK\r\n"), Some((200, "OK".into())));
        assert_eq!(parse_status("garbage"), None);
        assert_eq!(parse_status(""), None);
        assert_eq!(parse_status("HTTP/1.1 abc"), None);
        assert_eq!(
            classify(403, "Forbidden", "HTTP/1.0 403 Forbidden\r\n\r\nMountpoint in use"),
            BroadcastError::MountInUse
        );
        assert!(matches!(
            classify(403, "Forbidden", "Content-type not supported"),
            BroadcastError::Rejected(403, _)
        ));
    }

    #[test]
    fn icecast_metadata_request_format() {
        let cfg = BroadcastConfig {
            host: "radio.example".into(),
            port: 8000,
            mount: "/live".into(),
            user: "source".into(),
            password: "hackme".into(),
            ..Default::default()
        };
        let req = metadata_request(&cfg, "Björk - Jóga & Co");
        assert!(req.starts_with(
            "GET /admin/metadata?mode=updinfo&mount=%2Flive&song=Bj%C3%B6rk%20-%20J%C3%B3ga%20%26%20Co HTTP/1.0\r\n"
        ));
        assert!(req.contains("Authorization: Basic c291cmNlOmhhY2ttZQ==\r\n"));
        assert!(req.ends_with("\r\n\r\n"));
    }

    #[test]
    fn shoutcast_metadata_request_format() {
        let cfg =
            BroadcastConfig { server: ServerType::Shoutcast, password: "p&ss".into(), ..Default::default() };
        let req = metadata_request(&cfg, "A - B");
        assert!(req.starts_with("GET /admin.cgi?pass=p%26ss&mode=updinfo&song=A%20-%20B HTTP/1.0\r\n"));
        assert!(req.contains("Mozilla"));
    }

    #[test]
    fn request_headers_cannot_be_injected() {
        let cfg =
            BroadcastConfig { name: "x\r\nEvil: 1".into(), password: "pw".into(), ..Default::default() };
        let info = StreamInfo { content_type: "application/ogg", sample_rate: 48_000, kbps: 128 };
        let req = icecast_request(&cfg, info, true);
        assert!(!req.contains("\r\nEvil"));
        assert!(req.contains("Ice-Name: x  Evil: 1\r\n"));
    }
}
