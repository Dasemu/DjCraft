//! Broadcast settings (persisted by the app inside its config file).

use serde::{Deserialize, Serialize};
use std::fmt;

/// Offered encoder bitrates in kbit/s.
pub const BITRATES: [u32; 4] = [128, 192, 256, 320];

/// Server protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ServerType {
    /// Icecast 2 (HTTP `PUT`, falling back to the legacy `SOURCE` method).
    #[default]
    Icecast,
    /// Shoutcast v1 source protocol ("ICY": password line + `icy-*` headers, port + 1).
    /// Useful with Icecast's Shoutcast-compatible listen socket; real Shoutcast
    /// servers only accept MP3/AAC, see [`BroadcastConfig::warning`].
    Shoutcast,
}

impl ServerType {
    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            ServerType::Icecast => "Icecast 2",
            ServerType::Shoutcast => "Shoutcast v1 (ICY)",
        }
    }
}

/// Stream codec.
///
/// Only Ogg Vorbis for now: MP3/AAC encoders available to Rust are GPL/LGPL or
/// patent-encumbered, which the project's licence policy rules out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    /// Ogg Vorbis (average bitrate).
    #[default]
    OggVorbis,
}

/// All codecs, for UI lists.
pub const CODECS: [Codec; 1] = [Codec::OggVorbis];

impl Codec {
    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Codec::OggVorbis => "Ogg Vorbis",
        }
    }

    /// HTTP `Content-Type` of the stream.
    pub fn content_type(self) -> &'static str {
        match self {
            Codec::OggVorbis => "application/ogg",
        }
    }
}

/// Everything needed to connect and describe a stream.
///
/// `Debug` never prints the password.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BroadcastConfig {
    /// Server protocol.
    pub server: ServerType,
    /// Host name or IP address.
    pub host: String,
    /// Port. For Shoutcast v1 this is the listener port; the source connects to `port + 1`.
    pub port: u16,
    /// Icecast mount point (e.g. `/live`). Ignored by Shoutcast v1.
    pub mount: String,
    /// Icecast source user (normally `source`). Ignored by Shoutcast v1.
    pub user: String,
    /// Source password. Stored in the config file; never logged.
    pub password: String,
    /// Stream name.
    pub name: String,
    /// Stream description.
    pub description: String,
    /// Genre.
    pub genre: String,
    /// Web site shown in directories.
    pub url: String,
    /// List the stream in public directories (yp).
    pub public: bool,
    /// Codec.
    pub codec: Codec,
    /// Bitrate in kbit/s (one of [`BITRATES`]).
    pub bitrate: u32,
    /// Send "now playing" metadata when the on-air track changes.
    pub send_metadata: bool,
}

impl Default for BroadcastConfig {
    fn default() -> Self {
        Self {
            server: ServerType::Icecast,
            host: "localhost".into(),
            port: 8000,
            mount: "/live".into(),
            user: "source".into(),
            password: String::new(),
            name: "DjCraft live".into(),
            description: "Live DJ set".into(),
            genre: "Electronic".into(),
            url: String::new(),
            public: false,
            codec: Codec::OggVorbis,
            bitrate: 192,
            send_metadata: true,
        }
    }
}

impl fmt::Debug for BroadcastConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BroadcastConfig")
            .field("server", &self.server)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("mount", &self.mount)
            .field("user", &self.user)
            .field("password", &if self.password.is_empty() { "" } else { "<redacted>" })
            .field("name", &self.name)
            .field("codec", &self.codec)
            .field("bitrate", &self.bitrate)
            .finish_non_exhaustive()
    }
}

impl BroadcastConfig {
    /// Mount point normalised to start with `/`.
    pub fn mount_path(&self) -> String {
        let m = self.mount.trim();
        if m.starts_with('/') {
            m.to_string()
        } else {
            format!("/{m}")
        }
    }

    /// Bitrate snapped to the nearest supported value.
    pub fn bitrate_kbps(&self) -> u32 {
        *BITRATES.iter().min_by_key(|b| (**b as i64 - self.bitrate as i64).abs()).unwrap_or(&192)
    }

    /// The TCP port the source connection goes to.
    pub fn source_port(&self) -> u16 {
        match self.server {
            ServerType::Icecast => self.port,
            ServerType::Shoutcast => self.port.saturating_add(1),
        }
    }

    /// Check the settings before connecting; returns a user-facing message.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty() {
            return Err("server host is empty".into());
        }
        if self.port == 0 {
            return Err("server port is 0".into());
        }
        if self.password.is_empty() {
            return Err("source password is empty".into());
        }
        if self.server == ServerType::Icecast && self.mount_path().len() < 2 {
            return Err("mount point is empty".into());
        }
        if [&self.host, &self.mount, &self.user, &self.name, &self.description, &self.genre, &self.url]
            .iter()
            .any(|s| s.contains(['\r', '\n']))
        {
            return Err("settings must not contain line breaks".into());
        }
        Ok(())
    }

    /// A non-fatal compatibility warning to show next to the settings, if any.
    pub fn warning(&self) -> Option<&'static str> {
        match self.server {
            ServerType::Shoutcast => Some(
                "Shoutcast servers only accept MP3/AAC, which DjCraft cannot encode. \
                 This mode works with servers that accept Ogg over the ICY protocol \
                 (e.g. an Icecast shoutcast-mount).",
            ),
            ServerType::Icecast => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_password() {
        let cfg = BroadcastConfig { password: "hunter2".into(), ..Default::default() };
        let s = format!("{cfg:?}");
        assert!(!s.contains("hunter2"), "{s}");
        assert!(s.contains("<redacted>"));
    }

    #[test]
    fn validation_and_helpers() {
        let mut cfg = BroadcastConfig { password: "pw".into(), mount: "live".into(), ..Default::default() };
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.mount_path(), "/live");
        cfg.bitrate = 200;
        assert_eq!(cfg.bitrate_kbps(), 192);
        cfg.server = ServerType::Shoutcast;
        assert_eq!(cfg.source_port(), 8001);
        assert!(cfg.warning().is_some());
        cfg.name = "evil\r\nX-Injected: 1".into();
        assert!(cfg.validate().is_err());
    }
}
