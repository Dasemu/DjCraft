//! The production backend, built on the `hidapi` crate.
//!
//! Linux uses the crate's pure-Rust `hidraw` implementation (device list from the udev
//! database, no C code and no system library), Windows its native implementation, and macOS the
//! small bundled hidapi C file (IOKit). `/dev/hidraw*` needs permission on Linux, see
//! `docs/HID.md`.

use crate::backend::{DeviceInfo, HidBackend, HidError, HidHandle, OutKind, OutReport};
use hidapi::{HidApi, HidDevice};
use parking_lot::Mutex;
use std::ffi::CString;

fn err(e: impl std::fmt::Display) -> HidError {
    HidError(e.to_string())
}

/// Backend over the OS HID stack. `hidapi` allows one context per process, so the context lives
/// behind a mutex and the backend is shared (clone the `Arc`).
pub struct HidApiBackend {
    api: Mutex<HidApi>,
}

impl HidApiBackend {
    /// Initialise the OS HID stack.
    pub fn new() -> Result<Self, HidError> {
        Ok(Self { api: Mutex::new(HidApi::new().map_err(err)?) })
    }
}

impl HidBackend for HidApiBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HidError> {
        let mut api = self.api.lock();
        api.refresh_devices().map_err(err)?;
        Ok(api
            .device_list()
            .map(|d| DeviceInfo {
                path: d.path().to_string_lossy().into_owned(),
                vendor_id: d.vendor_id(),
                product_id: d.product_id(),
                product: d.product_string().unwrap_or_default().to_owned(),
                manufacturer: d.manufacturer_string().unwrap_or_default().to_owned(),
                serial: d.serial_number().unwrap_or_default().to_owned(),
                usage_page: d.usage_page(),
                usage: d.usage(),
                interface: d.interface_number(),
            })
            .collect())
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidHandle>, HidError> {
        let c = CString::new(path).map_err(err)?;
        let dev = self.api.lock().open_path(&c).map_err(err)?;
        Ok(Box::new(Handle { dev }))
    }
}

struct Handle {
    dev: HidDevice,
}

impl HidHandle for Handle {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, HidError> {
        self.dev.read_timeout(buf, timeout_ms).map_err(err)
    }

    fn write(&mut self, report: &OutReport) -> Result<(), HidError> {
        // The OS APIs want the report id first, 0 for devices without numbered reports.
        let mut data = Vec::with_capacity(report.data.len() + 1);
        if report.id == 0 {
            data.push(0);
        }
        data.extend_from_slice(&report.data);
        match report.kind {
            OutKind::Output => self.dev.write(&data).map(|_| ()).map_err(err),
            OutKind::Feature => self.dev.send_feature_report(&data).map_err(err),
        }
    }
}
