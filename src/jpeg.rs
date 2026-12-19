//! Edit the primary JPEG's EXIF segment without re-encoding any image data.
use super::*;
use std::ops::Range;

const EXIF: &[u8] = b"Exif\0\0";

#[derive(Default)]
struct Header {
    exif: Option<Range<usize>>,
    mpf: Option<Range<usize>>,
    insert_at: usize,
}

impl Header {
    // Only inspect markers. APP signatures inside profiles, thumbnails or
    // entropy-coded data are not segments of the primary image.
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        if !bytes.starts_with(&[0xff, 0xd8]) {
            return Err("invalid JPEG signature".into());
        }
        let mut header = Self {
            insert_at: 2,
            ..Self::default()
        };
        let mut pos = 2;
        loop {
            if bytes.get(pos) != Some(&0xff) {
                return Err("missing JPEG marker".into());
            }
            while bytes.get(pos) == Some(&0xff) {
                pos += 1;
            }
            let start = pos - 1;
            let marker = *bytes.get(pos).ok_or("truncated JPEG marker")?;
            pos += 1;
            match marker {
                0xd9 | 0xda => return Ok(header),
                0x01 | 0xd0..=0xd7 => continue,
                0x00 | 0xd8 => return Err("invalid JPEG header marker".into()),
                _ => {}
            }
            let size = bytes
                .get(pos..pos + 2)
                .ok_or("missing JPEG segment length")?;
            let end = pos + usize::from(u16::from_be_bytes([size[0], size[1]]));
            let payload = bytes
                .get(pos + 2..end)
                .ok_or("invalid JPEG segment length")?;
            // A JFIF header and its extensions stay immediately after SOI.
            if marker == 0xe0 && start == header.insert_at {
                header.insert_at = end;
            }
            if marker == 0xe1
                && payload.starts_with(EXIF)
                && header.exif.replace(start..end).is_some()
            {
                return Err("cannot safely edit multiple JPEG EXIF segments".into());
            }
            if marker == 0xe2
                && payload.starts_with(b"MPF\0")
                && header.mpf.replace(pos + 6..end).is_some()
            {
                return Err("cannot safely edit multiple JPEG MPF indexes".into());
            }
            pos = end;
        }
    }

    fn read_exif(&self, bytes: &[u8]) -> Result<Exif, String> {
        let Some(range) = &self.exif else {
            return Ok(empty_exif());
        };
        Reader::new()
            .read_raw(bytes[range.start + 4 + EXIF.len()..range.end].to_vec())
            .map_err(|e| format!("invalid JPEG EXIF: {e}"))
    }
}

pub(super) struct Edit {
    original: Vec<u8>,
    header: Header,
    before: Exif,
}

pub(super) fn strip(path: &Path, dry_run: bool, verify: bool, mode: &StripMode) -> StripFileResult {
    let mut result = StripFileResult::default();
    let saved = Edit::prepare(path, Some(mode), &mut result).and_then(|(edit, metadata)| {
        edit.commit(path, &metadata, &[], Some(mode), result.stripped, dry_run)
    });
    match saved {
        Ok(()) => result.verified = verify && !dry_run,
        Err(error) => {
            result.errors.push(error);
            result.stripped = false;
            result.removed_tags = 0;
        }
    }
    result
}

impl Edit {
    pub(super) fn prepare(
        path: &Path,
        mode: Option<&StripMode>,
        result: &mut StripFileResult,
    ) -> Result<(Self, WritableMetadata), String> {
        let original = fs::read(path).map_err(|e| e.to_string())?;
        let header = Header::parse(&original)?;
        let before = header.read_exif(&original)?;
        let full = mode.is_some_and(StripMode::is_full_strip);
        let mut metadata = if full || header.exif.is_none() {
            WritableMetadata::new()
        } else {
            WritableMetadata::new_from_vec(&original, FileExtension::JPEG)
                .map_err(|e| format!("cannot read JPEG EXIF for editing: {e}"))?
        };
        if let Some(mode) = mode {
            let targets = strip_removal_targets(
                &before,
                mode,
                false,
                &mut result.warnings,
                &mut result.errors,
            );
            for target in targets {
                if target.group == ExifTagGroup::GENERIC
                    && target.tag_id == Tag::Orientation.number()
                    && let Some(field) = before.get_field(Tag::Orientation, exif::In::PRIMARY)
                {
                    if matches!(mode.removal_decision(field), StripRemovalDecision::Explicit) {
                        return Err(
                            "cannot remove JPEG Orientation: it controls image display".into()
                        );
                    }
                    if full {
                        let value = orientation(&before)?.ok_or("missing JPEG orientation")?;
                        metadata.set_tag(WritableExifTag::Orientation(vec![value]));
                    }
                    continue;
                }
                if !full {
                    metadata.remove_tag_by_hex_group(target.tag_id, target.group);
                }
                result.removed_tags += 1;
            }
            result.stripped = full || result.removed_tags != 0;
        }
        Ok((
            Self {
                original,
                header,
                before,
            },
            metadata,
        ))
    }

