use super::*;

fn tag(name: &str, value: &str) -> WriteTag {
    WriteTag {
        name: name.into(),
        value: YamlValue::String(value.into()),
    }
}

fn write(path: &Path, tags: &[WriteTag]) {
    let result = apply_tags_to_image(path, tags, false, &default_write_args(), None);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.written, tags.len());
}

#[test]
fn repeated_writes_keep_size_values_and_pixels() {
    let dir = temporary_test_directory("tiff-reuse");
    for big in [false, true] {
        let path = dir.join("image.tif");
        let pixel = if big {
            write_synthetic_bigtiff(&path, None).pixel_offset as usize
        } else {
            write_synthetic_pyramid_tiff(&path).pixel_offset as usize
        };
        let original = fs::read(&path).unwrap();
        write(&path, &[tag("Make", "OriginalMake")]);
        assert_eq!(fs::read(&path).unwrap(), original);
        let note = "a long custom value ".repeat(130);
        write(&path, &[tag("Notes", &note)]);
        let len = fs::metadata(&path).unwrap().len();
        write(&path, &[tag("Artist", "Artist A")]);
        write(&path, &[tag("GPSLatitude", "25.5")]);
        for n in 0..100 {
            let name = if n % 2 == 0 {
                "A"
            } else {
                "Artist with a longer name"
            };
            let tags = [tag("Artist", name)];
            write(&path, &tags);
            let bytes = fs::read(&path).unwrap();
            assert_eq!(bytes.len() as u64, len);
            assert_eq!(&bytes[pixel..pixel + 3], &[0x10, 0x20, 0x30]);
            assert_eq!(
                &bytes[if big { 16 } else { 8 }..original.len()],
                &original[if big { 16 } else { 8 }..]
            );
            assert_eq!(
                exif_ascii_field_value(&path, Tag::Artist).as_deref(),
                Some(name)
            );
            let exif = read_metadata(&path).unwrap().exif;
            assert_eq!(
                custom_tags_from_exif(&exif)[0].value.as_str(),
                Some(note.as_str())
            );
            assert!(exif.fields().any(|field| field.tag == Tag::GPSLatitude));
            write(&path, &tags);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn expansion_and_reuse_restore_all_bytes_on_failure() {
    let dir = temporary_test_directory("tiff-growth");
    let path = dir.join("image.tif");
    write_synthetic_bigtiff(&path, None);
    for n in [5, 10, 15, 750, 600, 500, 8000, 7000, 30] {
        let before = fs::read(&path).unwrap();
        let name = "a".repeat(n);
        let mut edit = tiff_edit::Edit::open(&path).unwrap();
        edit.file
            .apply_writable_tags(&[WritableExifTag::Artist(name.clone())]);
        let error = edit
            .commit(&path, |_| Err("injected after header switch".into()))
            .unwrap_err();
        assert_eq!(error, "injected after header switch");
        assert_eq!(fs::read(&path).unwrap(), before);
        write(&path, &[tag("Artist", &name)]);
        let size = fs::metadata(&path).unwrap().len() as usize;
        if matches!(n, 5 | 750 | 8000) {
            assert!(size > before.len());
        } else {
            assert_eq!(size, before.len());
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strip_interactive_and_removal_only_edits_share_the_reservation() {
    let dir = temporary_test_directory("tiff-all-commands");
    for big in [false, true] {
        let path = dir.join("image.tif");
        if big {
            write_synthetic_bigtiff(&path, None);
        } else {
            write_synthetic_pyramid_tiff(&path);
        }
        let args = WriteArgs {
            no_overwrite: true,
            ..default_write_args()
        };
        let tags = [
            tag("Make", "Replacement"),
            tag("Roll", &"x".repeat(800)),
            tag("GPSLatitude", "25.5"),
        ];
        for _ in 0..2 {
            let result = apply_tags_to_image(&path, &tags, false, &args, Some(&StripMode::all()));
            assert_eq!(result.written, 3, "{:?}", result.errors);
            let bytes = fs::read(&path).unwrap();
            let result = apply_tags_to_image(&path, &tags, false, &args, Some(&StripMode::all()));
            assert_eq!(result.written, 3, "{:?}", result.errors);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            let remove = StripMode::remove(TagSelectorSet::from_values(&["Make".into()]).unwrap());
            let result = apply_tags_to_image(&path, &[], true, &args, Some(&remove));
            assert!(result.stripped);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            let result = apply_tags_to_image(&path, &[], false, &args, Some(&remove));
            assert!(result.stripped && result.errors.is_empty());
            assert!(exif_ascii_field_value(&path, Tag::Make).is_none());
            let result = apply_interactive_tag_to_image(
                &path,
                "Artist",
                YamlValue::String("Alice".into()),
                InteractiveTagKind::Standard,
                false,
            )
            .unwrap();
            assert_eq!(result.written, 1, "{:?}", result.errors);
            assert_eq!(
                exif_ascii_field_value(&path, Tag::Artist).as_deref(),
                Some("Alice")
            );
            let result = strip_image_for_strip_command(&path, false, true, &StripMode::privacy());
            assert!(
                result.verified && result.timestamps_reset,
                "{:?}",
                result.errors
            );
            assert_privacy_file_timestamps(&path);
            for _ in 0..2 {
                let result = strip_metadata_from_image(&path, false, true, &StripMode::all());
                assert!(result.verified, "{:?}", result.errors);
                assert_eq!(fs::metadata(&path).unwrap().len() as usize, bytes.len());
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn interrupted_or_foreign_edits_cannot_authorize_overwrites() {
    let dir = temporary_test_directory("tiff-interruption");
    let path = dir.join("image.tif");
    write_synthetic_pyramid_tiff(&path);
    write(&path, &[tag("Artist", "Old artist")]);
    let good = fs::read(&path).unwrap();
    write(&path, &[tag("Artist", "New artist")]);
    let mut interrupted = fs::read(&path).unwrap();
    // Simulate an interruption between writing the new footer and switching the header.
    interrupted[..8].copy_from_slice(&good[..8]);
    let mut changed = good.clone();
    changed[good.len() - 41] ^= 1;
    let mut malformed = good.clone();
    malformed[good.len() - 1] ^= 1;
    let mut foreign = good.clone();
    foreign.extend_from_slice(b"other application");
    for bytes in [interrupted, changed, malformed, foreign] {
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            exif_ascii_field_value(&path, Tag::Artist).as_deref(),
            Some("Old artist")
        );
        write(&path, &[tag("Artist", "Recovered")]);
        let after = fs::read(&path).unwrap();
        assert!(after.len() > bytes.len());
        assert_eq!(&after[8..bytes.len()], &bytes[8..]);
        write(&path, &[tag("Artist", "Reused")]);
        assert_eq!(fs::metadata(&path).unwrap().len() as usize, after.len());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn multipage_and_hard_link_writes_keep_both_directories() {
    let dir = temporary_test_directory("tiff-pages");
    let path = dir.join("image.tif");
    let link = dir.join("link.tif");
    let offsets = write_synthetic_pyramid_tiff(&path);
    let mut bytes = fs::read(&path).unwrap();
    let next = 10 + usize::from(u16::from_be_bytes([bytes[8], bytes[9]])) * 12;
    let page2 = bytes.len() as u32;
    bytes[next..next + 4].copy_from_slice(&page2.to_be_bytes());
    append_synthetic_sub_ifd(&mut bytes);
    fs::write(&path, bytes).unwrap();
    fs::hard_link(&path, &link).unwrap();
    write(&path, &[tag("Artist", "Original artist")]);
    let len = fs::metadata(&path).unwrap().len();
    for name in ["One", "Two", "Three"] {
        write(&link, &[tag("Artist", name)]);
        let file = PreserveTiffFile::read(&path).unwrap();
        assert_eq!(file.ifds.len(), 2);
        assert_eq!(file.ifds[1].ifd.entries.len(), 4);
        assert_eq!(file.source.len, len);
        assert_eq!(
            tiff_ifd0_u32_entry_value(&path, 0x14a),
            offsets.sub_ifd_offset
        );
        assert_eq!(
            exif_ascii_field_value(&path, Tag::Artist).as_deref(),
            Some(name)
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn external_pyramid_links_block_reuse_only_when_they_point_into_the_file() {
    let dir = temporary_test_directory("tiff-links");
    let path = dir.join("image.tif");
    write_synthetic_pyramid_tiff(&path);
    let mut bytes = fs::read(&path).unwrap();
    let link = bytes.len() - 4;
    bytes[link..].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(&path, &bytes).unwrap();
    write(&path, &[tag("Artist", "One")]);
    let size = fs::metadata(&path).unwrap().len();
    write(&path, &[tag("Artist", "Two")]);
    let mut before = fs::read(&path).unwrap();
    assert_eq!(before.len() as u64, size);
    // An external directory now references the previously inactive area.
    let slot = (link as u32 + 4).next_multiple_of(4);
    before[link..link + 4].copy_from_slice(&slot.to_be_bytes());
    fs::write(&path, &before).unwrap();
    write(&path, &[tag("Artist", "Three")]);
    let after = fs::read(&path).unwrap();
    assert!(after.len() > before.len());
    assert_eq!(&after[8..before.len()], &before[8..]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn identical_metadata_still_applies_requested_file_time() {
    let dir = temporary_test_directory("tiff-unchanged-time");
    let path = dir.join("image.tif");
    write_synthetic_bigtiff(&path, None);
    let args = WriteArgs {
        datetime_offset: true,
        ..default_write_args()
    };
    let tags = [tag("DateTimeOriginal", "2026-06-01")];
    let apply =
        || apply_tags_to_image_with_datetime_offset(&path, &tags, false, &args, None, Some(3));
    assert_eq!(apply().written, 1);
    let bytes = fs::read(&path).unwrap();
    set_file_timestamps(&path, test_local_datetime("2025:01:01 00:00:00")).unwrap();
    let result = apply();
    assert_eq!(result.written, 1, "{:?}", result.errors);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_file_timestamp_close(
        fs::metadata(&path).unwrap().modified().unwrap(),
        test_local_datetime("2026:06:01 00:00:03"),
    );
    fs::remove_dir_all(dir).unwrap();
}
