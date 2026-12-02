//! The backend of operating systems without HID device access yet (Windows, macOS): it lists no
//! devices and says why, so nothing shows an empty list that looks like "no controller plugged in".

use crate::backend::{DeviceInfo, HidBackend, HidError, HidHandle};

/// What every caller shows when the operating system has no HID backend.
pub const UNSUPPORTED_MESSAGE: &str = "HID controllers are not supported on this operating system yet";

/// A backend that fails every call with [`UNSUPPORTED_MESSAGE`].
#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedBackend;

impl HidBackend for UnsupportedBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HidError> {
        Err(HidError(UNSUPPORTED_MESSAGE.into()))
    }

    fn open(&self, _path: &str) -> Result<Box<dyn HidHandle>, HidError> {
        Err(HidError(UNSUPPORTED_MESSAGE.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_is_an_error_naming_the_reason() {
        let e = UnsupportedBackend.enumerate().unwrap_err();
        assert!(e.0.contains("not supported on this operating system"));
        assert!(UnsupportedBackend.open("x").is_err());
    }
}