    pub(super) fn commit(
        self,
        path: &Path,
        metadata: &WritableMetadata,
        writes: &[WritableExifTag],
        mode: Option<&StripMode>,
        stripped: bool,
        dry_run: bool,
    ) -> Result<(), String> {
        if writes.is_empty() && !stripped {
            return Ok(());
        }
        let replacement = encode(metadata)?;
        let at = self.header.insert_at;
        let span = self.header.exif.clone().unwrap_or(at..at);
        let mut updated = Vec::with_capacity(self.original.len() - span.len() + replacement.len());
        updated.extend_from_slice(&self.original[..span.start]);
        updated.extend_from_slice(&replacement);
        updated.extend_from_slice(&self.original[span.end..]);

        let header = Header::parse(&updated)?;
        if let Some(old) = &self.header.mpf {
            let new = header.mpf.as_ref().ok_or("JPEG lost its MPF index")?;
            update_mpf(&self.original, old.clone(), &mut updated, new.start)?;
        }
        let after = header.read_exif(&updated)?;
        self.verify_fields(&after, writes, mode)?;
        if !dry_run && updated != self.original {
            save(path, &self.original, &updated)?;
        }
        Ok(())
    }

    fn verify_fields(
        &self,
        after: &Exif,
        writes: &[WritableExifTag],
        mode: Option<&StripMode>,
    ) -> Result<(), String> {
        let expected = writes.iter().find_map(|tag| match tag {
            WritableExifTag::Orientation(values) => values.first().copied(),
            _ => None,
        });
        let expected = match expected {
            Some(value) => Some(value),
            None => orientation(&self.before)?,
        };
        if orientation(after)? != expected {
            return Err("JPEG orientation changed unexpectedly".into());
        }
        let mut requested = HashSet::new();
        for tag in writes {
            let key = ExifTagKey::from_writable_tag(tag);
            let saved = after
                .fields()
                .find(|f| f.ifd_num == exif::In::PRIMARY && ExifTagKey::from_field(f) == key)
                .ok_or_else(|| format!("JPEG write lost requested tag 0x{:04X}", key.tag_id))?;
            if let WritableExifTag::ImageDescription(text) = tag
                && first_ascii_edit_value(&saved.value).as_ref() != Some(text)
            {
                return Err("JPEG ImageDescription did not round-trip".into());
            }
            requested.insert(key);
        }
        for field in after.fields() {
            if field.tag != Tag::Orientation
                && mode.is_some_and(|m| m.should_remove(field, false))
                && !requested.contains(&ExifTagKey::from_field(field))
            {
                return Err(format!("JPEG still contains {}", strip_tag_display(field)));
            }
        }
        for field in self.before.fields() {
            if field.tag == Tag::Orientation || requested.contains(&ExifTagKey::from_field(field)) {
                continue;
            }
            let remove = mode.is_some_and(|m| m.should_remove(field, false));
            if !remove && after.get_field(field.tag, field.ifd_num).is_none() {
                return Err(format!(
                    "JPEG verification failed for {}",
                    strip_tag_display(field)
                ));
            }
        }
        Ok(())
    }
}

