//! In-place TIFF updates. The header always selects one complete set of
//! directories. Only bytes covered by a validated exifmeta record are reused.
use super::*;
use PreserveTiffWriteEntry::{Raw, Value as Owned};

pub(super) struct Edit {
    pub(super) file: PreserveTiffFile,
    before: Vec<PreserveTiffGenericIfd>,
}

pub(super) fn strip(path: &Path, dry_run: bool, verify: bool, mode: &StripMode) -> StripFileResult {
    let mut edit = match Edit::open(path) {
        Ok(edit) => edit,
        Err(error) => {
            return StripFileResult {
                errors: vec![format!("failed to read TIFF metadata: {error}")],
                ..Default::default()
            };
        }
    };
    let mut result = edit.remove(mode);
    if dry_run || !result.errors.is_empty() {
        return result;
    }
    let check = |file: &PreserveTiffFile| {
        if verify {
            let exif = file.exif()?;
            verify_stripped_fields(&exif, mode, true)?;
        }
        Ok(())
    };
    match edit.commit(path, check) {
        Ok(()) => result.verified = verify,
        Err(error) => {
            result.stripped = false;
            result.removed_tags = 0;
            result
                .errors
                .push(format!("failed to strip TIFF metadata: {error}"));
        }
    }
    result
}

