//! Stream settings: where to connect, what to send, and the checks that run before connecting.
//!
//! Every text that ends up in an HTTP header is refused when it holds a control character, so a
//! setting cannot inject header lines (RFC 9110 §5.5: field values are visible characters, space
//! and tab; CR and LF end a field). Reading a settings file never fails because of this section:
//! unknown or malformed values fall back to the defaults.

use djcraft_i18n::en;
use serde::{Deserialize, Deserializer, Serialize};

/// The audio formats a stream can be sent in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    /// Ogg Vorbis (Vorbis I specification, RFC 3533 pages).
    #[default]
    Vorbis,
    /// Ogg Opus (RFC 6716 packets in RFC 7845 pages).
    Opus,
    /// MP3 (MPEG-1/2 Layer III frames, sent back to back).
    Mp3,
}

impl Codec {
    /// Every format, in menu order.
    pub const ALL: [Codec; 3] = [Codec::Vorbis, Codec::Opus, Codec::Mp3];

    /// The name shown in menus.
    pub fn label(self) -> &'static str {
        match self {
            Codec::Vorbis => "Ogg Vorbis",
            Codec::Opus => "Ogg Opus",
            Codec::Mp3 => "MP3",
        }
    }

    /// The stable identifier used in settings files and automation.
    pub fn id(self) -> &'static str {
        match self {
            Codec::Vorbis => "vorbis",
            Codec::Opus => "opus",
            Codec::Mp3 => "mp3",
        }
    }

    /// The codec named `id` (case-insensitive; a few common spellings).
    pub fn from_id(id: &str) -> Option<Codec> {
        match id.trim().to_ascii_lowercase().as_str() {
            "vorbis" | "ogg" | "ogg_vorbis" | "oggvorbis" => Some(Codec::Vorbis),
            "opus" | "ogg_opus" | "oggopus" => Some(Codec::Opus),
            "mp3" | "mpeg" => Some(Codec::Mp3),
            _ => None,
        }
    }

    /// The `Content-Type` the server is told (RFC 5334 for Ogg, RFC 3003 for MP3).
    pub fn content_type(self) -> &'static str {
        match self {
            Codec::Vorbis | Codec::Opus => "application/ogg",
            Codec::Mp3 => "audio/mpeg",
        }
    }

    /// Whether "now playing" travels inside the stream (a new Ogg logical stream with a new
    /// comment header) rather than through the server's metadata request.
    pub fn metadata_in_stream(self) -> bool {
        matches!(self, Codec::Vorbis | Codec::Opus)
    }

    /// The bit rates offered, kbit/s, stereo.
    pub fn bitrates(self) -> &'static [u32] {
        match self {
            // Vorbis is variable: the rate picks the quality whose nominal rate it is.
            Codec::Vorbis => &[128, 192, 256, 320],
            Codec::Opus => &[64, 96, 128, 160, 192, 256],
            // MPEG-1 Layer III rates (ISO/IEC 11172-3 table), the ones worth streaming.
            Codec::Mp3 => &[128, 160, 192, 256, 320],
        }
    }

    /// The bit rate used when none is set.
    pub fn default_bitrate(self) -> u32 {
        match self {
            Codec::Vorbis => 192,
            Codec::Opus => 128,
            Codec::Mp3 => 192,
        }
    }

    /// The offered bit rate nearest `kbps`.
    pub fn nearest_bitrate(self, kbps: u32) -> u32 {
        self.bitrates().iter().copied().min_by_key(|r| r.abs_diff(kbps)).unwrap_or(self.default_bitrate())
    }
}

impl<'de> Deserialize<'de> for Codec {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let any = Lenient::deserialize(d)?;
        Ok(match any {
            Lenient::Text(s) => Codec::from_id(&s).unwrap_or_default(),
            _ => Codec::default(),
        })
    }
}

/// Any settings value, so a malformed one reads as the default instead of failing the file.
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient {
    Number(u64),
    Text(String),
    Other(serde::de::IgnoredAny),
}