// MP entries contain the absolute size of the primary JPEG and the offsets
// of secondary JPEGs relative to the MP TIFF header. These relative offsets
// change only when EXIF follows the index. All secondary images move together.
fn update_mpf(
    original: &[u8],
    range: Range<usize>,
    updated: &mut [u8],
    new_base: usize,
) -> Result<(), String> {
    let base = range.start;
    let index = &original[range];
    let endian = PreserveTiffEndian::from_header(index)?;
    if endian.read_u16_at(index, 2)? != 42 {
        return Err("unsupported JPEG MPF layout".into());
    }
    let dir = endian.read_u32_at(index, 4)? as usize;
    if !(8..index.len()).contains(&dir) {
        return Err("invalid JPEG MPF directory".into());
    }
    let count = usize::from(endian.read_u16_at(index, dir)?);
    let mut table = None;
    let mut images = None;
    for i in 0..count {
        let pos = dir + 2 + 12 * i;
        let tag = endian.read_u16_at(index, pos)?;
        let kind = endian.read_u16_at(index, pos + 2)?;
        let len = endian.read_u32_at(index, pos + 4)? as usize;
        let value = endian.read_u32_at(index, pos + 8)? as usize;
        match tag {
            0xb001 if kind == 4 && len == 1 && images.is_none() => images = Some(value),
            0xb002 if kind == 7 && table.is_none() => table = Some((value, len)),
            0xb001 | 0xb002 => return Err("invalid JPEG MPF entry".into()),
            _ => {}
        }
    }
    let (offset, size) = table.ok_or("JPEG MPF index has no image table")?;
    if offset < dir + 2 + 12 * count + 4
        || offset > index.len()
        || size > index.len() - offset
        || size == 0
        || size % 16 != 0
        || images != Some(size / 16)
    {
        return Err("invalid JPEG MPF image table".into());
    }
    let new_len = updated.len();
    let shift = |pos: usize| {
        new_len
            .checked_sub(original.len() - pos)
            .ok_or("invalid JPEG MPF position")
    };
    let mut primary_end = 0;
    for pos in (offset..offset + size).step_by(16) {
        let length = endian.read_u32_at(index, pos + 4)? as usize;
        let relative = endian.read_u32_at(index, pos + 8)? as usize;
        let start = if pos == offset {
            if relative != 0 || length < base + index.len() {
                return Err("invalid JPEG MPF primary image".into());
            }
            primary_end = length;
            0
        } else {
            base.checked_add(relative)
                .filter(|&p| p >= primary_end)
                .ok_or("invalid JPEG MPF image offset")?
        };
        let frame = original
            .get(start..)
            .and_then(|s| s.get(..length))
            .ok_or("truncated JPEG MPF image")?;
        if !frame.starts_with(&[0xff, 0xd8]) || !frame.ends_with(&[0xff, 0xd9]) {
            return Err("JPEG MPF index does not match image boundaries".into());
        }
        let (field, value) = if start == 0 {
            let end = shift(length)?;
            if end < new_base + index.len() || !updated[..end].ends_with(&[0xff, 0xd9]) {
                return Err("invalid JPEG MPF primary image boundary".into());
            }
            (4, end)
        } else {
            let moved = shift(start)?;
            if !updated[moved..].starts_with(frame) {
                return Err("JPEG MPF secondary image changed".into());
            }
            (
                8,
                moved
                    .checked_sub(new_base)
                    .ok_or("invalid JPEG MPF offset")?,
            )
        };
        PreserveTiffLayout::Classic.write_offset_at(
            updated,
            endian,
            new_base + pos + field,
            value as u64,
        )?;
    }
    Ok(())
}

fn orientation(exif: &Exif) -> Result<Option<u16>, String> {
    exif.get_field(Tag::Orientation, exif::In::PRIMARY)
        .map(|f| {
            f.value
                .get_uint(0)
                .filter(|v| (1..=8).contains(v))
                .map(|v| v as u16)
                .ok_or_else(|| "invalid JPEG orientation".into())
        })
        .transpose()
}

fn encode(metadata: &WritableMetadata) -> Result<Vec<u8>, String> {
    if metadata.into_iter().next().is_none() {
        return Ok(Vec::new());
    }
    let raw = metadata.encode().map_err(|e| e.to_string())?;
    // APP1 includes the length field and signature, but excludes the marker.
    let length = u16::try_from(raw.len() + EXIF.len() + 2)
        .map_err(|_| "JPEG EXIF exceeds the 65535-byte APP1 segment limit")?;
    let mut segment = vec![0xff, 0xe1];
    segment.extend_from_slice(&length.to_be_bytes());
    segment.extend_from_slice(EXIF);
    segment.extend_from_slice(&raw);
    Ok(segment)
}

fn matches_file(file: &mut File, expected: &[u8]) -> io::Result<bool> {
    if file.metadata()?.len() != expected.len() as u64 {
        return Ok(false);
    }
    file.rewind()?;
    let mut buffer = [0u8; 16384];
    for chunk in expected.chunks(buffer.len()) {
        file.read_exact(&mut buffer[..chunk.len()])?;
        if &buffer[..chunk.len()] != chunk {
            return Ok(false);
        }
    }
    Ok(true)
}

// Keep file identity (including hard links) and OS metadata. Stage and verify
// the complete edit before opening for writing. Roll back any failed write.
fn save(path: &Path, original: &[u8], updated: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    if !matches_file(&mut file, original).map_err(|e| e.to_string())? {
        return Err("JPEG changed during edit".into());
    }
    let mut replace = |data: &[u8]| -> io::Result<()> {
        file.rewind()?;
        file.write_all(data)?;
        file.set_len(data.len() as u64)?;
        if !matches_file(&mut file, data)? {
            return Err(io::Error::other("saved JPEG differs from verified bytes"));
        }
        Ok(())
    };
    if let Err(error) = replace(updated) {
        replace(original).map_err(|e| format!("{error}; JPEG rollback failed: {e}"))?;
        return Err(format!("failed to save JPEG: {error}"));
    }
    Ok(())
}
