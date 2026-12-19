//! Extract EXIF for independent verification. kamadak-exif does not parse
//! JPEG XL containers, but can parse their embedded TIFF payload.
use std::io::{self, Read, Seek, SeekFrom};

pub const SIGNATURE: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";

fn u32_be(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

pub fn exif(input: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    let end = input.seek(SeekFrom::End(0))?;
    let mut pos = SIGNATURE.len() as u64;
    while pos < end {
        input.seek(SeekFrom::Start(pos))?;
        let size = u32_be(input)?;
        let mut kind = [0; 4];
        input.read_exact(&mut kind)?;
        let length = match size {
            0 => end - pos,
            1 => {
                let mut extended = [0; 8];
                input.read_exact(&mut extended)?;
                u64::from_be_bytes(extended)
            }
            _ => u64::from(size),
        };
        let header = if size == 1 { 16 } else { 8 };
        if length < header || length > end - pos {
            return Err(io::Error::other("invalid JPEG XL box length"));
        }
        pos += length;
        let mut payload = input.take(length - header);
        let mut data = Vec::new();
        match &kind {
            b"Exif" => {
                payload.read_to_end(&mut data)?;
            }
            b"brob" => {
                payload.read_exact(&mut kind)?;
                if &kind != b"Exif" {
                    continue;
                }
                // Bound expansion of a compressed metadata box.
                const MAX_BYTES: u64 = 64 * 1024 * 1024;
                brotli::Decompressor::new(payload, 4096)
                    .take(MAX_BYTES + 1)
                    .read_to_end(&mut data)?;
                if data.len() as u64 > MAX_BYTES {
                    return Err(io::Error::other("JPEG XL EXIF exceeds decompression limit"));
                }
            }
            _ => continue,
        }
        let offset = u32_be(&mut &data[..])?;
        let start = 4 + u64::from(offset);
        if start >= data.len() as u64 {
            return Err(io::Error::other("invalid JPEG XL EXIF offset"));
        }
        data.drain(..start as usize);
        return Ok(Some(data));
    }
    Ok(None)
}
