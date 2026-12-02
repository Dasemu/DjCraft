//! The Linux backend: devices are found in sysfs and opened as `/dev/hidrawN` with `std::fs`.
//!
//! No library, no `unsafe` and no ioctl. What it relies on is the documented hidraw interface:
//!
//! * `/sys/class/hidraw/hidrawN/device/uevent` carries `HID_ID=bus:vendor:product` (hex),
//!   `HID_NAME` and `HID_UNIQ`; `device/report_descriptor` is the raw report descriptor, from
//!   which the usage page and usage of the top-level collection are read.
//! * a blocking `read` on `/dev/hidrawN` returns exactly one input report (the first byte is the
//!   report id on devices with numbered reports); a `write` sends one output report (first byte
//!   the report id, `0` for devices without numbered reports).
//!
//! A blocking read cannot be given a timeout without `poll(2)`, so every open device has a reader
//! thread that forwards reports through a bounded channel; [`HidHandle::read`] waits on that
//! channel. The thread ends when the device is unplugged (the read fails) or the handle is
//! dropped and the device sends its next report: a blocked `read` cannot be interrupted from
//! safe Rust, so at most one parked thread per closed device lingers until then.
//!
//! The sysfs and `/dev` roots are fields, so tests run the backend against a fake tree made of
//! plain files in a temporary directory.
//!
//! The module has no Linux-only code and compiles everywhere; only Linux selects it
//! ([`crate::system_backend`]).

use crate::backend::{DeviceInfo, HidBackend, HidError, HidHandle, OutReport, MAX_REPORT};
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender, TrySendError};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Where the kernel lists hidraw devices.
pub const SYSFS_ROOT: &str = "/sys/class/hidraw";
/// Where the device nodes live.
pub const DEV_ROOT: &str = "/dev";
/// Most devices listed (a sanity cap).
const MAX_DEVICES: usize = 256;
/// Largest report descriptor read (the kernel's own limit is 4096 bytes).
const MAX_DESCRIPTOR: u64 = 8192;
/// Largest uevent file read.
const MAX_UEVENT: u64 = 16 * 1024;
/// Input reports queued between the reader thread and the manager.
const READER_QUEUE: usize = 256;

/// The hint appended to permission errors.
const UDEV_HINT: &str = "add a udev rule for this controller (see docs/HID.md and \
packaging/linux/70-djcraft-hid.rules.example), then unplug and plug it back in";

/// Backend over hidraw.
#[derive(Debug, Clone)]
pub struct HidrawBackend {
    sysfs: PathBuf,
    dev: PathBuf,
}

impl Default for HidrawBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl HidrawBackend {
    /// The system's own sysfs and `/dev`.
    pub fn new() -> Self {
        Self::with_roots(SYSFS_ROOT, DEV_ROOT)
    }

    /// A backend over other roots (tests).
    pub fn with_roots(sysfs: impl Into<PathBuf>, dev: impl Into<PathBuf>) -> Self {
        Self { sysfs: sysfs.into(), dev: dev.into() }
    }
}

/// `hidrawN` with at least one digit and nothing else; returns N.
fn hidraw_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("hidraw")?;
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Read at most `limit` bytes of a file.
fn read_capped(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut out)?;
    Ok(out)
}

/// The fields of a hid device's `uevent` file that we use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uevent {
    /// Bus type (3 = USB, 5 = Bluetooth).
    pub bus: u32,
    /// Vendor id.
    pub vendor: u32,
    /// Product id.
    pub product: u32,
    /// `HID_NAME`.
    pub name: String,
    /// `HID_UNIQ`.
    pub uniq: String,
}

