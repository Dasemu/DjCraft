//! The Icecast source-client handshake and the server's metadata request.
//!
//! From the Icecast 2 documentation for source clients and its admin interface:
//!
//! * Icecast 2.4 and newer take a stream as an HTTP `PUT` to the mount point with Basic
//!   credentials, the stream's `Content-Type` and `Expect: 100-continue`; the server answers
//!   `100 Continue` (or `200 OK`) and the request body is the stream, sent until the source
//!   disconnects. Older servers take the same request with the method `SOURCE` and answer
//!   `200 OK`. A server that does not know `PUT` answers 400, 405 or 501, or closes the
//!   connection; the client then tries `SOURCE` (and keeps using it for that server).
//! * `ice-public`, `ice-name`, `ice-description`, `ice-genre`, `ice-url` and `ice-audio-info`
//!   (`channels=…;samplerate=…;bitrate=…`) describe the stream to the server and directories.
//! * `GET /admin/metadata?mount=…&mode=updinfo&song=…` with the source credentials sets the
//!   title of a non-Ogg mount (for Ogg the title comes from the stream's comment header).
//! * Answers: 401 wrong credentials; 403 the mount is in use, the format is not accepted, or the
//!   server has too many sources.
//!
//! HTTP framing is RFC 9112; see [`crate::http`].

use crate::config::BroadcastConfig;
use crate::http::{self, Response};
use crate::transport::{Transport, IO_SLICE};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Which request opened the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// HTTP `PUT` (Icecast 2.4+).
    Put,
    /// The legacy `SOURCE` method.
    Source,
}

impl Method {
    /// The request method's name.
    pub fn name(self) -> &'static str {
        match self {
            Method::Put => "PUT",
            Method::Source => "SOURCE",
        }
    }
}

/// Why a connection attempt failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectError {
    /// Retrying will not help (wrong credentials): stop and tell the user.
    pub fatal: bool,
    /// The server did not understand the request method (try the other one).
    pub method_refused: bool,
    /// A sentence for the user.
    pub message: String,
}

impl ConnectError {
    fn retry(message: impl Into<String>) -> Self {
        ConnectError { fatal: false, method_refused: false, message: message.into() }
    }
}

/// The settings a connection needs besides the [`BroadcastConfig`].
#[derive(Clone, Copy, Debug)]
pub struct StreamInfo {
    pub content_type: &'static str,
    pub sample_rate: u32,
    pub kbps: u32,
}

/// The `Host` field value (RFC 9110 §7.2).
fn host_field(cfg: &BroadcastConfig) -> String {
    let host = cfg.host_name();
    let host =
        if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    format!("{host}:{}", cfg.port)
}

fn user_agent() -> String {
    format!("DjCraft/{}", env!("CARGO_PKG_VERSION"))
}

