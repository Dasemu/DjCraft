//! MIDI output via `midir`, with a small worker thread so a slow device never
//! blocks the caller.

use crossbeam_channel::{bounded, Sender, TrySendError};
use midir::{MidiOutput, MidiOutputConnection};
use std::thread::JoinHandle;

/// A raw 3-byte channel message (`status`, `data1`, `data2`).
pub type OutMsg = [u8; 3];

/// Names of available MIDI output ports.
pub fn list_outputs() -> Vec<String> {
    let Ok(output) = MidiOutput::new("DjCraft") else {
        return Vec::new();
    };
    output.ports().iter().filter_map(|p| output.port_name(p).ok()).collect()
}

/// Pick the index of the port matching `name_match`: exact name first, then substring.
pub fn match_port(names: &[String], name_match: &str) -> Option<usize> {
    names.iter().position(|n| n == name_match).or_else(|| names.iter().position(|n| n.contains(name_match)))
}

/// An open MIDI output. Messages are queued to a worker thread; [`send`](Self::send)
/// never blocks (when the queue is full the message is dropped).
pub struct MidiOut {
    tx: Option<Sender<OutMsg>>,
    worker: Option<JoinHandle<()>>,
    /// Port name.
    pub name: String,
}

impl MidiOut {
    /// Open the port whose name equals `name_match`, or else contains it.
    pub fn open(name_match: &str) -> anyhow::Result<Self> {
        let output = MidiOutput::new("DjCraft")?;
        let ports = output.ports();
        let names: Vec<String> = ports.iter().map(|p| output.port_name(p).unwrap_or_default()).collect();
        let not_found = || anyhow::anyhow!("MIDI output port '{name_match}' not found");
        let idx = match_port(&names, name_match).ok_or_else(not_found)?;
        let name = names.get(idx).cloned().ok_or_else(not_found)?;
        let port = ports.get(idx).ok_or_else(not_found)?;
        let mut conn: MidiOutputConnection = output
            .connect(port, "djcraft-out")
            .map_err(|e| anyhow::anyhow!("MIDI output connect failed: {e}"))?;
        Ok(Self::with_sink(name, move |msg: &OutMsg| {
            let _ = conn.send(msg);
        }))
    }

    /// Build a connection around any sink (used by tests).
    pub fn with_sink<F: FnMut(&OutMsg) + Send + 'static>(name: String, mut sink: F) -> Self {
        let (tx, rx) = bounded::<OutMsg>(512);
        let worker = std::thread::Builder::new()
            .name("djcraft-midi-out".into())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    sink(&msg);
                }
            })
            .ok();
        Self { tx: Some(tx), worker, name }
    }

    /// Queue a message. Returns `false` if it was dropped (queue full / worker gone).
    pub fn send(&self, msg: OutMsg) -> bool {
        match &self.tx {
            Some(tx) => {
                !matches!(tx.try_send(msg), Err(TrySendError::Full(_) | TrySendError::Disconnected(_)))
            }
            None => false,
        }
    }

    /// Queue several messages.
    pub fn send_all(&self, msgs: &[OutMsg]) {
        for m in msgs {
            self.send(*m);
        }
    }
}

impl Drop for MidiOut {
    fn drop(&mut self) {
        // Closing the channel lets the worker drain what is queued (e.g. the
        // "all off" burst) and exit.
        self.tx = None;
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn port_matching_prefers_exact() {
        let names = vec!["DDJ-400 MIDI 1".to_string(), "DDJ-400".to_string()];
        assert_eq!(match_port(&names, "DDJ-400"), Some(1));
        assert_eq!(match_port(&names, "MIDI"), Some(0));
        assert_eq!(match_port(&names, "xyz"), None);
    }

    #[test]
    fn worker_delivers_in_order_and_drains_on_drop() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        let out = MidiOut::with_sink("t".into(), move |m| g.lock().unwrap().push(*m));
        for i in 0..100u8 {
            out.send([0x90, i, 1]);
        }
        drop(out);
        let got = got.lock().unwrap();
        assert!(!got.is_empty() && got.windows(2).all(|w| w[0][1] < w[1][1]));
    }

    #[test]
    fn full_queue_never_blocks() {
        let out =
            MidiOut::with_sink("slow".into(), |_| std::thread::sleep(std::time::Duration::from_millis(5)));
        let t = std::time::Instant::now();
        for i in 0..5000u32 {
            out.send([0x90, (i % 128) as u8, 1]);
        }
        assert!(t.elapsed() < std::time::Duration::from_millis(500));
        std::mem::forget(out); // do not wait for the slow worker
    }
}
