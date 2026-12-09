//! Bounds-checked access to a bit field inside a report.
//!
//! Offsets always index the report exactly as the OS delivers it (so for a numbered report byte
//! 0 is the report id). A field is either a sub-byte field (`bits <= 8`, inside one byte,
//! `bit` = position of its least significant bit) or a multi-byte field (`bits` 9..=32, starting
//! at bit 0 of its first byte, `endian` giving the byte order; bits above `bits` are ignored).

use serde::{Deserialize, Serialize};

/// Widest field supported, in bits.
pub const MAX_BITS: u8 = 32;

/// Byte order of a multi-byte field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Endian {
    /// Least significant byte first.
    #[default]
    Little,
    /// Most significant byte first.
    Big,
}

/// Location and encoding of a value inside a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    /// Report id the field belongs to; `None` matches any report. When set, byte 0 of the
    /// report must equal it.
    pub report: Option<u8>,
    /// Byte offset of the first byte.
    pub byte: usize,
    /// Bit offset inside the first byte (sub-byte fields only).
    pub bit: u8,
    /// Width in bits, 1..=32.
    pub bits: u8,
    /// Sign-extend the value.
    pub signed: bool,
    /// Byte order of multi-byte fields.
    pub endian: Endian,
}

impl Field {
    /// Check the geometry. Offsets are capped so a hostile mapping file cannot ask for absurd
    /// buffer sizes.
    pub fn validate(&self) -> Result<(), String> {
        if self.bits == 0 || self.bits > MAX_BITS {
            return Err(format!("bits must be 1..={MAX_BITS}, got {}", self.bits));
        }
        if self.byte >= crate::backend::MAX_REPORT {
            return Err(format!(
                "byte offset {} is beyond the {} byte report limit",
                self.byte,
                crate::backend::MAX_REPORT
            ));
        }
        if self.bits <= 8 {
            if u32::from(self.bit) + u32::from(self.bits) > 8 {
                return Err(format!("bit {} + bits {} does not fit in one byte", self.bit, self.bits));
            }
        } else if self.bit != 0 {
            return Err("bit must be 0 for fields wider than 8 bits".into());
        }
        Ok(())
    }

    /// Number of bytes the field occupies.
    pub fn byte_len(&self) -> usize {
        usize::from(self.bits).div_ceil(8).max(1)
    }

    /// Largest unsigned raw value.
    pub fn mask(&self) -> u64 {
        (1u64 << self.bits) - 1
    }

    /// Whether `report` is a report this field can be read from (its id matches).
    pub fn matches_id(&self, report: &[u8]) -> bool {
        match self.report {
            Some(id) => report.first() == Some(&id),
            None => true,
        }
    }

    /// Raw unsigned value (before sign extension), or `None` when the report has another id
    /// or is too short.
    pub fn extract_raw(&self, report: &[u8]) -> Option<u64> {
        if !self.matches_id(report) || self.bits == 0 || self.bits > MAX_BITS {
            return None;
        }
        let end = self.byte.checked_add(self.byte_len())?;
        let bytes = report.get(self.byte..end)?;
        if self.bits <= 8 {
            if u32::from(self.bit) + u32::from(self.bits) > 8 {
                return None;
            }
            return Some(u64::from(*bytes.first()? >> self.bit) & self.mask());
        }
        if self.bit != 0 {
            return None;
        }
        let v = match self.endian {
            Endian::Little => bytes.iter().rev().fold(0u64, |a, b| (a << 8) | u64::from(*b)),
            Endian::Big => bytes.iter().fold(0u64, |a, b| (a << 8) | u64::from(*b)),
        };
        Some(v & self.mask())
    }

    /// Value with sign extension applied when `signed`.
    pub fn extract(&self, report: &[u8]) -> Option<i64> {
        let raw = self.extract_raw(report)?;
        Some(if self.signed { sign_extend(raw, self.bits) } else { raw as i64 })
    }

    /// Write `value` (masked to the field width) into `buf`, leaving every other bit alone.
    /// Returns `false` when the field does not fit in `buf`.
    pub fn insert(&self, buf: &mut [u8], value: u64) -> bool {
        if self.bits == 0 || self.bits > MAX_BITS {
            return false;
        }
        let Some(end) = self.byte.checked_add(self.byte_len()) else { return false };
        let Some(bytes) = buf.get_mut(self.byte..end) else { return false };
        let value = value & self.mask();
        if self.bits <= 8 {
            if u32::from(self.bit) + u32::from(self.bits) > 8 {
                return false;
            }
            let Some(b) = bytes.first_mut() else { return false };
            let m = (self.mask() as u8) << self.bit;
            *b = (*b & !m) | ((value as u8) << self.bit & m);
            return true;
        }
        if self.bit != 0 {
            return false;
        }
        let n = bytes.len();
        // Keep the bits of the last (partially used) byte that the field does not cover.
        let top_mask: u8 = match self.bits % 8 {
            0 => 0xFF,
            r => (1u8 << r) - 1,
        };
        for i in 0..n {
            // Index of this byte counted from the least significant end.
            let k = match self.endian {
                Endian::Little => i,
                Endian::Big => n - 1 - i,
            };
            let part = ((value >> (8 * k)) & 0xFF) as u8;
            let keep_mask = if k == n - 1 { top_mask } else { 0xFF };
            let Some(b) = bytes.get_mut(i) else { return false };
            *b = (*b & !keep_mask) | (part & keep_mask);
        }
        true
    }
}