/// Parse a `uevent` file. Lines that are not `KEY=value` and unknown keys are ignored; a missing
/// or malformed `HID_ID` leaves the ids zero (such a device is skipped by the caller).
pub fn parse_uevent(text: &str) -> Uevent {
    let mut u = Uevent::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "HID_ID" => {
                let mut parts = value.split(':').map(|p| u32::from_str_radix(p.trim(), 16));
                if let (Some(Ok(b)), Some(Ok(v)), Some(Ok(p))) = (parts.next(), parts.next(), parts.next()) {
                    u.bus = b;
                    u.vendor = v;
                    u.product = p;
                }
            }
            "HID_NAME" => u.name = value.trim().to_string(),
            "HID_UNIQ" => u.uniq = value.trim().to_string(),
            _ => {}
        }
    }
    u
}

/// Usage page and usage of the first top-level collection of a report descriptor (`(0, 0)` when
/// it cannot be read). Only short items are interpreted; the descriptor is hostile input, so
/// every step is bounds checked and the walk is linear.
pub fn top_level_usage(desc: &[u8]) -> (u16, u16) {
    let (mut page, mut usage) = (None::<u16>, None::<u16>);
    let mut i = 0usize;
    while let Some(&prefix) = desc.get(i) {
        if prefix == 0xFE {
            // Long item: the next byte is the data length; nothing in it matters here.
            let len = desc.get(i + 1).copied().map_or(0, usize::from);
            i = i.saturating_add(3).saturating_add(len);
            continue;
        }
        let size = match prefix & 3 {
            3 => 4,
            n => usize::from(n),
        };
        let kind = (prefix >> 2) & 3;
        let tag = prefix >> 4;
        let Some(data) = desc.get(i + 1..i + 1 + size) else { break };
        let value = data.iter().rev().fold(0u32, |acc, b| (acc << 8) | u32::from(*b));
        match (kind, tag) {
            // Global: Usage Page.
            (1, 0) if page.is_none() => page = Some(value as u16),
            // Local: Usage (a 4-byte usage carries its own page in the upper half).
            (2, 0) if usage.is_none() => {
                if size == 4 {
                    page = Some((value >> 16) as u16);
                }
                usage = Some(value as u16);
            }
            // Main: Collection; the top-level one ends the search.
            (0, 0xA) => break,
            _ => {}
        }
        i += 1 + size;
    }
    (page.unwrap_or(0), usage.unwrap_or(0))
}

impl HidrawBackend {
    fn describe(&self, name: &str) -> Option<DeviceInfo> {
        let dir = self.sysfs.join(name).join("device");
        let uevent = read_capped(&dir.join("uevent"), MAX_UEVENT).ok()?;
        let u = parse_uevent(&String::from_utf8_lossy(&uevent));
        let vendor_id = u16::try_from(u.vendor).ok()?;
        let product_id = u16::try_from(u.product).ok()?;
        if vendor_id == 0 && product_id == 0 {
            return None;
        }
        let (usage_page, usage) = read_capped(&dir.join("report_descriptor"), MAX_DESCRIPTOR)
            .map(|d| top_level_usage(&d))
            .unwrap_or((0, 0));
        // For USB devices the interface node is the parent of the hid device.
        let interface = if u.bus == 3 {
            std::fs::canonicalize(&dir)
                .ok()
                .and_then(|p| p.parent().map(|p| p.join("bInterfaceNumber")))
                .and_then(|p| read_capped(&p, 16).ok())
                .and_then(|b| i32::from_str_radix(String::from_utf8_lossy(&b).trim(), 16).ok())
                .unwrap_or(-1)
        } else {
            -1
        };
        Some(DeviceInfo {
            path: self.dev.join(name).to_string_lossy().into_owned(),
            vendor_id,
            product_id,
            product: u.name,
            manufacturer: String::new(),
            serial: u.uniq,
            usage_page,
            usage,
            interface,
        })
    }
}

