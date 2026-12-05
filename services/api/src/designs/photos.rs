//! Capture photos (`photos-to-cad.md`, "Photo rules"): checked from the
//! JPEG header (format, the long edge 1600–8192 px), and location fields
//! the app missed removed before storing: the Exif GPS directory emptied in
//! place, any XMP segment dropped. Nothing else in the file changes.

/// The largest photo: 20 MiB.
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
/// The long edge's bounds.
pub const LONG_EDGE: std::ops::RangeInclusive<u32> = 1600..=8192;

const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EXIF: &[u8] = b"Exif\0\0";

/// A photo's size in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// Check a JPEG and clean its location fields. Returns the bytes to store
/// and the photo's size, or why it is not a usable photo.
pub fn check(bytes: &[u8]) -> Result<(Vec<u8>, Size), &'static str> {
    if bytes.len() < 4 || bytes[0..2] != [0xFF, 0xD8] {
        return Err("the photo is not a JPEG");
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[0..2]);
    let mut size = None;
    let mut i = 2;
    loop {
        if i + 4 > bytes.len() || bytes[i] != 0xFF {
            return Err("the JPEG header is damaged");
        }
        let marker = bytes[i + 1];
        if marker == 0xD9 {
            return Err("the JPEG has no image");
        }
        if marker == 0xFF {
            // Fill byte.
            out.push(0xFF);
            i += 1;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]));
        if len < 2 || i + 2 + len > bytes.len() {
            return Err("the JPEG header is damaged");
        }
        let body = &bytes[i + 4..i + 2 + len];
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            if body.len() < 5 {
                return Err("the JPEG header is damaged");
            }
            let height = u32::from(u16::from_be_bytes([body[1], body[2]]));
            let width = u32::from(u16::from_be_bytes([body[3], body[4]]));
            size = Some(Size { width, height });
        }
        if marker == 0xE1 && body.starts_with(XMP) {
            // Dropped: XMP can carry location.
        } else if marker == 0xE1 && body.starts_with(EXIF) {
            let start = out.len();
            out.extend_from_slice(&bytes[i..i + 2 + len]);
            empty_gps(&mut out[start + 4 + EXIF.len()..]);
        } else {
            out.extend_from_slice(&bytes[i..i + 2 + len]);
        }
        i += 2 + len;
        if marker == 0xDA {
            // Start of scan: the image data follows, as it is.
            out.extend_from_slice(&bytes[i..]);
            break;
        }
    }
    let size = size.ok_or("the JPEG has no frame header")?;
    if !LONG_EDGE.contains(&size.width.max(size.height)) {
        return Err("the photo's long edge must be 1600 to 8192 px");
    }
    Ok((out, size))
}

/// Empty the GPS directory of the TIFF structure in `tiff` in place: its
/// entry count becomes 0 and its entries are zeroed. A structure it cannot
/// read is left alone.
fn empty_gps(tiff: &mut [u8]) {
    let big = match tiff.get(0..2) {
        Some(b"MM") => true,
        Some(b"II") => false,
        _ => return,
    };
    let u16_at = |t: &[u8], at: usize| -> Option<usize> {
        let b = t.get(at..at + 2)?;
        Some(usize::from(if big {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        }))
    };
    let u32_at = |t: &[u8], at: usize| -> Option<usize> {
        let b = t.get(at..at + 4)?;
        let v = if big {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        };
        usize::try_from(v).ok()
    };
    let Some(ifd0) = u32_at(tiff, 4) else {
        return;
    };
    let Some(count) = u16_at(tiff, ifd0) else {
        return;
    };
    let gps = (0..count).find_map(|n| {
        let entry = ifd0 + 2 + n * 12;
        (u16_at(tiff, entry)? == 0x8825)
            .then(|| u32_at(tiff, entry + 8))
            .flatten()
    });
    let Some(gps) = gps else {
        return;
    };
    let Some(n) = u16_at(tiff, gps) else {
        return;
    };
    let end = gps + 2 + n * 12;
    if end > tiff.len() {
        return;
    }
    tiff[gps..end].fill(0);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal JPEG header: an Exif segment with a GPS directory holding
    /// one entry, an XMP segment, a frame header and an empty scan.
    pub fn jpeg(width: u16, height: u16, seed: u8) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        // IFD0: one entry, the GPS pointer to offset 26.
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x8825u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&26u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        // GPS IFD: one entry (latitude ref "N").
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&2u32.to_le_bytes());
        tiff.extend_from_slice(b"N\0\0\0");
        let mut app1 = EXIF.to_vec();
        app1.extend_from_slice(&tiff);
        let xmp = [XMP, b"<x:xmpmeta>gps</x:xmpmeta>".as_slice()].concat();
        let mut out = vec![0xFF, 0xD8];
        for (marker, body) in [(0xE1u8, app1), (0xE1, xmp)] {
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
            out.extend_from_slice(&body);
        }
        let mut sof = vec![8];
        sof.extend_from_slice(&height.to_be_bytes());
        sof.extend_from_slice(&width.to_be_bytes());
        sof.extend_from_slice(&[1, 1, 0x11, 0]);
        out.extend_from_slice(&[0xFF, 0xC0]);
        out.extend_from_slice(&((sof.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&sof);
        out.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 0x3F, 0]);
        out.extend_from_slice(&[seed, 0x12, 0x34, 0xFF, 0xD9]);
        out
    }

    #[test]
    fn photo_header_checked_and_location_removed() {
        let photo = jpeg(4000, 3000, 1);
        let (clean, size) = check(&photo).unwrap();
        assert_eq!(
            size,
            Size {
                width: 4000,
                height: 3000
            }
        );
        // The XMP segment is gone, the GPS entry zeroed, the rest kept.
        assert!(!clean.windows(XMP.len()).any(|w| w == XMP));
        assert!(!clean.windows(4).any(|w| w == b"N\0\0\0"));
        assert!(clean.ends_with(&[1, 0x12, 0x34, 0xFF, 0xD9]));
        assert_eq!(check(&clean).unwrap().1, size);
    }

    #[test]
    fn bad_photos_refused() {
        assert!(check(b"not a jpeg").is_err());
        assert!(check(&jpeg(1200, 900, 1)).is_err(), "too small");
        assert!(check(&jpeg(9000, 100, 1)).is_err(), "too large");
        let mut cut = jpeg(4000, 3000, 1);
        cut.truncate(30);
        assert!(check(&cut).is_err());
    }
}
