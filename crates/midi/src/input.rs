//! MIDI input via `midir`.

use crossbeam_channel::Sender;
use midir::{Ignore, MidiInput, MidiInputConnection};

/// A raw MIDI message (channel voice messages only; SysEx is ignored).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawMidi {
    /// Status byte (includes channel).
    pub status: u8,
    /// First data byte.
    pub data1: u8,
    /// Second data byte.
    pub data2: u8,
    /// Timestamp in microseconds from the driver.
    pub timestamp: u64,
}

impl RawMidi {
    /// Construct a message.
    pub fn new(status: u8, data1: u8, data2: u8) -> Self {
        Self { status, data1, data2, timestamp: 0 }
    }
}

/// Names of available MIDI input ports.
pub fn list_inputs() -> Vec<String> {
    let Ok(input) = MidiInput::new("DjCraft") else {
        return Vec::new();
    };
    input.ports().iter().filter_map(|p| input.port_name(p).ok()).collect()
}

/// An open MIDI input connection forwarding messages to a channel.
pub struct MidiConnection {
    _conn: MidiInputConnection<()>,
    /// Port name.
    pub name: String,
}

impl MidiConnection {
    /// Open the port whose name contains `name_match` (or the exact name).
    pub fn open(name_match: &str, tx: Sender<RawMidi>) -> anyhow::Result<MidiConnection> {
        let mut input = MidiInput::new("DjCraft")?;
        input.ignore(Ignore::All);
        let ports = input.ports();
        let port = ports
            .iter()
            .find(|p| input.port_name(p).map(|n| n == name_match).unwrap_or(false))
            .or_else(|| {
                ports.iter().find(|p| input.port_name(p).map(|n| n.contains(name_match)).unwrap_or(false))
            })
            .ok_or_else(|| anyhow::anyhow!("MIDI port '{name_match}' not found"))?;
        let name = input.port_name(port)?;
        let conn = input
            .connect(
                port,
                "djcraft-in",
                move |ts, bytes, _| {
                    if bytes.len() >= 2 && bytes[0] < 0xF0 {
                        let msg = RawMidi {
                            status: bytes[0],
                            data1: bytes[1],
                            data2: bytes.get(2).copied().unwrap_or(0),
                            timestamp: ts,
                        };
                        let _ = tx.try_send(msg);
                    }
                },
                (),
            )
            .map_err(|e| anyhow::anyhow!("MIDI connect failed: {e}"))?;
        Ok(MidiConnection { _conn: conn, name })
    }
}