impl HidBackend for HidrawBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HidError> {
        let entries = match std::fs::read_dir(&self.sysfs) {
            Ok(e) => e,
            // No hidraw class: the kernel has no HID device to offer.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(HidError(format!("cannot read {}: {e}", self.sysfs.display()))),
        };
        let mut numbered: Vec<(u32, String)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                hidraw_number(&name).map(|n| (n, name))
            })
            .collect();
        numbered.sort();
        numbered.truncate(MAX_DEVICES);
        Ok(numbered.iter().filter_map(|(_, name)| self.describe(name)).collect())
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidHandle>, HidError> {
        // Only the nodes this backend lists: a path from a mapping or an automation client must
        // not open arbitrary files.
        let requested = Path::new(path);
        let name = requested.file_name().and_then(|n| n.to_str()).filter(|n| hidraw_number(n).is_some());
        let Some(name) = name else {
            return Err(HidError(format!("{path} is not a hidraw device")));
        };
        let node = self.dev.join(name);
        if requested != node {
            return Err(HidError(format!("{path} is not a hidraw device")));
        }
        let file = OpenOptions::new().read(true).open(&node).map_err(|e| io_error("opening", &node, &e))?;
        let (tx, rx) = bounded(READER_QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let reader_node = node.clone();
        std::thread::Builder::new()
            .name("djcraft-hidraw-read".into())
            .spawn(move || reader(file, &reader_node, &tx, &thread_stop))
            .map_err(|e| HidError(format!("cannot start the reader thread: {e}")))?;
        Ok(Box::new(Handle { node, rx, stop, writer: None, write_failure: None }))
    }
}

/// A readable message for an I/O failure on a device node.
fn io_error(what: &str, node: &Path, e: &std::io::Error) -> HidError {
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    // ENODEV (19) is what a read or write on an unplugged hidraw node fails with.
    let gone = e.kind() == NotFound || e.raw_os_error() == Some(19);
    HidError(if e.kind() == PermissionDenied {
        format!("permission denied {what} {}: {UDEV_HINT}", node.display())
    } else if gone {
        format!("{} is gone: the device was unplugged", node.display())
    } else {
        format!("{what} {} failed: {e}", node.display())
    })
}

type ReaderEvent = Result<Vec<u8>, HidError>;

/// Blocks in `read`; one report per call. Ends on error, end of file or when the handle is gone.
fn reader(mut file: File, node: &Path, tx: &Sender<ReaderEvent>, stop: &AtomicBool) {
    let mut buf = vec![0u8; MAX_REPORT];
    while !stop.load(Ordering::Acquire) {
        match file.read(&mut buf) {
            Ok(0) => {
                let _ = tx.send(Err(HidError(format!("{} closed its input", node.display()))));
                return;
            }
            Ok(n) => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let report = buf.get(..n).unwrap_or_default().to_vec();
                match tx.try_send(Ok(report)) {
                    // The manager is behind: dropping a report beats blocking the device.
                    Ok(()) | Err(TrySendError::Full(_)) => {}
                    Err(TrySendError::Disconnected(_)) => return,
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                let _ = tx.send(Err(io_error("reading", node, &e)));
                return;
            }
        }
    }
}

