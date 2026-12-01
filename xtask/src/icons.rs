//! Icon containers for the packaging, built from PNG renderings of `assets/icon.svg`
//! (`packaging/icons.sh` renders them):
//!
//! * `cargo xtask ico <out.ico> <in.png>…`: a Windows `.ico`. Vista and later read PNG-compressed
//!   entries, so each PNG is stored as is; 256 px is written as 0, per the ICO format.
//! * `cargo xtask icns <out.icns> <in.png>…`: a macOS `.icns`, so it can be written on any OS
//!   (`iconutil` exists only on macOS). Each PNG is stored under the type code for its pixel size.
//!
//! The ICO writer is adapted from storytold/soundcraft `xtask/src/ico.rs` (MIT OR Apache-2.0).

use std::path::Path;

/// Width and height from a PNG's IHDR chunk.
pub fn png_size(png: &[u8]) -> Result<(u32, u32), String> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let header = |range: std::ops::Range<usize>| png.get(range).ok_or("not a PNG file");
    if header(0..8)? != SIG || header(12..16)? != b"IHDR" {
        return Err("not a PNG file".into());
    }
    let be = |at: usize| -> Result<u32, String> {
        let b = header(at..at + 4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    Ok((be(16)?, be(20)?))
}

fn square(png: &[u8]) -> Result<u32, String> {
    let (w, h) = png_size(png)?;
    if w != h || w == 0 {
        return Err(format!("icon images must be square, got {w}x{h}"));
    }
    Ok(w)
}

fn u32_len(len: usize) -> Result<u32, String> {
    u32::try_from(len).map_err(|_| "icon file larger than 4 GiB".to_string())
}

/// An ICO file holding `pngs`, which must be square and at most 256 px.
pub fn pack_ico(pngs: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(pngs.len()).map_err(|_| "too many images".to_string())?;
    if count == 0 {
        return Err("need at least one PNG".into());
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * pngs.len();
    for png in pngs {
        let w = square(png)?;
        let dim = match w {
            256 => 0,
            1..=255 => w as u8,
            _ => return Err(format!("ICO images must be at most 256 px, got {w}")),
        };
        out.extend_from_slice(&[dim, dim, 0, 0]); // width, height, palette size, reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&u32_len(png.len())?.to_le_bytes());
        out.extend_from_slice(&u32_len(offset)?.to_le_bytes());
        offset += png.len();
    }
    for png in pngs {
        out.extend_from_slice(png);
    }
    Ok(out)
}

/// The ICNS type codes that hold a PNG of each pixel size. 32, 64, 256 and 512 px each serve two
/// slots: the 1x icon of that size and the 2x (Retina) icon of half that size.
fn icns_types(size: u32) -> &'static [&'static [u8; 4]] {
    match size {
        16 => &[b"icp4"],
        32 => &[b"icp5", b"ic11"],
        64 => &[b"icp6", b"ic12"],
        128 => &[b"ic07"],
        256 => &[b"ic08", b"ic13"],
        512 => &[b"ic09", b"ic14"],
        1024 => &[b"ic10"],
        _ => &[],
    }
}

/// An ICNS file holding `pngs`; each must be square with a size ICNS stores as PNG (16, 32, 64,
/// 128, 256, 512 or 1024 px).
pub fn pack_icns(pngs: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if pngs.is_empty() {
        return Err("need at least one PNG".into());
    }
    let mut body = Vec::new();
    for png in pngs {
        let size = square(png)?;
        let types = icns_types(size);
        if types.is_empty() {
            return Err(format!("ICNS has no PNG slot for {size} px"));
        }
        for kind in types {
            body.extend_from_slice(*kind);
            body.extend_from_slice(&u32_len(png.len() + 8)?.to_be_bytes());
            body.extend_from_slice(png);
        }
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&u32_len(body.len() + 8)?.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// `cargo xtask ico|icns <out> <in.png>…`; `args` are the words after the task name.
pub fn run(kind: &str, args: &[String]) -> Result<(), String> {
    let [out, inputs @ ..] = args else {
        return Err(format!("usage: cargo xtask {kind} <out.{kind}> <in.png>…"));
    };
    let pngs = inputs
        .iter()
        .map(|p| std::fs::read(p).map_err(|e| format!("read {p}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = if kind == "icns" { pack_icns(&pngs)? } else { pack_ico(&pngs)? };
    std::fs::write(Path::new(out), &bytes).map_err(|e| format!("write {out}: {e}"))?;
    println!("{out}: {} images, {} bytes", pngs.len(), bytes.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_png(size: u32) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        v.extend_from_slice(&size.to_be_bytes());
        v.extend_from_slice(&size.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0, 1, 2, 3, 4]);
        v
    }

    #[test]
    fn ico_directory_points_at_each_payload() {
        let a = fake_png(16);
        let b = fake_png(256);
        let ico = pack_ico(&[a.clone(), b.clone()]).unwrap();
        // Entry 1 starts right after entry 0's payload, and 256 px is stored as 0.
        let offset =
            |entry: usize| u32::from_le_bytes(ico[18 + entry * 16..22 + entry * 16].try_into().unwrap());
        assert_eq!(offset(1), offset(0) + a.len() as u32);
        assert_eq!(&ico[22..24], &[0, 0]);
        assert_eq!(&ico[offset(1) as usize..], &b[..]);
    }

    #[test]
    fn icns_length_fields_add_up() {
        let pngs = [fake_png(16), fake_png(512), fake_png(1024)];
        let icns = pack_icns(&pngs).unwrap();
        assert_eq!(u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize, icns.len());
        // Walking the entries by their lengths lands exactly on the end of the file.
        let mut at = 8;
        let mut entries = 0;
        while at < icns.len() {
            at += u32::from_be_bytes(icns[at + 4..at + 8].try_into().unwrap()) as usize;
            entries += 1;
        }
        assert_eq!(at, icns.len());
        assert!(entries > pngs.len(), "512 px fills both the 1x and the 2x slot");
    }

    #[test]
    fn rejects_bad_input() {
        assert!(pack_ico(&[]).is_err());
        assert!(pack_ico(&[fake_png(512)]).is_err());
        assert!(pack_ico(&[b"GIF89a".to_vec()]).is_err());
        assert!(pack_icns(&[fake_png(48)]).is_err());
        assert!(png_size(b"\x89PNG").is_err());
    }
}
