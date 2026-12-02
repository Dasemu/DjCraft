//! Timed lyrics in the LRC text format: `[mm:ss.xx] a line of the song`, one or more timestamps
//! per line, optional `[ar:..]`/`[ti:..]` information tags and an `[offset:±ms]` tag.
//!
//! The reader treats the file as hostile: only the first [`MAX_BYTES`] are read, bytes that are
//! not UTF-8 are replaced, at most [`MAX_LINES`] lines are kept, each at most [`MAX_LINE_CHARS`]
//! long, and a timestamp that is not a plausible time is skipped (the rest of the file still
//! reads). Word-level `<mm:ss.xx>` tags of the enhanced format are removed; a line is timed as a
//! whole.

use serde::Serialize;

/// Most bytes of a lyrics file that are read.
pub const MAX_BYTES: usize = 1 << 20;
/// Most timed lines kept.
pub const MAX_LINES: usize = 10_000;
/// Longest line kept (characters); longer ones are cut.
pub const MAX_LINE_CHARS: usize = 200;
/// Largest minutes value of a timestamp.
const MAX_MINUTES: u32 = 999;

/// Why a lyrics file gave no lyrics.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LyricsError {
    /// No line had a usable timestamp.
    #[error("the file has no lines with a time such as [01:23.45]")]
    NoTimedLines,
}

/// One timed line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LyricLine {
    /// When the line starts, seconds into the track.
    pub time: f64,
    /// The words; empty for a gap between verses.
    pub text: String,
}

/// Timed lyrics, sorted by time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lyrics {
    /// The lines in time order.
    pub lines: Vec<LyricLine>,
    /// The `[ti:]` tag, when there is one.
    pub title: Option<String>,
    /// The `[ar:]` tag, when there is one.
    pub artist: Option<String>,
}

/// The lines around a time: what is sung now and what comes next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LyricsAt<'a> {
    /// Index of the line that started last, when one has started.
    pub index: Option<usize>,
    /// Its words, `None` before the first line and in a gap.
    pub current: Option<&'a str>,
    /// The next line with words.
    pub next: Option<&'a str>,
}

impl Lyrics {
    /// The lines around `secs` into the track (any position, also before the first line, after
    /// the last, backwards after a scratch or a loop jump; not finite gives nothing).
    pub fn at(&self, secs: f64) -> LyricsAt<'_> {
        if !secs.is_finite() {
            return LyricsAt::default();
        }
        let started = self.lines.partition_point(|l| l.time <= secs);
        let index = started.checked_sub(1);
        let current =
            index.and_then(|i| self.lines.get(i)).map(|l| l.text.as_str()).filter(|t| !t.is_empty());
        let next = self
            .lines
            .get(started..)
            .and_then(|rest| rest.iter().find(|l| !l.text.is_empty()))
            .map(|l| l.text.as_str());
        LyricsAt { index, current, next }
    }
}

