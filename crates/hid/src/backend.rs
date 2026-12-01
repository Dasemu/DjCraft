//! The device-access seam: everything above this module is independent of the HID library.

use std::fmt;

/// Largest input report the reader accepts (USB full-speed reports are at most 64 bytes, high
/// speed 1024; larger buffers only waste memory).
pub const MAX_REPORT: usize = 1024;

/// What the OS tells us about one HID interface.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceInfo {
    /// Opaque, OS-specific path used to open the device.
    pub path: String,
    /// USB vendor id.
    pub vendor_id: u16,
    /// USB product id.
    pub product_id: u16,
    /// Product string (may be empty).
    pub product: String,
    /// Manufacturer string (may be empty).
    pub manufacturer: String,
    /// Serial number (may be empty).
    pub serial: String,
    /// HID usage page of the top-level collection (0 when the OS does not say).
    pub usage_page: u16,
    /// HID usage of the top-level collection.
    pub usage: u16,
    /// USB interface number (-1 when unknown).
    pub interface: i32,
}

impl DeviceInfo {
    /// A label for pickers: `product (vvvv:pppp)`.
    pub fn label(&self) -> String {
        let name = if self.product.is_empty() { "HID device" } else { self.product.as_str() };
        let mut s = format!("{name} ({:04x}:{:04x}", self.vendor_id, self.product_id);
        if self.interface >= 0 {
            s.push_str(&format!(" if{}", self.interface));
        }
        if self.usage_page != 0 {
            s.push_str(&format!(" {:04x}/{:04x}", self.usage_page, self.usage));
        }
        s.push(')');
        s
    }
}

/// Kind of report sent to a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutKind {
    /// An output report (interrupt or control endpoint).
    Output,
    /// A feature report.
    Feature,
}

/// A report to send. `data` follows the mapping's convention: for a numbered report (`id != 0`)
/// byte 0 is the report id; for an unnumbered one (`id == 0`) it is the first payload byte and
/// the backend adds the leading zero the OS APIs require.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutReport {
    /// Output or feature.
    pub kind: OutKind,
    /// Report id (0 = unnumbered).
    pub id: u8,
    /// Report bytes.
    pub data: Vec<u8>,
}

/// Failure of a backend call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidError(pub String);

impl fmt::Display for HidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HidError {}

/// An open device. Used from one thread only (the manager's I/O thread).
pub trait HidHandle: Send {
    /// Read one input report, waiting at most `timeout_ms`. `Ok(0)` means nothing arrived; an
    /// error means the device is gone.
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, HidError>;
    /// Send an output or feature report (see [`OutReport`] for the byte convention).
    fn write(&mut self, report: &OutReport) -> Result<(), HidError>;
}

/// A source of HID devices.
pub trait HidBackend: Send + Sync {
    /// Currently attached interfaces.
    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HidError>;
    /// Open the interface with this path.
    fn open(&self, path: &str) -> Result<Box<dyn HidHandle>, HidError>;
}
