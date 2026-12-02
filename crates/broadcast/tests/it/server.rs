//! An in-process stand-in for an Icecast server on localhost: it takes `PUT` and `SOURCE`
//! source requests and the admin metadata request, checks Basic credentials, records what it
//! receives, and can misbehave on purpose.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// How the server answers one source connection.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// A normal server.
    Accept,
    /// Accept, then hang up after this many bytes of stream.
    DropAfter(usize),
    /// 403, as for a mount point that is in use.
    MountInUse,
    /// Random bytes instead of HTTP.
    Garbage,
    /// A head that never ends.
    Endless,
    /// Read the request, never answer.
    Silent,
}

/// One connection the server saw.
#[derive(Clone, Debug, Default)]
pub struct Conn {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub authorized: bool,
    pub body: Vec<u8>,
    pub closed: bool,
}

impl Conn {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct Log {
    conns: Vec<Conn>,
    /// Query strings of authorised metadata requests.
    metadata: Vec<String>,
}

pub struct FakeServer {
    pub port: u16,
    log: Arc<Mutex<Log>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Base64 for the expected credentials, written for the tests (RFC 4648 §4).
fn b64(data: &[u8]) -> String {
    let abc: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".chars().collect();
    let mut s = String::new();
    for c in data.chunks(3) {
        let v = c.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            s.push(if i <= c.len() { abc[((v >> (18 - 6 * i)) & 63) as usize] } else { '=' });
        }
    }
    s
}

impl FakeServer {
    /// A server for `user` / `password`; `put` says whether it knows the PUT method; the n-th
    /// source connection is answered with `script[n]`, later ones with [`Reply::Accept`].
    pub fn start(user: &str, password: &str, put: bool, script: Vec<Reply>) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Log::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let auth = format!("Basic {}", b64(format!("{user}:{password}").as_bytes()));
        let (l2, s2) = (Arc::clone(&log), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            let mut sources = 0usize;
            while !s2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((sock, _)) => {
                        sock.set_nonblocking(false).unwrap();
                        let (log, stop, auth) = (Arc::clone(&l2), Arc::clone(&s2), auth.clone());
                        let reply_for = script.clone();
                        let n = sources;
                        sources += 1;
                        handlers.push(std::thread::spawn(move || {
                            let reply = reply_for.get(n).cloned().unwrap_or(Reply::Accept);
                            handle(sock, &log, &stop, &auth, put, reply);
                        }));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            for h in handlers {
                let _ = h.join();
            }
        });
        FakeServer { port, log, stop, thread: Some(thread) }
    }

    /// The source connections so far.
    pub fn conns(&self) -> Vec<Conn> {
        self.log.lock().unwrap().conns.clone()
    }

    /// The metadata requests' query strings so far.
    pub fn metadata(&self) -> Vec<String> {
        self.log.lock().unwrap().metadata.clone()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn read_head(sock: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    let mut idle = 0;
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return None;
        }
        match sock.read(&mut b) {
            Ok(0) => return None,
            Ok(_) => head.push(b[0]),
            Err(_) => {
                idle += 1;
                if idle > 50 {
                    return None;
                }
            }
        }
    }
    Some(head)
}

fn handle(mut sock: TcpStream, log: &Mutex<Log>, stop: &AtomicBool, auth: &str, put: bool, reply: Reply) {
    sock.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let Some(head) = read_head(&mut sock) else { return };
    let text = String::from_utf8_lossy(&head).to_string();
    let mut lines = text.split("\r\n");
    let start: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
    let (method, target) = (start.first().copied().unwrap_or(""), start.get(1).copied().unwrap_or(""));
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let authorized = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == auth);
    if method == "GET" {
        if let Some(query) = target.strip_prefix("/admin/metadata?") {
            if authorized {
                log.lock().unwrap().metadata.push(query.to_string());
                let _ = sock.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/xml\r\n\r\n<iceresponse><return>1</return></iceresponse>");
            } else {
                let _ = sock.write_all(b"HTTP/1.0 401 Authentication Required\r\n\r\n");
            }
        }
        return;
    }
    let index = {
        let mut g = log.lock().unwrap();
        g.conns.push(Conn {
            method: method.to_string(),
            target: target.to_string(),
            headers,
            authorized,
            ..Default::default()
        });
        g.conns.len() - 1
    };
    let answer: &[u8] = match (&reply, method) {
        (Reply::Garbage, _) => b"\x16\x03\x01\x00\xff\xfe\x00garbage\x00\x01\x02\r\n\r\n",
        (Reply::Endless, _) => {
            let _ = sock.write_all(&vec![b'A'; 40 * 1024]);
            return;
        }
        (Reply::Silent, _) => {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
            return;
        }
        _ if !authorized => b"HTTP/1.1 401 Authentication Required\r\n\r\n",
        (_, "PUT") if !put => b"HTTP/1.1 405 Method Not Allowed\r\n\r\n",
        (Reply::MountInUse, _) => b"HTTP/1.1 403 Mountpoint in use\r\n\r\n",
        (_, "PUT") => b"HTTP/1.1 100 Continue\r\n\r\n",
        (_, "SOURCE") => b"HTTP/1.0 200 OK\r\n\r\n",
        _ => b"HTTP/1.1 400 Bad Request\r\n\r\n",
    };
    let _ = sock.write_all(answer);
    let streaming = answer.starts_with(b"HTTP/1.1 100") || answer.starts_with(b"HTTP/1.0 200");
    if streaming {
        let limit = match reply {
            Reply::DropAfter(n) => n,
            _ => usize::MAX,
        };
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match sock.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut g = log.lock().unwrap();
                    let body = &mut g.conns[index].body;
                    body.extend_from_slice(&buf[..n]);
                    if body.len() >= limit {
                        break;
                    }
                }
                Err(_) if stop.load(Ordering::Relaxed) => break,
                Err(_) => {}
            }
        }
    }
    let _ = sock.shutdown(std::net::Shutdown::Both);
    log.lock().unwrap().conns[index].closed = true;
}