/// Read LRC text. Never panics; the error is for a file without a single timed line.
pub fn parse(bytes: &[u8]) -> Result<Lyrics, LyricsError> {
    let bytes = bytes.get(..MAX_BYTES).unwrap_or(bytes);
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut out = Lyrics::default();
    let mut offset_ms: i64 = 0;
    for raw in text.lines() {
        let mut rest = raw.trim_start();
        let mut times: Vec<f64> = Vec::new();
        // Leading tags: timestamps and information tags.
        while let Some(after) = rest.strip_prefix('[') {
            let Some(close) = after.find(']') else { break };
            let (tag, tail) = (&after[..close], &after[close + 1..]);
            if let Some(t) = parse_time(tag) {
                if times.len() < 16 {
                    times.push(t);
                }
            } else if let Some((key, value)) = tag.split_once(':') {
                let value = value.trim();
                match key.trim().to_ascii_lowercase().as_str() {
                    "offset" => {
                        offset_ms = value.parse::<i64>().unwrap_or(0).clamp(-600_000, 600_000);
                    }
                    "ti" if out.title.is_none() => out.title = clean(value).filter(|s| !s.is_empty()),
                    "ar" if out.artist.is_none() => out.artist = clean(value).filter(|s| !s.is_empty()),
                    _ => {}
                }
            }
            rest = tail;
        }
        if times.is_empty() {
            continue;
        }
        let words = clean(&strip_word_tags(rest)).unwrap_or_default();
        for t in times {
            if out.lines.len() >= MAX_LINES {
                break;
            }
            out.lines.push(LyricLine { time: t, text: words.clone() });
        }
    }
    // A positive offset makes the lyrics appear earlier (LRC convention).
    let shift = offset_ms as f64 / 1000.0;
    for l in &mut out.lines {
        l.time = (l.time - shift).max(0.0);
    }
    out.lines.sort_by(|a, b| a.time.total_cmp(&b.time));
    if out.lines.is_empty() {
        Err(LyricsError::NoTimedLines)
    } else {
        Ok(out)
    }
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` (also `:` before the fraction) as seconds.
fn parse_time(tag: &str) -> Option<f64> {
    let (min, rest) = tag.split_once(':')?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    let all_digits = |s: &str, max_len: usize| {
        !s.is_empty() && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_digit())
    };
    if !all_digits(min, 3) || !all_digits(sec, 2) || (!frac.is_empty() && !all_digits(frac, 3)) {
        return None;
    }
    let minutes: u32 = min.parse().ok()?;
    let seconds: u32 = sec.parse().ok()?;
    if minutes > MAX_MINUTES || seconds >= 60 {
        return None;
    }
    let fraction = if frac.is_empty() {
        0.0
    } else {
        let digits: f64 = frac.parse().ok()?;
        digits / 10f64.powi(frac.len() as i32)
    };
    Some(f64::from(minutes) * 60.0 + f64::from(seconds) + fraction)
}

/// Remove enhanced-format word times, `<mm:ss.xx>`.
fn strip_word_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('>') {
            Some(close) if parse_time(&after[..close]).is_some() => rest = &after[close + 1..],
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Trim, drop control characters, collapse runs of spaces and cap the length.
fn clean(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut last_space = true;
    for c in s.chars() {
        let c = if c.is_whitespace() { ' ' } else { c };
        if c.is_control() || (c == ' ' && last_space) {
            continue;
        }
        last_space = c == ' ';
        out.push(c);
        if out.chars().count() >= MAX_LINE_CHARS {
            break;
        }
    }
    Some(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = "[ti:Song]\n[ar:Band]\n[00:01.00]First line\n[00:05.50]Second line\n[00:09.00]\n[00:12.25]Third line\n";

    #[test]
    fn lines_are_found_by_time() {
        let l = parse(SONG.as_bytes()).unwrap();
        assert_eq!((l.title.as_deref(), l.artist.as_deref()), (Some("Song"), Some("Band")));
        assert_eq!(l.lines.len(), 4);
        let before = l.at(0.2);
        assert_eq!((before.current, before.next), (None, Some("First line")));
        let first = l.at(1.0);
        assert_eq!((first.current, first.next), (Some("First line"), Some("Second line")));
        let second = l.at(7.0);
        assert_eq!((second.current, second.next), (Some("Second line"), Some("Third line")));
        // A gap line shows nothing, and the next line is still announced.
        let gap = l.at(10.0);
        assert_eq!((gap.current, gap.next), (None, Some("Third line")));
        let end = l.at(500.0);
        assert_eq!((end.current, end.next), (Some("Third line"), None));
        // Going back (a scratch or a loop) finds the earlier line again.
        assert_eq!(l.at(2.0).current, Some("First line"));
        assert_eq!(l.at(f64::NAN), LyricsAt::default());
    }

    #[test]
    fn several_timestamps_unordered_lines_and_the_offset() {
        let l = parse(b"[offset:+500]\n[00:10.00][00:02.00]Chorus\n[00:06.00]Verse\n").unwrap();
        let times: Vec<f64> = l.lines.iter().map(|x| x.time).collect();
        assert_eq!(times, vec![1.5, 5.5, 9.5]);
        assert_eq!(l.lines[0].text, "Chorus");
        assert_eq!(l.lines[2].text, "Chorus");
    }

    #[test]
    fn odd_timestamps_and_markup_are_handled() {
        let l = parse(
            "\u{feff}[1:02]short\n[00:03:50]colon fraction\n[00:04.5]one digit\n[00:05.123]three\n[00:06]<00:06.10>word <00:06.50>tags\r\n"
                .as_bytes(),
        )
        .unwrap();
        let t: Vec<f64> = l.lines.iter().map(|x| x.time).collect();
        assert_eq!(t, vec![3.5, 4.5, 5.123, 6.0, 62.0]);
        assert_eq!(l.lines[3].text, "word tags");
        // Bad ones are skipped, the good ones kept.
        let l = parse(b"[xx:yy]no\n[00:99]no\n[1000:00]no\n[00:-1]no\n[00:07]yes\n").unwrap();
        assert_eq!(l.lines.len(), 1);
        assert_eq!(l.lines[0].text, "yes");
    }

    #[test]
    fn no_timed_line_is_an_error_not_placeholder_text() {
        assert_eq!(parse(b""), Err(LyricsError::NoTimedLines));
        assert_eq!(parse(b"just words\nno times\n"), Err(LyricsError::NoTimedLines));
        assert_eq!(parse(&[0xff, 0xfe, 0x00, 0x80]), Err(LyricsError::NoTimedLines));
    }

    #[test]
    fn hostile_files_are_bounded() {
        // Many lines, a very long line, binary junk, deep bracket runs and a file past the cap.
        let mut big = String::new();
        for i in 0..(MAX_LINES + 500) {
            big.push_str(&format!("[00:{:02}.00]line {i}\n", i % 60));
        }
        assert_eq!(parse(big.as_bytes()).unwrap().lines.len(), MAX_LINES);
        let long = format!("[00:01.00]{}", "x".repeat(100_000));
        assert!(parse(long.as_bytes()).unwrap().lines[0].text.chars().count() <= MAX_LINE_CHARS);
        let many_tags = format!("{}text", "[00:01.00]".repeat(5000));
        assert!(parse(many_tags.as_bytes()).unwrap().lines.len() <= 16);
        let huge = vec![b'['; 3 * MAX_BYTES];
        assert!(parse(&huge).is_err());
        let mut junk = Vec::new();
        for i in 0..50_000u32 {
            junk.push((i.wrapping_mul(2_654_435_761) >> 24) as u8);
        }
        let _ = parse(&junk);
        let _ = parse(b"[00:01.00]<<<<<>>>>><00:0");
        let _ = parse(b"[");
        let _ = parse(b"[offset:99999999999999999999]\n[00:01]a");
    }
}
