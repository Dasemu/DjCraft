//! The control channel: newline-delimited JSON over TCP on `127.0.0.1`, in the suite's control
//! protocol (`craft-control-protocol`): every request carries the session's token, one request
//! per line, one reply per line.
//!
//! ```json
//! {"id": 1, "token": "…", "method": "engine.execute", "params": {"command": "deck.play", "params": {"deck": 1}}}
//! {"id": 1, "ok": true, "result": {"ok": true}}
//! ```
//!
//! Connection threads only parse and forward: every request runs on the thread that owns the
//! session (the desktop app's UI thread) through [`ControlServer::poll`], so commands from the
//! channel and from the GUI never race. `docs/control-protocol.md` describes the methods.

use crate::Session;
use crossbeam_channel::{Receiver, Sender};
use djcraft_i18n::en;
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest request line (bytes).
const MAX_LINE: usize = 1 << 20;
/// How long a new connection has to send its first authenticated request.
const FIRST_REQUEST: Duration = Duration::from_secs(10);
/// How long a request waits for the owner thread to answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// A request waiting for the owner thread.
pub struct Pending {
    pub method: String,
    pub params: Value,
    reply: Sender<Value>,
}

/// A running control channel.
pub struct ControlServer {
    pub port: u16,
    /// The address the channel listens on (always loopback).
    pub addr: SocketAddr,
    pub token_file: PathBuf,
    rx: Receiver<Pending>,
}

/// A successful reply.
pub fn reply_ok(result: Value) -> Value {
    json!({"ok": true, "result": result})
}

/// An error reply.
pub fn reply_err(message: impl Into<String>) -> Value {
    json!({"ok": false, "error": message.into()})
}

fn write_token(path: &Path, token: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::io::Write::write_all(&mut f, token.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

impl ControlServer {
    /// Listen on `127.0.0.1:port` (`0` picks a free port) and write a fresh token to
    /// `token_file` (readable by this user only on Unix).
    pub fn start(port: u16, token_file: &Path) -> Result<ControlServer, String> {
        let token =
            craft_control_protocol::new_token().ok_or(en!("the system gave no random bytes for a token"))?;
        write_token(token_file, &token)?;
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
            .map_err(|e| en!("control channel on port {port}: {e}", port = port, e = e))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let port = addr.port();
        let (tx, rx) = crossbeam_channel::unbounded::<Pending>();
        std::thread::Builder::new()
            .name("djcraft-control".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let (tx, token) = (tx.clone(), token.clone());
                    let _ =
                        std::thread::Builder::new().name("djcraft-control-conn".into()).spawn(move || {
                            let _ = craft_control_protocol::serve_tcp(
                                stream,
                                &token,
                                MAX_LINE,
                                FIRST_REQUEST,
                                None,
                                |method, params| {
                                    let (reply, wait) = crossbeam_channel::bounded(1);
                                    tx.send(Pending { method, params, reply }).ok()?;
                                    Some(wait.recv_timeout(REPLY_TIMEOUT).unwrap_or_else(|_| {
                                        reply_err("the application did not answer in time")
                                    }))
                                },
                            );
                        });
                }
            })
            .map_err(|e| en!("control channel thread: {e}", e = e))?;
        Ok(ControlServer { port, addr, token_file: token_file.to_path_buf(), rx })
    }

    /// Answer the waiting requests with `handle(method, params)` (a [`reply_ok`] / [`reply_err`]
    /// object). Call from the thread that owns the session.
    pub fn poll(&self, mut handle: impl FnMut(&str, &Value) -> Value) {
        for p in self.rx.try_iter() {
            let reply = handle(&p.method, &p.params);
            let _ = p.reply.send(reply);
        }
    }
}

/// The methods a session answers by itself: `engine.execute` (alias `command`),
/// `engine.commands`, `session.inspect`. `None` for any other method (the app adds its own).
pub fn handle_session(s: &mut Session, method: &str, params: &Value) -> Option<Value> {
    Some(match method {
        "engine.execute" | "command" => {
            let Some(id) = params.get("command").and_then(Value::as_str) else {
                return Some(reply_err("`engine.execute` needs a string `command`"));
            };
            let p = params.get("params").cloned().unwrap_or(Value::Null);
            match crate::commands::execute(s, id, &p) {
                Ok(v) => reply_ok(v),
                Err(e) => reply_err(e.to_string()),
            }
        }
        "engine.commands" => {
            let filter = params.get("filter").and_then(Value::as_str).unwrap_or("");
            let list: Vec<Value> = crate::commands::list(s)
                .into_iter()
                .filter(|c| c["id"].as_str().is_some_and(|id| id.contains(filter)))
                .collect();
            reply_ok(json!(list))
        }
        "session.inspect" => {
            s.refresh_browser_if_dirty();
            reply_ok(crate::inspect::session(s))
        }
        _ => return None,
    })
}