fn lenient_bitrate<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(match Lenient::deserialize(d)? {
        Lenient::Number(n) => u32::try_from(n).unwrap_or(0),
        Lenient::Text(s) => s.trim().trim_end_matches("kbps").trim().parse().unwrap_or(0),
        Lenient::Other(_) => 0,
    })
}

/// Whether this build can connect to `https` servers.
pub const TLS_SUPPORTED: bool = true;

/// Settings of the live stream. Stored in the application's settings file, the password in
/// plain text; `Debug` never prints it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BroadcastConfig {
    /// Server host name or address, without scheme or path.
    pub host: String,
    /// Server port.
    pub port: u16,
    /// Connect with TLS (an `https` mount).
    pub tls: bool,
    /// Mount point, e.g. `/live`.
    pub mount: String,
    /// Source user name (normally `source`).
    pub user: String,
    /// Source password.
    pub password: String,
    /// Stream name, shown by players and directories.
    pub name: String,
    /// Stream description.
    pub description: String,
    /// Genre.
    pub genre: String,
    /// The stream's web site.
    pub url: String,
    /// Audio format.
    pub codec: Codec,
    /// Bit rate in kbit/s; [`BroadcastConfig::bitrate_kbps`] gives the one used.
    #[serde(deserialize_with = "lenient_bitrate")]
    pub bitrate: u32,
    /// Allow the server to list the stream in public directories.
    pub public: bool,
    /// Send the on-air track's artist and title.
    pub send_metadata: bool,
}

impl Default for BroadcastConfig {
    fn default() -> Self {
        Self {
            host: "localhost".into(),
            port: 8000,
            tls: false,
            mount: "/live".into(),
            user: "source".into(),
            password: String::new(),
            name: "DjCraft live".into(),
            description: String::new(),
            genre: String::new(),
            url: String::new(),
            codec: Codec::Vorbis,
            bitrate: Codec::Vorbis.default_bitrate(),
            public: false,
            send_metadata: true,
        }
    }
}

impl std::fmt::Debug for BroadcastConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BroadcastConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("mount", &self.mount)
            .field("user", &self.user)
            .field("password", &if self.password.is_empty() { "" } else { "(set)" })
            .field("codec", &self.codec)
            .field("bitrate", &self.bitrate)
            .field("public", &self.public)
            .field("send_metadata", &self.send_metadata)
            .finish_non_exhaustive()
    }
}

/// A character allowed in a mount point: RFC 3986 `pchar` and `/`, without `%` (no escapes).
fn mount_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/".contains(c)
}