/// The request head that opens a stream.
pub fn source_request(cfg: &BroadcastConfig, info: &StreamInfo, method: Method) -> String {
    let mut head = match method {
        Method::Put => format!("PUT {} HTTP/1.1\r\n", cfg.mount_path()),
        Method::Source => format!("SOURCE {} HTTP/1.0\r\n", cfg.mount_path()),
    };
    let mut field = |name: &str, value: &str| {
        let value = http::field_value(value);
        if !value.is_empty() {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    };
    field("Host", &host_field(cfg));
    field("Authorization", &http::basic_auth(&http::field_value(&cfg.user), &cfg.password));
    field("User-Agent", &user_agent());
    field("Content-Type", info.content_type);
    field("Ice-Public", if cfg.public { "1" } else { "0" });
    field("Ice-Name", &cfg.name);
    field("Ice-Description", &cfg.description);
    field("Ice-Genre", &cfg.genre);
    field("Ice-URL", &cfg.url);
    field("Ice-Audio-Info", &format!("channels=2;samplerate={};bitrate={}", info.sample_rate, info.kbps));
    if method == Method::Put {
        field("Expect", "100-continue");
    }
    head.push_str("\r\n");
    head
}

/// Reads a response head within `timeout`, giving up early when `stop` is set.
fn read_response(
    t: &mut Transport,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<Option<Response>, String> {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if let Some(end) = http::head_end(&buf) {
            let head = buf.get(..end).unwrap_or_default();
            let r = http::parse_status(head);
            // An interim response other than 100 is skipped (RFC 9110 §15.2).
            if let Some(r) = &r {
                if (101..200).contains(&r.status) {
                    buf.drain(..end);
                    continue;
                }
            }
            return Ok(r);
        }
        if buf.len() > http::MAX_HEAD {
            // Bytes that never become a head.
            return Ok(http::parse_status(&buf));
        }
        if start.elapsed() > timeout {
            return Err("the server did not answer in time".into());
        }
        match t.read_some(&mut chunk) {
            Ok(n) => buf.extend_from_slice(chunk.get(..n).unwrap_or_default()),
            Err(e) if buf.is_empty() => return Err(format!("the server closed the connection ({e})")),
            // Closed after a partial head: judge what came.
            Err(_) => return Ok(http::parse_status(&buf)),
        }
    }
}

/// Connects and opens the stream on the mount. Returns the connection, ready for the stream's
/// bytes.
pub fn open(
    cfg: &BroadcastConfig,
    info: &StreamInfo,
    method: Method,
    connect_timeout: Duration,
    response_timeout: Duration,
    stop: &AtomicBool,
) -> Result<Transport, ConnectError> {
    let mut t = Transport::connect(cfg.host_name(), cfg.port, cfg.tls, connect_timeout)
        .map_err(ConnectError::retry)?;
    let attempts = (response_timeout.as_millis() / IO_SLICE.as_millis().max(1)) as u32;
    t.write_all(source_request(cfg, info, method).as_bytes(), attempts)
        .map_err(|e| ConnectError::retry(format!("could not send the request: {e}")))?;
    let response = match read_response(&mut t, response_timeout, stop) {
        Ok(r) => r,
        // A server that drops a PUT without a word may be one that does not know it.
        Err(e) if method == Method::Put && e.starts_with("the server closed") => {
            return Err(ConnectError { fatal: false, method_refused: true, message: e });
        }
        Err(e) => return Err(ConnectError::retry(e)),
    };
    let Some(r) = response else {
        return Err(ConnectError::retry(
            "the server's reply is not HTTP (is this an Icecast server and port?)",
        ));
    };
    let detail =
        if r.reason.is_empty() { r.status.to_string() } else { format!("{} {}", r.status, r.reason) };
    match r.status {
        100 | 200..=299 => Ok(t),
        401 => Err(ConnectError {
            fatal: true,
            method_refused: false,
            message: format!("the server refused the user name or password ({detail})"),
        }),
        400 | 405 | 501 if method == Method::Put => Err(ConnectError {
            fatal: false,
            method_refused: true,
            message: format!("the server does not accept PUT ({detail})"),
        }),
        403 => Err(ConnectError::retry(format!(
            "the server refused the stream ({detail}); the mount point may be in use or the format not accepted"
        ))),
        404 => Err(ConnectError::retry(format!("no such mount point on the server ({detail})"))),
        _ => Err(ConnectError::retry(format!("the server answered {detail}"))),
    }
}

/// The admin request that sets a mount's title.
pub fn metadata_request(cfg: &BroadcastConfig, song: &str) -> String {
    format!(
        "GET /admin/metadata?mount={}&mode=updinfo&song={}&charset=UTF-8 HTTP/1.0\r\nHost: {}\r\nAuthorization: {}\r\nUser-Agent: {}\r\n\r\n",
        http::percent_encode(&cfg.mount_path()),
        http::percent_encode(song),
        http::field_value(&host_field(cfg)),
        http::basic_auth(&http::field_value(&cfg.user), &cfg.password),
        user_agent(),
    )
}

/// Sends a title to the server's metadata request, on a connection of its own.
pub fn send_metadata(cfg: &BroadcastConfig, song: &str, timeout: Duration) -> Result<(), String> {
    let stop = AtomicBool::new(false);
    let mut t = Transport::connect(cfg.host_name(), cfg.port, cfg.tls, timeout)?;
    let attempts = (timeout.as_millis() / IO_SLICE.as_millis().max(1)) as u32;
    t.write_all(metadata_request(cfg, song).as_bytes(), attempts).map_err(|e| format!("metadata: {e}"))?;
    let r = read_response(&mut t, timeout, &stop).map_err(|e| format!("metadata: {e}"))?;
    t.close();
    match r {
        Some(r) if (200..300).contains(&r.status) => Ok(()),
        Some(r) => Err(format!("the server refused the title update ({} {})", r.status, r.reason)),
        None => Err("the server's reply to the title update is not HTTP".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> BroadcastConfig {
        BroadcastConfig { password: "pw".into(), ..Default::default() }
    }

    const INFO: StreamInfo = StreamInfo { content_type: "audio/mpeg", sample_rate: 44_100, kbps: 128 };

    #[test]
    fn the_request_head_is_one_field_per_line_and_ends_once() {
        let c = BroadcastConfig { name: "Late\r\nX-Evil: yes".into(), ..cfg() };
        let head = source_request(&c, &INFO, Method::Put);
        assert!(head.starts_with("PUT /live HTTP/1.1\r\n"));
        assert!(head.ends_with("\r\n\r\n"));
        assert_eq!(head.matches("\r\n\r\n").count(), 1);
        assert!(!head.lines().any(|l| l.starts_with("X-Evil")));
        assert!(head.contains("Expect: 100-continue"));
        assert!(!source_request(&c, &INFO, Method::Source).contains("Expect"));
    }

    #[test]
    fn titles_cannot_add_query_parameters() {
        let req = metadata_request(&cfg(), "Tom & Jerry - 100% Fun?mode=kill");
        let line = req.lines().next().unwrap();
        assert_eq!(line.matches('&').count(), 3, "{line}");
        assert_eq!(line.matches('?').count(), 1, "{line}");
        assert_eq!(line.split(' ').count(), 3, "{line}");
    }
}
