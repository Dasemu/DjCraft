//! The byte pipe to the server: plain TCP, or TLS 1.2/1.3 over TCP (rustls with the ring
//! provider, server certificates checked against the Mozilla root store from `webpki-roots`).
//!
//! Every socket call has a timeout, so the streaming thread is never stuck on the network for
//! longer than [`IO_SLICE`]; a write the server does not take in time reports zero bytes and the
//! caller decides when a slow server counts as stalled.

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Longest a single read or write waits on the socket.
pub const IO_SLICE: Duration = Duration::from_millis(200);

/// Most plaintext rustls holds before it is encrypted and sent: the TLS counterpart of the
/// socket's send buffer, kept small so the stream buffer stays the place audio waits in.
const TLS_BUFFER: usize = 64 * 1024;

fn tls_config() -> Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map(|b| Arc::new(b.with_root_certificates(roots).with_no_client_auth()))
                .map_err(|e| format!("TLS setup failed: {e}"))
        })
        .clone()
}

/// Whether an I/O error only means "not now".
pub fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

/// A connection to the server.
pub enum Transport {
    Plain(TcpStream),
    Tls(Box<(TcpStream, ClientConnection)>),
}

impl Transport {
    /// Connects to `host:port` within `timeout` per address, with TLS when `tls` is set (the
    /// handshake itself happens on the first read or write).
    pub fn connect(host: &str, port: u16, tls: bool, timeout: Duration) -> Result<Transport, String> {
        // Brackets around an IPv6 literal are URL syntax, not part of the address.
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let addrs: Vec<_> =
            (bare, port).to_socket_addrs().map_err(|e| format!("cannot resolve {host}: {e}"))?.collect();
        if addrs.is_empty() {
            return Err(format!("cannot resolve {host}"));
        }
        let mut last = String::new();
        let mut sock = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(s) => {
                    sock = Some(s);
                    break;
                }
                Err(e) => last = format!("cannot connect to {host}:{port}: {e}"),
            }
        }
        let sock = sock.ok_or(last)?;
        let _ = sock.set_nodelay(true);
        sock.set_read_timeout(Some(IO_SLICE)).map_err(|e| e.to_string())?;
        sock.set_write_timeout(Some(IO_SLICE)).map_err(|e| e.to_string())?;
        if !tls {
            return Ok(Transport::Plain(sock));
        }
        let name = ServerName::try_from(bare.to_string())
            .map_err(|_| format!("{host} is not a valid TLS server name"))?;
        let mut conn = ClientConnection::new(tls_config()?, name).map_err(|e| format!("TLS: {e}"))?;
        conn.set_buffer_limit(Some(TLS_BUFFER));
        Ok(Transport::Tls(Box::new((sock, conn))))
    }

    /// Sends pending TLS records; `Ok(false)` when the socket did not take them in time.
    fn push_tls(sock: &mut TcpStream, conn: &mut ClientConnection) -> io::Result<bool> {
        while conn.wants_write() {
            match conn.write_tls(sock) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(_) => {}
                Err(e) if is_timeout(&e) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }

    /// Writes some of `data`; returns how much was taken, 0 when the server did not take any
    /// within [`IO_SLICE`]. An error means the connection is gone.
    pub fn write_some(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        match self {
            Transport::Plain(sock) => match sock.write(data) {
                Ok(0) => Err(ErrorKind::WriteZero.into()),
                Ok(n) => Ok(n),
                Err(e) if is_timeout(&e) => Ok(0),
                Err(e) => Err(e),
            },
            Transport::Tls(b) => {
                let (sock, conn) = &mut **b;
                if !Self::push_tls(sock, conn)? {
                    return Ok(0);
                }
                // The handshake runs inside write_tls/read_tls; while it does, wait for the
                // server's records.
                if conn.is_handshaking() {
                    Self::pull_tls(sock, conn)?;
                    Self::push_tls(sock, conn)?;
                    return Ok(0);
                }
                let n = conn.writer().write(data)?;
                Self::push_tls(sock, conn)?;
                Ok(n)
            }
        }
    }

    /// Writes all of `data` within `attempts` × [`IO_SLICE`].
    pub fn write_all(&mut self, mut data: &[u8], attempts: u32) -> io::Result<()> {
        let mut idle = 0;
        while !data.is_empty() {
            let n = self.write_some(data)?;
            if n == 0 {
                idle += 1;
                if idle > attempts {
                    return Err(ErrorKind::TimedOut.into());
                }
            }
            data = data.get(n..).unwrap_or_default();
        }
        if let Transport::Tls(b) = self {
            let (sock, conn) = &mut **b;
            for _ in 0..attempts.max(1) {
                if Self::push_tls(sock, conn)? {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Reads TLS records from the socket into the connection; `Ok(false)` on timeout.
    fn pull_tls(sock: &mut TcpStream, conn: &mut ClientConnection) -> io::Result<bool> {
        match conn.read_tls(sock) {
            Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
            Ok(_) => {
                conn.process_new_packets()
                    .map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("TLS: {e}")))?;
                Ok(true)
            }
            Err(e) if is_timeout(&e) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Reads some bytes; `Ok(0)` when none arrived within [`IO_SLICE`]. The connection closing
    /// is an `UnexpectedEof` error.
    pub fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Transport::Plain(sock) => match sock.read(buf) {
                Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => Ok(n),
                Err(e) if is_timeout(&e) => Ok(0),
                Err(e) => Err(e),
            },
            Transport::Tls(b) => {
                let (sock, conn) = &mut **b;
                loop {
                    match conn.reader().read(buf) {
                        Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                        Ok(n) => return Ok(n),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                        Err(e) => return Err(e),
                    }
                    Self::push_tls(sock, conn)?;
                    if !Self::pull_tls(sock, conn)? {
                        return Ok(0);
                    }
                }
            }
        }
    }

    /// Ends the connection politely (TLS close_notify), without waiting long.
    pub fn close(mut self) {
        if let Transport::Tls(b) = &mut self {
            let (sock, conn) = &mut **b;
            conn.send_close_notify();
            let _ = Self::push_tls(sock, conn);
        }
        let sock = match &self {
            Transport::Plain(s) => s,
            Transport::Tls(b) => &b.0,
        };
        let _ = sock.shutdown(std::net::Shutdown::Both);
    }
}
