//! Preserve image chunks byte-for-byte. In little_exif 0.6.23 the VP8L
//! conversion swaps dimensions and replacing EXIF can overwrite the prior
//! chunk's tail. Use its EXIF encoder but assemble the RIFF container here.
use little_exif::{filetype::FileExtension, metadata::Metadata};

pub fn update(bytes: &[u8], metadata: &Metadata) -> Result<Vec<u8>, String> {
    let exif = metadata
        .as_u8_vec(FileExtension::WEBP)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(bytes.len() + exif.len() + 18);
    let mut chunks = bytes.get(12..).ok_or("missing WebP header")?;
    out.extend_from_slice(&bytes[..12]);
    match chunks.get(..4) {
        Some(b"VP8L") => {
            let Some([0x2f, a, b, c, d]) = chunks.get(8..13) else {
                return Err("invalid lossless WebP header".into());
            };
            // VP8L packs width-1, height-1 and alpha into 14, 14 and 1 bits.
            let bits = u32::from_le_bytes([*a, *b, *c, *d]);
            out.extend_from_slice(b"VP8X\x0a\0\0\0");
            out.extend_from_slice(&[(((bits >> 28) & 1) << 4) as u8, 0, 0, 0]);
            out.extend_from_slice(&(bits & 0x3fff).to_le_bytes()[..3]);
            out.extend_from_slice(&((bits >> 14) & 0x3fff).to_le_bytes()[..3]);
        }
        Some(b"VP8X") if chunks.get(4..8) == Some(&10u32.to_le_bytes()) => {}
        _ => return Err("expected a lossless or extended WebP image".into()),
    }
    let mut inserted = false;
    while !chunks.is_empty() {
        let header = chunks.get(..8).ok_or("truncated WebP chunk header")?;
        let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let padded = size
            .checked_add(8 + size % 2)
            .ok_or("WebP chunk size overflow")?;
        let chunk = chunks.get(..padded).ok_or("truncated WebP chunk")?;
        if &header[..4] == b"XMP " && !inserted {
            out.extend_from_slice(&exif);
            inserted = true;
        }
        if &header[..4] != b"EXIF" {
            out.extend_from_slice(chunk);
        }
        chunks = &chunks[padded..];
    }
    if !inserted {
        out.extend_from_slice(&exif);
    }
    out[20] |= 0x08;
    let size = u32::try_from(out.len() - 8).map_err(|_| "WebP exceeds RIFF size limit")?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(out)
}