impl Edit {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let file = PreserveTiffFile::read(path)?;
        Ok(Self {
            before: file.ifds.clone(),
            file,
        })
    }

    pub(super) fn remove(&mut self, mode: &StripMode) -> StripFileResult {
        let mut result = StripFileResult::default();
        let exif = match self.file.exif() {
            Ok(exif) => exif,
            Err(error) => {
                result
                    .errors
                    .push(format!("failed to read TIFF metadata: {error}"));
                return result;
            }
        };
        let targets =
            strip_removal_targets(&exif, mode, true, &mut result.warnings, &mut result.errors);
        result.removed_tags = targets.len();
        if result.errors.is_empty() {
            if mode.is_full_strip() {
                self.file.strip_full_metadata();
            } else {
                self.file.remove_targets(&targets);
            }
            if let Err(error) = self.check_layout() {
                result.errors.push(error);
            } else {
                result.stripped = mode.is_full_strip() || !targets.is_empty();
            }
        }
        if !result.errors.is_empty() {
            result.removed_tags = 0;
        }
        result
    }

    pub(super) fn write(
        mut self,
        path: &Path,
        tags: &[WritableExifTag],
        dry_run: bool,
    ) -> Result<(), String> {
        self.file.apply_writable_tags(tags);
        self.check_layout()?;
        if dry_run {
            return Ok(());
        }
        self.commit(path, |_| Ok(()))
            .map_err(|error| format!("failed to write EXIF metadata: {error}"))
    }

    // ImageJ can store an entire stack behind one directory. Its description
    // and private metadata are needed to find planes and interpret channels.
    // Reject destructive edits instead of silently retaining private text.
    fn check_layout(&self) -> Result<(), String> {
        const IJ_BYTE_COUNTS: u16 = 50838;
        const IJ_METADATA: u16 = 50839;
        for (old, new) in self.before.iter().zip(&self.file.ifds) {
            for entry in &old.ifd.entries {
                let id = entry.tag_id();
                if !matches!(id, 270 | IJ_BYTE_COUNTS | IJ_METADATA)
                    || new.ifd.entries.contains(entry)
                {
                    continue;
                }
                if id == Tag::ImageDescription.number() {
                    let bytes = self.file.value(entry)?.value;
                    let text = bytes.trim_ascii_start();
                    let structured = text.starts_with(b"ImageJ=")
                        || text.starts_with(b"<OME")
                        || (text.starts_with(b"<?xml") && text.windows(4).any(|s| s == b"<OME"))
                        || (text.starts_with(b"{") && text.windows(7).any(|s| s == br#""shape""#));
                    if !structured {
                        continue;
                    }
                }
                return Err(format!(
                    "cannot remove or replace TIFF tag 0x{id:04X}: it describes the image stack or its channel colors"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn contains(&self, tag: &WritableExifTag) -> bool {
        self.file.ifds.iter().any(|page| {
            let dir = match tag.get_group() {
                ExifTagGroup::GENERIC => Some(&page.ifd),
                ExifTagGroup::EXIF => page.exif.as_ref(),
                ExifTagGroup::GPS => page.gps.as_ref(),
                ExifTagGroup::INTEROP => page.interop.as_ref(),
            };
            dir.is_some_and(|dir| dir.entries.iter().any(|e| e.tag_id() == tag.as_u16()))
        })
    }

    pub(super) fn has_foreign_comment(&self) -> Result<bool, String> {
        for page in &self.file.ifds {
            if let Some(dir) = &page.exif {
                for entry in &dir.entries {
                    if entry.tag_id() == Tag::UserComment.number()
                        && custom_tags_from_bytes(&self.file.value(entry)?.value).is_none()
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    pub(super) fn commit(
        mut self,
        path: &Path,
        check: impl FnOnce(&PreserveTiffFile) -> Result<(), String>,
    ) -> Result<(), String> {
        let file = &mut self.file;
        if file.same_tags(&self.before)? {
            return check(file);
        }
        let previous = Reservation::read(file)?;
        if let Some(pair) = &previous {
            file.detach_values(pair)?;
        }
        let update = Update::encode(file, previous.as_ref())?;
        let mut dest = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        let pos = file.layout.first_ifd_offset_position() as u64;
        let old_header = file.layout.offset_bytes(file.endian, file.root)?;
        let header = file.layout.offset_bytes(file.endian, update.root)?;
        let len = file.source.len;
        let mut current = vec![0; old_header.len()];
        dest.seek(SeekFrom::Start(pos))
            .and_then(|_| dest.read_exact(&mut current))
            .map_err(|e| e.to_string())?;
        if dest.metadata().map_err(|e| e.to_string())?.len() != len || current != old_header {
            return Err("TIFF changed during edit".into());
        }

        // Back up just the part of the inactive slot being replaced. On
        // expansion the new slot starts at or beyond the previous footer.
        let backup = if update.end < len {
            Some(file.source.range(update.offset, update.data.len())?)
        } else {
            None
        };
        let write = || {
            write_at(&mut dest, update.offset, &update.data)?;
            if update.end > len {
                dest.set_len(update.end).map_err(|e| e.to_string())?;
            }
            let footer = update.footer(&dest)?;
            write_at(&mut dest, update.end, &footer)?;
            write_at(&mut dest, pos, &header)?;
            let saved = PreserveTiffFile::read(path)?;
            if saved.root != update.root || !saved.same_tags(&file.ifds)? {
                return Err("TIFF verification failed: saved directories differ".into());
            }
            check(&saved)
        };
        if let Err(error) = write() {
            let restore = || {
                write_at(&mut dest, pos, &old_header)?;
                if let Some(bytes) = backup {
                    write_at(&mut dest, update.offset, &bytes)?;
                }
                if let Some(pair) = previous {
                    write_at(&mut dest, len - FOOTER as u64, &pair.footer)?;
                }
                dest.set_len(len).map_err(|e| e.to_string())
            };
            restore().map_err(|e| format!("{error}; TIFF rollback failed: {e}"))?;
            return Err(error);
        }
        Ok(())
    }
}

fn write_at(file: &mut File, offset: u64, data: &[u8]) -> Result<(), String> {
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.write_all(data))
        .map_err(|e| e.to_string())
}

impl PreserveTiffFile {
    fn exif(&self) -> Result<Exif, String> {
        let mut reader = Reader::new();
        reader.continue_on_error(true);
        reader
            .read_raw(self.to_classic_exif(&mut Vec::new())?)
            .or_else(|error| error.distill_partial_result(|_| {}))
            .map_err(|e| e.to_string())
    }

    fn value(&self, entry: &PreserveTiffWriteEntry) -> Result<PreserveTiffValueEntry, String> {
        match entry {
            Raw(raw) => Ok(PreserveTiffValueEntry {
                tag_id: raw.tag_id,
                type_id: raw.type_id,
                count: raw.count,
                value: self.source.value_bytes(raw, self.endian)?,
            }),
            Owned(entry) => Ok(entry.clone()),
        }
    }

    // Compare logical directories, including values written into new locations.
    // Equal raw entries still point at the same untouched data. Never dereference
    // them merely to compare a large ICC profile or an array of tile locations.
    fn same_tags(&self, other: &[PreserveTiffGenericIfd]) -> Result<bool, String> {
        if self.ifds.len() != other.len() {
            return Ok(false);
        }
        for (a, b) in self.ifds.iter().zip(other) {
            // Child pointers are derived from the directory tree when encoding.
            // A strip followed by re-adding the same tags can omit the pointers
            // in memory even though the effective metadata is identical.
            for (left, right, group) in [
                (Some(&a.ifd), Some(&b.ifd), ExifTagGroup::GENERIC),
                (a.exif.as_ref(), b.exif.as_ref(), ExifTagGroup::EXIF),
                (a.gps.as_ref(), b.gps.as_ref(), ExifTagGroup::GPS),
                (
                    a.interop.as_ref(),
                    b.interop.as_ref(),
                    ExifTagGroup::INTEROP,
                ),
            ] {
                let (left, right) = match (left, right) {
                    (None, None) => continue,
                    (Some(l), Some(r)) => (l, r),
                    _ => return Ok(false),
                };
                let stored = |entry: &&PreserveTiffWriteEntry| !match (group, entry.tag_id()) {
                    (ExifTagGroup::GENERIC, TIFF_EXIF_IFD_POINTER_TAG) => a.exif.is_some(),
                    (ExifTagGroup::GENERIC, TIFF_GPS_IFD_POINTER_TAG) => a.gps.is_some(),
                    (ExifTagGroup::EXIF, TIFF_INTEROP_IFD_POINTER_TAG) => a.interop.is_some(),
                    _ => false,
                };
                let mut l: Vec<_> = left.entries.iter().filter(stored).collect();
                let mut r: Vec<_> = right.entries.iter().filter(stored).collect();
                if l.len() != r.len() {
                    return Ok(false);
                }
                l.sort_by_key(|e| e.tag_id());
                r.sort_by_key(|e| e.tag_id());
                for (x, y) in l.into_iter().zip(r) {
                    if matches!((x, y), (Raw(x), Raw(y)) if x == y) {
                        continue;
                    }
                    if x.tag_id() != y.tag_id() || self.value(x)? != self.value(y)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    // An editor can change an external array of strip or tile locations, or
    // repoint a pyramid level, without changing either checksummed slot.
    fn image_data_precedes(&self, base: u64) -> Result<bool, String> {
        let mut pending = Vec::new();
        for page in &self.ifds {
            if !self.check_image_ranges(&page.ifd, base, &mut pending)? {
                return Ok(false);
            }
        }
        let mut seen = HashSet::new();
        while let Some(offset) = pending.pop() {
            if offset == 0 || !seen.insert(offset) {
                continue;
            }
            if offset >= base {
                return Ok(false);
            }
            let dir = PreserveTiffIfd::read(&self.source, self.endian, self.layout, offset)?;
            let size = self.layout.entry_count_size()
                + self.layout.entry_size() * dir.entries.len()
                + self.layout.offset_size();
            if checked_add_offset(offset, size)? > base {
                return Ok(false);
            }
            // Some pyramid writers leave a nonzero, out-of-file link on
            // the final level. Only follow links that can address file data.
            if dir.next_ifd_offset < self.source.len {
                pending.push(dir.next_ifd_offset);
            }
            for entry in &dir.entries {
                if let Raw(raw) = entry
                    && let Some((_, end)) = raw.external_range(self.endian)?
                    && end > base
                {
                    return Ok(false);
                }
            }
            if !self.check_image_ranges(&dir, base, &mut pending)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn check_image_ranges(
        &self,
        dir: &PreserveTiffIfd,
        base: u64,
        pending: &mut Vec<u64>,
    ) -> Result<bool, String> {
        let numbers = |id| -> Result<Vec<u64>, String> {
            let Some(entry) = dir.entries.iter().find(|e| e.tag_id() == id) else {
                return Ok(Vec::new());
            };
            let value = self.value(entry)?;
            let width = match value.type_id {
                3 => 2,
                4 | 13 => 4,
                16 | 18 => 8,
                _ => return Err(format!("unsupported TIFF offset type for 0x{id:04X}")),
            };
            value
                .value
                .chunks_exact(width)
                .map(|bytes| match width {
                    2 => self.endian.read_u16_at(bytes, 0).map(u64::from),
                    4 => self.endian.read_u32_from_slice(bytes).map(u64::from),
                    _ => self.endian.read_u64_from_slice(bytes),
                })
                .collect()
        };
        pending.extend(numbers(0x014a)?);
        // Strips, tiles and JPEG thumbnails respectively.
        for (offsets, counts) in [(0x0111, 0x0117), (0x0144, 0x0145), (0x0201, 0x0202)] {
            let starts = numbers(offsets)?;
            let lengths = numbers(counts)?;
            if starts.len() != lengths.len()
                || starts
                    .iter()
                    .zip(lengths)
                    .any(|(&p, n)| p >= base || n > base - p)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn detach_values(&mut self, pair: &Reservation) -> Result<(), String> {
        let active = pair.active(self.root);
        for page in &mut self.ifds {
            for dir in [
                Some(&mut page.ifd),
                page.exif.as_mut(),
                page.gps.as_mut(),
                page.interop.as_mut(),
            ]
            .into_iter()
            .flatten()
            {
                for entry in &mut dir.entries {
                    let Raw(raw) = entry else { continue };
                    let Some((offset, end)) = raw.external_range(self.endian)? else {
                        continue;
                    };
                    if end <= pair.base {
                        continue;
                    }
                    if offset < active || end > active + pair.capacity {
                        return Err("TIFF value crosses metadata reservation boundary".into());
                    }
                    *entry = Owned(PreserveTiffValueEntry {
                        tag_id: raw.tag_id,
                        type_id: raw.type_id,
                        count: raw.count,
                        value: self.source.value_bytes(raw, self.endian)?,
                    });
                }
            }
        }
        Ok(())
    }
}

// The last 40 bytes are always little endian, independent of TIFF byte order.
// Magic/version, start, slot size, root, CRC of the two slots, CRC of the
// preceding footer fields. A stale footer is treated like any other user data.
const MAGIC: &[u8; 8] = b"EXMIFD01";
const FOOTER: usize = 40;

struct Reservation {
    base: u64,
    capacity: u64,
    footer: Vec<u8>,
}

impl Reservation {
    fn active(&self, root: u64) -> u64 {
        if root < self.base + self.capacity {
            self.base
        } else {
            self.base + self.capacity
        }
    }

    fn read(file: &PreserveTiffFile) -> Result<Option<Self>, String> {
        let Some(end) = file.source.len.checked_sub(FOOTER as u64) else {
            return Ok(None);
        };
        let footer = file.source.range(end, FOOTER)?;
        if !footer.starts_with(MAGIC)
            || footer[36..] != crc32fast::hash(&footer[..36]).to_le_bytes()
        {
            return Ok(None);
        }
        let number = |start| u64::from_le_bytes(footer[start..start + 8].try_into().unwrap());
        let base = number(8);
        let capacity = number(16);
        let root = number(24);
        let Some(size) = capacity.checked_mul(2) else {
            return Ok(None);
        };
        if base < (file.layout.offset_size() * 2) as u64
            || !base.is_multiple_of(file.layout.alignment())
            || !capacity.is_power_of_two()
            || capacity < 256
            || base.checked_add(size) != Some(end)
            || root != file.root
            || !(base..end).contains(&root)
            || !root.is_multiple_of(file.layout.alignment())
        {
            return Ok(None);
        }
        if footer[32..36] != checksum(&file.source.file, base, end)?.to_le_bytes()
            || !file.image_data_precedes(base)?
        {
            return Ok(None);
        }
        Ok(Some(Self {
            base,
            capacity,
            footer,
        }))
    }
}

// Neither the reservation length from an untrusted footer nor a large
// historical edit should determine memory use for a small update.
fn checksum(mut file: &File, base: u64, end: u64) -> Result<u32, String> {
    let mut crc = crc32fast::Hasher::new();
    file.seek(SeekFrom::Start(base))
        .map_err(|e| e.to_string())?;
    let mut remaining = end - base;
    let mut buf = [0; 16384];
    while remaining > 0 {
        let size = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..size])
            .map_err(|e| e.to_string())?;
        crc.update(&buf[..size]);
        remaining -= size as u64;
    }
    Ok(crc.finalize())
}

struct Update {
    root: u64,
    offset: u64,
    data: Vec<u8>,
    end: u64,
    base: u64,
}

impl Update {
    fn encode(file: &mut PreserveTiffFile, old: Option<&Reservation>) -> Result<Self, String> {
        let layout = file.layout;
        let base = old.map_or_else(|| align_offset(file.source.len, layout), |pair| pair.base);
        // All slots have the same alignment, so relocating the encoded IFDs
        // changes absolute offsets but never changes their encoded length.
        let mut offset = match old {
            Some(pair) if pair.active(file.root) == base => base + pair.capacity,
            _ => base,
        };
        let (mut root, mut data) = file.encode_ifds(offset, layout)?;
        let needed = (data.len() as u64)
            .max(256)
            .checked_next_power_of_two()
            .ok_or("TIFF metadata too large")?;
        let capacity = old.map_or(needed, |pair| needed.max(pair.capacity));
        let end = capacity
            .checked_mul(2)
            .and_then(|size| base.checked_add(size))
            .ok_or("TIFF reservation overflow")?;
        layout.offset_bytes(file.endian, checked_add_offset(end, FOOTER)?)?;
        if old.is_some_and(|pair| capacity > pair.capacity) {
            // The expanded first slot encompasses both old slots. Start
            // the next version beyond them so the live IFD stays intact.
            offset = base + capacity;
            (root, data) = file.encode_ifds(offset, layout)?;
        }
        Ok(Self {
            root,
            offset,
            data,
            end,
            base,
        })
    }

    fn footer(&self, file: &File) -> Result<Vec<u8>, String> {
        let mut footer = Vec::with_capacity(FOOTER);
        footer.extend_from_slice(MAGIC);
        for value in [self.base, (self.end - self.base) / 2, self.root] {
            footer.extend_from_slice(&value.to_le_bytes());
        }
        footer.extend_from_slice(&checksum(file, self.base, self.end)?.to_le_bytes());
        footer.extend_from_slice(&crc32fast::hash(&footer).to_le_bytes());
        Ok(footer)
    }
}

impl PreserveTiffRawEntry {
    fn external_range(&self, endian: PreserveTiffEndian) -> Result<Option<(u64, u64)>, String> {
        let Some(width) = tiff_type_size(self.type_id) else {
            return Ok(None);
        };
        let size = width
            .checked_mul(self.count)
            .ok_or("TIFF value size overflow")?;
        if size <= self.source_layout.value_slot_size() as u64 {
            return Ok(None);
        }
        let offset = self
            .source_layout
            .read_offset_from_slot(endian, &self.value_or_offset)?;
        let end = offset
            .checked_add(size)
            .ok_or("TIFF value offset overflow")?;
        Ok(Some((offset, end)))
    }
}
