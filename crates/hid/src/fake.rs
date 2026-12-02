//! An in-memory backend for tests: devices are plugged and unplugged by the test, input reports
//! are pushed into a queue and written reports are recorded.

use crate::backend::{DeviceInfo, HidBackend, HidError, HidHandle, OutReport};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

struct FakeDevice {
    info: DeviceInfo,
    epoch: u64,
    inbox: VecDeque<Vec<u8>>,
    writes: Vec<OutReport>,
    opens: usize,
}

#[derive(Default)]
struct State {
    devices: Vec<FakeDevice>,
    next_epoch: u64,
    fail_open: bool,
    fail_enumerate: bool,
    fail_writes: bool,
}

/// Shared handle to the fake bus; clone it freely.
#[derive(Clone, Default)]
pub struct FakeBackend {
    state: Arc<Mutex<State>>,
}

impl FakeBackend {
    /// An empty bus.
    pub fn new() -> Self {
        Self::default()
    }

    /// Plug a device in (replacing one with the same path).
    pub fn plug(&self, info: DeviceInfo) {
        let mut s = self.state.lock();
        s.devices.retain(|d| d.info.path != info.path);
        s.next_epoch += 1;
        let epoch = s.next_epoch;
        s.devices.push(FakeDevice { info, epoch, inbox: VecDeque::new(), writes: Vec::new(), opens: 0 });
    }

    /// Unplug the device at `path`; open handles start failing.
    pub fn unplug(&self, path: &str) {
        self.state.lock().devices.retain(|d| d.info.path != path);
    }

    /// Queue an input report as if the device had sent it.
    pub fn push_report(&self, path: &str, data: &[u8]) {
        if let Some(d) = self.state.lock().devices.iter_mut().find(|d| d.info.path == path) {
            d.inbox.push_back(data.to_vec());
        }
    }

    /// Reports written to the device since the last call.
    pub fn take_writes(&self, path: &str) -> Vec<OutReport> {
        match self.state.lock().devices.iter_mut().find(|d| d.info.path == path) {
            Some(d) => std::mem::take(&mut d.writes),
            None => Vec::new(),
        }
    }

    /// How many times the device was opened (reconnects show up here).
    pub fn open_count(&self, path: &str) -> usize {
        self.state.lock().devices.iter().find(|d| d.info.path == path).map_or(0, |d| d.opens)
    }

    /// Make `open` fail (permission problems).
    pub fn set_fail_open(&self, fail: bool) {
        self.state.lock().fail_open = fail;
    }

    /// Make `enumerate` fail.
    pub fn set_fail_enumerate(&self, fail: bool) {
        self.state.lock().fail_enumerate = fail;
    }

    /// Make writes fail (a device that has no output endpoint).
    pub fn set_fail_writes(&self, fail: bool) {
        self.state.lock().fail_writes = fail;
    }
}

impl HidBackend for FakeBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HidError> {
        let s = self.state.lock();
        if s.fail_enumerate {
            return Err(HidError("enumeration failed".into()));
        }
        Ok(s.devices.iter().map(|d| d.info.clone()).collect())
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidHandle>, HidError> {
        let mut s = self.state.lock();
        if s.fail_open {
            return Err(HidError("permission denied".into()));
        }
        let d = s
            .devices
            .iter_mut()
            .find(|d| d.info.path == path)
            .ok_or_else(|| HidError("no such device".into()))?;
        d.opens += 1;
        Ok(Box::new(FakeHandle { state: self.state.clone(), path: path.into(), epoch: d.epoch }))
    }
}

struct FakeHandle {
    state: Arc<Mutex<State>>,
    path: String,
    epoch: u64,
}

impl FakeHandle {
    fn with<T>(&self, f: impl FnOnce(&mut FakeDevice, &State) -> T) -> Result<T, HidError> {
        let mut s = self.state.lock();
        let snapshot = State { fail_writes: s.fail_writes, ..State::default() };
        let d = s
            .devices
            .iter_mut()
            .find(|d| d.info.path == self.path && d.epoch == self.epoch)
            .ok_or_else(|| HidError("device disconnected".into()))?;
        Ok(f(d, &snapshot))
    }
}

impl HidHandle for FakeHandle {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, HidError> {
        let got = self.with(|d, _| d.inbox.pop_front())?;
        match got {
            Some(r) => {
                let n = r.len().min(buf.len());
                if let (Some(dst), Some(src)) = (buf.get_mut(..n), r.get(..n)) {
                    dst.copy_from_slice(src);
                }
                Ok(n)
            }
            None => {
                std::thread::sleep(Duration::from_millis(timeout_ms.clamp(0, 2) as u64));
                Ok(0)
            }
        }
    }

    fn write(&mut self, report: &OutReport) -> Result<(), HidError> {
        let ok = self.with(|d, s| {
            if s.fail_writes {
                false
            } else {
                d.writes.push(report.clone());
                true
            }
        })?;
        if ok {
            Ok(())
        } else {
            Err(HidError("write failed".into()))
        }
    }
}

/// A convenient device description for tests.
pub fn test_device(path: &str, vendor_id: u16, product_id: u16, product: &str) -> DeviceInfo {
    DeviceInfo {
        path: path.into(),
        vendor_id,
        product_id,
        product: product.into(),
        usage_page: 0xFF00,
        usage: 1,
        interface: 0,
        ..Default::default()
    }
}