/// Whether `s` holds a character that may not appear in a header value.
fn has_control(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

impl BroadcastConfig {
    /// The bit rate used: the configured one, moved to the nearest one the format offers.
    pub fn bitrate_kbps(&self) -> u32 {
        if self.bitrate == 0 {
            self.codec.default_bitrate()
        } else {
            self.codec.nearest_bitrate(self.bitrate)
        }
    }

    /// The mount point as sent: with a leading `/`, surrounding spaces removed.
    pub fn mount_path(&self) -> String {
        let m = self.mount.trim();
        if m.starts_with('/') {
            m.to_string()
        } else {
            format!("/{m}")
        }
    }

    /// The host as typed, trimmed.
    pub fn host_name(&self) -> &str {
        self.host.trim()
    }

    /// The address listeners use, e.g. `http://localhost:8000/live`.
    pub fn listen_url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        let host = self.host_name();
        // An IPv6 literal goes in brackets (RFC 3986 §3.2.2).
        let host =
            if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
        format!("{scheme}://{host}:{}{}", self.port, self.mount_path())
    }

    /// Why the settings cannot be used to connect, as a sentence for the user.
    pub fn validate(&self) -> Result<(), String> {
        let host = self.host_name();
        if host.is_empty() {
            return Err(en!("Enter the server's host name or address."));
        }
        if host.contains("://") || host.contains('/') {
            return Err(en!("Enter only the host name (such as radio.example.org), without http:// or a path; the mount point goes in its own field."));
        }
        if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(en!("The host name cannot contain spaces."));
        }
        if self.port == 0 {
            return Err(en!("The port must be between 1 and 65535."));
        }
        if self.tls && !TLS_SUPPORTED {
            return Err(en!(
                "This build cannot connect with TLS (https); turn TLS off or use a local relay."
            ));
        }
        let mount = self.mount_path();
        if mount.len() < 2 {
            return Err(en!("Enter a mount point, such as /live."));
        }
        if !mount.chars().all(mount_char) {
            return Err(en!("The mount point may only contain letters, digits and - . _ ~ / (no spaces)."));
        }
        if self.user.trim().is_empty() {
            return Err(en!("Enter the source user name (normally \"source\")."));
        }
        if self.user.contains(':') {
            return Err(en!("The user name cannot contain a colon."));
        }
        if self.password.is_empty() {
            return Err(en!("Enter the source password."));
        }
        for (value, problem) in [
            (&self.user, en!("The user name cannot contain line breaks or control characters.")),
            (&self.password, en!("The password cannot contain line breaks or control characters.")),
            (&self.name, en!("The stream name cannot contain line breaks or control characters.")),
            (&self.description, en!("The description cannot contain line breaks or control characters.")),
            (&self.genre, en!("The genre cannot contain line breaks or control characters.")),
            (&self.url, en!("The web site cannot contain line breaks or control characters.")),
        ] {
            if has_control(value) {
                return Err(problem);
            }
        }
        Ok(())
    }

    /// A caution to show next to valid settings, if any.
    pub fn warning(&self) -> Option<String> {
        let host = self.host_name().to_ascii_lowercase();
        let local = host == "localhost" || host.starts_with("127.") || host == "::1" || host == "[::1]";
        if !self.tls && !local {
            return Some(en!("Without TLS the password and the stream are sent unencrypted."));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> BroadcastConfig {
        BroadcastConfig { password: "hackme".into(), ..Default::default() }
    }

    #[test]
    fn header_injection_and_bad_addresses_are_refused() {
        assert!(good().validate().is_ok());
        for bad in [
            BroadcastConfig { name: "x\r\nX-Evil: 1".into(), ..good() },
            BroadcastConfig { password: "a\nb".into(), ..good() },
            BroadcastConfig { host: "http://example.org".into(), ..good() },
            BroadcastConfig { host: "".into(), ..good() },
            BroadcastConfig { mount: "/my live".into(), ..good() },
            BroadcastConfig { mount: "/".into(), ..good() },
            BroadcastConfig { user: "a:b".into(), ..good() },
            BroadcastConfig { password: String::new(), ..good() },
            BroadcastConfig { port: 0, ..good() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn malformed_settings_fall_back_instead_of_failing() {
        #[derive(Deserialize)]
        struct File {
            broadcast: BroadcastConfig,
        }
        let text = "[broadcast]\nhost = \"radio.example\"\ncodec = \"Wav\"\nbitrate = \"Kbps192\"\nserver = \"Shoutcast\"\n";
        let file: File = toml::from_str(text).unwrap();
        assert_eq!(file.broadcast.host, "radio.example");
        assert_eq!(file.broadcast.codec, Codec::default());
        assert!(Codec::default().bitrates().contains(&file.broadcast.bitrate_kbps()));
    }

    #[test]
    fn debug_hides_the_password() {
        let text = format!("{:?}", good());
        assert!(!text.contains("hackme"));
    }

    #[test]
    fn bitrate_snaps_to_the_formats_menu() {
        for codec in Codec::ALL {
            let cfg = BroadcastConfig { codec, bitrate: 999, ..good() };
            assert!(codec.bitrates().contains(&cfg.bitrate_kbps()));
        }
    }
}