/// Sign-extend the low `bits` bits of `raw`.
pub fn sign_extend(raw: u64, bits: u8) -> i64 {
    let shift = 64 - u32::from(bits.clamp(1, 64));
    ((raw << shift) as i64) >> shift
}

/// Difference `new - old` of two `bits`-wide wrapping counters, as the shortest signed step
/// (a counter that goes 254 -> 2 on 8 bits moved +4).
pub fn wrapped_delta(old: u64, new: u64, bits: u8) -> i64 {
    let bits = bits.clamp(1, MAX_BITS);
    let modulus = 1i64 << bits;
    let mut d = (new as i64 - old as i64).rem_euclid(modulus);
    if d >= modulus / 2 {
        d -= modulus;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(byte: usize, bit: u8, bits: u8) -> Field {
        Field { report: None, byte, bit, bits, signed: false, endian: Endian::Little }
    }

    #[test]
    fn sub_byte_fields_read_their_own_bits_only() {
        let r = [0b1010_0110u8];
        assert_eq!(f(0, 1, 2).extract(&r), Some(0b11));
        assert_eq!(f(0, 0, 1).extract(&r), Some(0));
        assert_eq!(f(0, 7, 1).extract(&r), Some(1));
        assert_eq!(f(0, 4, 4).extract(&r), Some(0b1010));
    }

    #[test]
    fn multi_byte_fields_respect_endianness_and_width() {
        let r = [0x01u8, 0x34, 0x12, 0xFF];
        assert_eq!(f(1, 0, 16).extract(&r), Some(0x1234));
        let be = Field { endian: Endian::Big, ..f(1, 0, 16) };
        assert_eq!(be.extract(&r), Some(0x3412));
        // 14-bit little endian: the top two bits of the high byte are not part of the value.
        let r = [0xFFu8, 0xFF];
        assert_eq!(f(0, 0, 14).extract(&r), Some(0x3FFF));
    }

    #[test]
    fn short_or_foreign_reports_yield_none_not_a_panic() {
        assert_eq!(f(3, 0, 8).extract(&[1, 2, 3]), None);
        assert_eq!(f(2, 0, 16).extract(&[1, 2, 3]), None);
        assert_eq!(f(0, 0, 8).extract(&[]), None);
        assert_eq!(f(usize::MAX, 0, 16).extract(&[1, 2, 3]), None);
        let with_id = Field { report: Some(7), ..f(1, 0, 8) };
        assert_eq!(with_id.extract(&[6, 9]), None);
        assert_eq!(with_id.extract(&[7, 9]), Some(9));
        // Geometry that validation would reject also reads as None.
        assert_eq!(f(0, 7, 4).extract(&[0xFF]), None);
        assert_eq!(f(0, 3, 12).extract(&[0xFF, 0xFF]), None);
        assert_eq!(f(0, 0, 0).extract(&[0xFF]), None);
        assert_eq!(f(0, 0, 40).extract(&[0xFF; 8]), None);
    }

    #[test]
    fn signed_fields_extend() {
        let s = Field { signed: true, ..f(0, 0, 8) };
        assert_eq!(s.extract(&[0xFF]), Some(-1));
        assert_eq!(s.extract(&[0x7F]), Some(127));
        let s = Field { signed: true, ..f(0, 0, 12) };
        assert_eq!(s.extract(&[0x00, 0x08]), Some(-2048));
    }

    #[test]
    fn insert_touches_only_the_field() {
        let mut b = [0xFFu8, 0x00, 0xAA];
        assert!(f(1, 2, 3).insert(&mut b, 0b101));
        assert_eq!(b, [0xFF, 0b0001_0100, 0xAA]);
        assert!(f(0, 0, 4).insert(&mut b, 0));
        assert_eq!(b[0], 0xF0);
        // Wide field: extract returns what was inserted and the unused top bits survive.
        let mut b = [0u8, 0xC0, 0x00];
        assert!(f(1, 0, 14).insert(&mut b, 0x1234));
        assert_eq!(f(1, 0, 14).extract(&b), Some(0x1234));
        assert_eq!(b[2] & 0xC0, 0);
        let be = Field { endian: Endian::Big, ..f(0, 0, 16) };
        let mut b = [0u8; 2];
        assert!(be.insert(&mut b, 0xABCD));
        assert_eq!(b, [0xAB, 0xCD]);
        assert_eq!(be.extract(&b), Some(0xABCD));
        // Out of range: refused, buffer untouched.
        let mut b = [1u8];
        assert!(!f(1, 0, 8).insert(&mut b, 0xFF));
        assert!(!f(0, 0, 16).insert(&mut b, 0xFF));
        assert_eq!(b, [1]);
    }

    #[test]
    fn validation_rejects_impossible_geometry() {
        assert!(f(0, 0, 8).validate().is_ok());
        assert!(f(0, 0, 14).validate().is_ok());
        assert!(f(0, 7, 2).validate().is_err());
        assert!(f(0, 1, 16).validate().is_err());
        assert!(f(0, 0, 0).validate().is_err());
        assert!(f(0, 0, 33).validate().is_err());
        assert!(f(100_000, 0, 8).validate().is_err());
    }

    #[test]
    fn counter_deltas_take_the_short_way_round() {
        assert_eq!(wrapped_delta(254, 2, 8), 4);
        assert_eq!(wrapped_delta(2, 254, 8), -4);
        assert_eq!(wrapped_delta(10, 11, 8), 1);
        assert_eq!(wrapped_delta(0xFFFF, 0, 16), 1);
        assert_eq!(wrapped_delta(0, 0xFFFF, 16), -1);
        assert_eq!(wrapped_delta(5, 5, 8), 0);
    }
}