struct Handle {
    node: PathBuf,
    rx: Receiver<ReaderEvent>,
    stop: Arc<AtomicBool>,
    /// Opened on the first write: a device the user may read but not write still works as an
    /// input controller.
    writer: Option<File>,
    /// Why opening for writing failed; not retried on every report.
    write_failure: Option<HidError>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl HidHandle for Handle {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, HidError> {
        let timeout = Duration::from_millis(u64::try_from(timeout_ms.max(0)).unwrap_or(0));
        match self.rx.recv_timeout(timeout) {
            Ok(Ok(report)) => {
                let n = report.len().min(buf.len());
                if let (Some(dst), Some(src)) = (buf.get_mut(..n), report.get(..n)) {
                    dst.copy_from_slice(src);
                }
                Ok(n)
            }
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Ok(0),
            Err(RecvTimeoutError::Disconnected) => {
                Err(HidError(format!("the reader of {} stopped", self.node.display())))
            }
        }
    }

    fn write(&mut self, report: &OutReport) -> Result<(), HidError> {
        if report.data.is_empty() || report.data.len() >= MAX_REPORT {
            return Err(HidError("an output report must be 1 to 1023 bytes".into()));
        }
        if let Some(e) = &self.write_failure {
            return Err(e.clone());
        }
        if self.writer.is_none() {
            match OpenOptions::new().write(true).open(&self.node) {
                Ok(f) => self.writer = Some(f),
                Err(e) => {
                    let e = io_error("opening for output", &self.node, &e);
                    self.write_failure = Some(e.clone());
                    return Err(e);
                }
            }
        }
        // hidraw wants the report id first; 0 for devices without numbered reports.
        let mut data = Vec::with_capacity(report.data.len() + 1);
        if report.id == 0 {
            data.push(0);
        }
        data.extend_from_slice(&report.data);
        let Some(file) = self.writer.as_mut() else {
            return Err(HidError("the output file is not open".into()));
        };
        // One `write` call is one report; a partial write is a failure, not something to resume.
        match file.write(&data) {
            Ok(n) if n == data.len() => Ok(()),
            Ok(n) => {
                Err(HidError(format!("short write to {} ({n} of {} bytes)", self.node.display(), data.len())))
            }
            Err(e) => Err(io_error("writing to", &self.node, &e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn fake_device(root: &Path, name: &str, uevent: &str, descriptor: &[u8]) {
        let dir = root.join("sys").join(name).join("device");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("uevent"), uevent).unwrap();
        std::fs::write(dir.join("report_descriptor"), descriptor).unwrap();
        std::fs::create_dir_all(root.join("dev")).unwrap();
    }

    fn backend(root: &Path) -> HidrawBackend {
        HidrawBackend::with_roots(root.join("sys"), root.join("dev"))
    }

    const UEVENT: &str =
        "DRIVER=hid-generic\nHID_ID=0003:00001234:0000ABCD\nHID_NAME=Fictional Deck\nHID_UNIQ=SN1\n";

    #[test]
    fn uevent_and_descriptor_become_a_device_description() {
        let dir = tempfile::tempdir().unwrap();
        // Usage Page (vendor 0xFF00), Usage (1), Collection (Application).
        fake_device(dir.path(), "hidraw3", UEVENT, &[0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0xC0]);
        fake_device(dir.path(), "hidraw12", UEVENT, &[]);
        // Things that are not hidraw nodes are ignored, as is a device without ids.
        fake_device(dir.path(), "hidrawX", UEVENT, &[]);
        fake_device(dir.path(), "hidraw4", "HID_NAME=no ids\n", &[]);
        let list = backend(dir.path()).enumerate().unwrap();
        assert_eq!(list.len(), 2);
        let d = &list[0];
        assert_eq!((d.vendor_id, d.product_id), (0x1234, 0xABCD));
        assert_eq!((d.usage_page, d.usage), (0xFF00, 1));
        assert_eq!(d.product, "Fictional Deck");
        assert_eq!(d.serial, "SN1");
        assert_eq!(Path::new(&d.path), dir.path().join("dev").join("hidraw3"));
        // Numeric order, not text order: 3 before 12.
        assert!(list[1].path.ends_with("hidraw12"));
        assert_eq!((list[1].usage_page, list[1].usage), (0, 0));
    }

    #[test]
    fn no_hidraw_class_is_an_empty_list_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(backend(dir.path()).enumerate().unwrap().is_empty());
    }

    #[test]
    fn hostile_descriptors_and_uevents_do_not_panic() {
        let mut seed = 0x1234_5678_u32;
        for len in 0..200 {
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let _ = top_level_usage(&bytes);
        }
        // A long item claiming more data than exists, and a truncated short item.
        assert_eq!(top_level_usage(&[0xFE, 0xFF, 0x00, 0x01]), (0, 0));
        assert_eq!(top_level_usage(&[0x06, 0x00]), (0, 0));
        // A 4-byte usage carries its page.
        assert_eq!(top_level_usage(&[0x0B, 0x02, 0x00, 0x0C, 0x00]), (0x0C, 2));
        let u = parse_uevent("HID_ID=zz:1:2\nHID_ID=0003:1\n\u{0}\n=\nHID_NAME");
        assert_eq!(u, Uevent::default());
    }

    #[test]
    fn open_refuses_anything_but_listed_nodes() {
        let dir = tempfile::tempdir().unwrap();
        fake_device(dir.path(), "hidraw0", UEVENT, &[]);
        std::fs::write(dir.path().join("secret.txt"), "x").unwrap();
        let b = backend(dir.path());
        let secret = dir.path().join("secret.txt");
        assert!(b.open(secret.to_str().unwrap()).is_err());
        // The right file name in the wrong folder.
        let elsewhere = dir.path().join("hidraw0");
        std::fs::write(&elsewhere, "x").unwrap();
        assert!(b.open(elsewhere.to_str().unwrap()).is_err());
        assert!(b.open("../hidraw0").is_err());
    }

    fn wait_read(h: &mut dyn HidHandle) -> Result<Vec<u8>, HidError> {
        let mut buf = [0u8; 64];
        let start = Instant::now();
        loop {
            match h.read(&mut buf, 20)? {
                0 if start.elapsed() < Duration::from_secs(10) => {}
                0 => return Err(HidError("timed out".into())),
                n => return Ok(buf[..n].to_vec()),
            }
        }
    }

    #[test]
    fn reports_arrive_through_the_reader_thread_and_end_of_input_is_a_lost_device() {
        let dir = tempfile::tempdir().unwrap();
        fake_device(dir.path(), "hidraw0", UEVENT, &[]);
        // A plain file stands in for the node: one read returns its content, then end of file,
        // which the backend treats like the device going away.
        let node = dir.path().join("dev").join("hidraw0");
        std::fs::write(&node, [7u8, 1, 2, 3]).unwrap();
        let b = backend(dir.path());
        let mut h = b.open(node.to_str().unwrap()).unwrap();
        assert_eq!(wait_read(h.as_mut()).unwrap(), vec![7, 1, 2, 3]);
        let lost = wait_read(h.as_mut()).unwrap_err();
        assert!(!lost.0.is_empty());
        // And it stays lost.
        assert!(wait_read(h.as_mut()).is_err());
    }

    #[test]
    fn missing_node_is_reported_as_unplugged() {
        let dir = tempfile::tempdir().unwrap();
        fake_device(dir.path(), "hidraw0", UEVENT, &[]);
        let node = dir.path().join("dev").join("hidraw0");
        let err = backend(dir.path()).open(node.to_str().unwrap()).err().unwrap();
        assert!(err.0.contains("unplugged"), "{err}");
    }

    #[test]
    fn writes_add_the_zero_id_only_for_unnumbered_reports() {
        let dir = tempfile::tempdir().unwrap();
        fake_device(dir.path(), "hidraw0", UEVENT, &[]);
        let node = dir.path().join("dev").join("hidraw0");
        std::fs::write(&node, [0u8; 0]).unwrap();
        let b = backend(dir.path());
        let mut h = b.open(node.to_str().unwrap()).unwrap();
        h.write(&OutReport { id: 2, data: vec![2, 0xAA, 0xBB] }).unwrap();
        assert_eq!(std::fs::read(&node).unwrap(), vec![2, 0xAA, 0xBB]);
        h.write(&OutReport { id: 0, data: vec![0xCC] }).unwrap();
        // A plain file keeps appending where the first write ended; the unnumbered report got its 0.
        assert_eq!(std::fs::read(&node).unwrap(), vec![2, 0xAA, 0xBB, 0, 0xCC]);
        assert!(h.write(&OutReport { id: 0, data: vec![] }).is_err());
        assert!(h.write(&OutReport { id: 0, data: vec![0; MAX_REPORT] }).is_err());
    }

    #[test]
    fn permission_errors_point_to_the_udev_rule() {
        let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let msg = io_error("opening", Path::new("/dev/hidraw5"), &e).0;
        assert!(msg.contains("udev") && msg.contains("70-djcraft-hid.rules.example"), "{msg}");
    }
}
