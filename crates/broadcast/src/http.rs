//! The small part of HTTP/1.x a source client needs: request heads, bounded reading of a
//! response head, Basic credentials and query escaping.
//!
//! * Request and response heads: RFC 9112 §2–§4 (start line, CRLF-terminated fields, an empty
//!   line ends the head) and RFC 9110 §15 (status codes; 1xx interim responses, §15.2).
//! * Basic authentication: RFC 7617 (`user:password` in base64, RFC 4648 §4).
//! * Query escaping: RFC 3986 §2.1 (percent-encoding of UTF-8 bytes) and §2.3 (unreserved
//!   characters left as they are).
//!
//! A response comes from a server we do not control: its head is read up to [`MAX_HEAD`] bytes,
//! and the reason phrase is reduced to printable text before it is shown to anyone.

/// Longest response head read before giving up.
pub const MAX_HEAD: usize = 16 * 1024;

/// Base64 (RFC 4648 §4, with padding).
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                let idx = ((n >> (18 - 6 * i)) & 63) as usize;
                out.push(char::from(ALPHABET.get(idx).copied().unwrap_or(b'A')));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The `Authorization` value for Basic credentials (RFC 7617 §2).
pub fn basic_auth(user: &str, password: &str) -> String {
    format!("Basic {}", base64(format!("{user}:{password}").as_bytes()))
}

/// Percent-encodes everything but RFC 3986 unreserved characters.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Text from a header setting made safe for a field value: control characters become spaces
/// (validation refuses them before connecting; this is the second line of defence).
pub fn field_value(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// A parsed response head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The reason phrase, printable characters only, at most 120 of them.
    pub reason: String,
}

/// Where the end of a response head is in `buf`, if it is complete (after the empty line).
pub fn head_end(buf: &[u8]) -> Option<usize> {
    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some(i + 4);
    }
    // Some servers end lines with a bare LF.
    buf.windows(2).position(|w| w == b"\n\n").map(|i| i + 2)
}

/// Parses the status line of a response head (`HTTP/1.x 200 OK`). `None` when the bytes are
/// not an HTTP response.
pub fn parse_status(head: &[u8]) -> Option<Response> {
    let line_end = head.iter().position(|&b| b == b'\n').unwrap_or(head.len());
    let line = head.get(..line_end)?;
    let line = std::str::from_utf8(line).ok()?.trim_end_matches('\r');
    let mut parts = line.splitn(3, ' ');
    let version = parts.next()?;
    if !version.starts_with("HTTP/") && !version.starts_with("ICY") {
        return None;
    }
    let code = parts.next()?;
    if code.len() != 3 {
        return None;
    }
    let status: u16 = code.parse().ok()?;
    let reason: String = parts
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>()
        .trim()
        .to_string();
    Some(Response { status, reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        // RFC 4648 §10.
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn percent_encoding_leaves_no_separator_or_space() {
        let e = percent_encode("AC/DC – Back & Forth?=100%+#");
        assert!(e.chars().all(|c| c.is_ascii_alphanumeric() || "-._~%".contains(c)));
        assert!(e.starts_with("AC%2FDC%20"));
    }

    #[test]
    fn garbage_is_not_a_response() {
        assert_eq!(parse_status(b"HTTP/1.1 100 Continue\r\n\r\n").map(|r| r.status), Some(100));
        assert_eq!(parse_status(b"HTTP/1.0 401 Authentication Required\r\n").map(|r| r.status), Some(401));
        for junk in
            [&b"\x00\xff\xfe garbage"[..], b"HTTP/1.1 9999 x", b"HTTP/1.1", b"", b"SSH-2.0-OpenSSH\r\n"]
        {
            assert_eq!(parse_status(junk), None);
        }
        let r = parse_status(b"HTTP/1.1 403 Mount\x07point in use\x1b[31m\r\n").unwrap();
        assert!(!r.reason.contains(|c: char| c.is_control()));
    }
}
