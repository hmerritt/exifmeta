//! Small synthetic images from the rendering audit. Each operation gets a
//! private copy. Test the saved representation, including non-EXIF data.
use super::*;

fn fixture(dir: &Path, name: &str) -> PathBuf {
    let image = dir.join(name);
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/tests/fixtures")
            .join(name),
        &image,
    )
    .unwrap();
    image
}

fn tag(name: &str, value: &str) -> WriteTag {
    WriteTag {
        name: name.into(),
        value: YamlValue::String(value.into()),
    }
}

fn write(image: &Path, tags: &[WriteTag], mode: Option<&StripMode>) -> WriteFileResult {
    apply_tags_to_image(image, tags, false, &default_write_args(), mode)
}

fn selectors(name: &str) -> TagSelectorSet {
    TagSelectorSet::from_values(&[name.into()]).unwrap()
}

fn assert_rejected(image: &Path, name: &str) {
    let bytes = fs::read(image).unwrap();
    let mode = StripMode::remove(selectors(name));
    let strip = strip_metadata_from_image(image, false, true, &mode);
    assert!(!strip.errors.is_empty(), "{name}");
    assert!(!strip.stripped && !strip.verified);
    assert_eq!(fs::read(image).unwrap(), bytes);
    let edit = write(image, &[tag("Artist", "new")], Some(&mode));
    assert!(!edit.errors.is_empty(), "{name}");
    assert_eq!(edit.written, 0);
    assert_eq!(fs::read(image).unwrap(), bytes);
}

fn check_tiff_fields(dir: &Path, name: &str, fields: &[u16]) {
    let image = fixture(dir, name);
    let before = fs::read(&image).unwrap();
    let header = if before.starts_with(b"II+\0") { 16 } else { 8 };
    let entries = || {
        fields
            .iter()
            .chain(&[259, 273, 279])
            .map(|&id| tiff_ifd0_raw_entry(&image, id))
            .collect::<Vec<_>>()
    };
    let original = entries();
    for mode in [StripMode::all(), StripMode::keep(selectors("Make"))] {
        for add in [false, true] {
            fs::write(&image, &before).unwrap();
            if add {
                let result = write(&image, &[tag("Artist", "Updated")], Some(&mode));
                assert!(result.errors.is_empty(), "{:?}", result.errors);
                assert_eq!(
                    exif_ascii_field_value(&image, Tag::Artist).as_deref(),
                    Some("Updated")
                );
            } else {
                let result = strip_metadata_from_image(&image, false, true, &mode);
                assert!(result.verified, "{:?}", result.errors);
            }
            assert!(!exif_tag_names(&image).contains("Software"));
            // Identical inline values, external offsets and original data
            // guarantee the decoder gets the same parameters and strips.
            assert_eq!(entries(), original);
            assert_eq!(
                &fs::read(&image).unwrap()[header..before.len()],
                &before[header..]
            );
        }
    }
}

#[test]
fn lerc_deflate_and_zstd_keep_their_subcodec_in_both_tiff_layouts() {
    let dir = temporary_test_directory("lerc");
    for name in ["lerc1.tif", "lerc2.tif", "lercbig1.tif", "lercbig2.tif"] {
        check_tiff_fields(&dir, name, &[50674]);
        let image = dir.join(name);
        assert_rejected(&image, "0xC5F2");
        assert_rejected(&image, "LercParameters");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn calibrated_tiffs_keep_transfer_curve_white_point_and_primaries() {
    let dir = temporary_test_directory("tiff-color");
    check_tiff_fields(&dir, "cal.tif", &[318, 319]);
    check_tiff_fields(&dir, "tr.tif", &[301]);
    assert_rejected(&dir.join("tr.tif"), "TransferFunction");
    assert_rejected(&dir.join("cal.tif"), "WhitePoint");
    assert_rejected(&dir.join("cal.tif"), "PrimaryChromaticities");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stack_layout_and_channel_metadata_are_indivisible() {
    let dir = temporary_test_directory("imagej");
    for name in ["contig.tif", "stack.tif"] {
        let image = fixture(&dir, name);
        let original = fs::read(&image).unwrap();
        for mode in [
            StripMode::all(),
            StripMode::privacy(),
            StripMode::keep(selectors("Make")),
        ] {
            let result = strip_image_for_strip_command(&image, false, true, &mode);
            assert!(!result.errors.is_empty());
            assert!(!result.stripped && !result.verified && !result.timestamps_reset);
            let edit = write(&image, &[tag("Artist", "A")], Some(&mode));
            assert!(!edit.errors.is_empty());
            assert_eq!(fs::read(&image).unwrap(), original);
        }
        assert_rejected(&image, "ImageDescription");
        let result = write(&image, &[tag("ImageDescription", "caption")], None);
        assert!(!result.errors.is_empty());
        assert_eq!(fs::read(&image).unwrap(), original);
        if name == "stack.tif" {
            assert_rejected(&image, "0xC696");
            assert_rejected(&image, "0xC697");
            let mode = StripMode::keep(selectors("ImageDescription"));
            assert!(
                !strip_metadata_from_image(&image, false, true, &mode)
                    .errors
                    .is_empty()
            );
            assert_eq!(fs::read(&image).unwrap(), original);
        }
        let desc = exif_ascii_field_value(&image, Tag::ImageDescription);
        assert_eq!(write(&image, &[tag("Artist", "A")], None).written, 1);
        assert_eq!(exif_ascii_field_value(&image, Tag::ImageDescription), desc);
        assert_eq!(
            &fs::read(&image).unwrap()[8..original.len()],
            &original[8..]
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_replacement_never_commits_the_strip() {
    let dir = temporary_test_directory("invalid-replacement");
    for name in ["portrait.jpg", "lerc1.tif", "lercbig2.tif"] {
        let image = fixture(&dir, name);
        let original = fs::read(&image).unwrap();
        for value in ["bad", "0", "9", "65535"] {
            for mode in [
                StripMode::all(),
                StripMode::privacy(),
                StripMode::remove(selectors("Artist")),
            ] {
                let tags = [tag("Make", "new"), tag("Orientation", value)];
                for plan in [&tags[1..], &tags[..]] {
                    let result = write(&image, plan, Some(&mode));
                    assert_eq!(result.invalid_tags, ["Orientation"]);
                    assert_eq!(result.written, 0);
                    assert!(!result.stripped);
                    assert_eq!(fs::read(&image).unwrap(), original);
                }
            }
            let result = write(&image, &[tag("Orientation", value)], None);
            assert_eq!(result.invalid_tags, ["Orientation"]);
            assert_eq!(fs::read(&image).unwrap(), original);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn orientation(image: &Path) -> Option<u32> {
    read_metadata(image)
        .unwrap()
        .exif
        .get_field(Tag::Orientation, exif::In::PRIMARY)?
        .value
        .get_uint(0)
}

#[test]
fn jpeg_strip_keeps_primary_orientation_and_allows_deliberate_changes() {
    let dir = temporary_test_directory("jpeg-display");
    for mode in [
        StripMode::all(),
        StripMode::keep(selectors("Make")),
        StripMode::privacy(),
    ] {
        let image = fixture(&dir, "portrait.jpg");
        let result = strip_metadata_from_image(&image, false, true, &mode);
        assert!(result.verified, "{:?}", result.errors);
        assert_eq!(orientation(&image), Some(6));
        assert!(!exif_tag_names(&image).contains("Artist"));
        assert_rejected(&image, "Orientation");
        fixture(&dir, "portrait.jpg");
        assert_eq!(write(&image, &[tag("Artist", "A")], Some(&mode)).written, 1);
        assert_eq!(orientation(&image), Some(6));
        assert_eq!(
            write(&image, &[tag("Orientation", "8")], Some(&mode)).written,
            1
        );
        assert_eq!(orientation(&image), Some(8));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shrinking_jpeg_preserves_scan_and_trailer_exactly_once() {
    let dir = temporary_test_directory("jpeg-tail");
    let image = fixture(&dir, "portrait.jpg");
    let mut source = fs::read(&image).unwrap();
    source.extend_from_slice(b"intentional trailer");
    fs::write(&image, &source).unwrap();
    let scan = source.windows(2).position(|s| s == [0xff, 0xda]).unwrap();
    let result = strip_metadata_from_image(&image, false, true, &StripMode::privacy());
    assert!(result.verified);
    let saved = fs::read(&image).unwrap();
    assert!(saved.len() < source.len());
    assert!(saved.ends_with(&source[scan..]));
    assert_eq!(saved.windows(2).filter(|s| *s == [0xff, 0xd9]).count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jpeg_without_exif_keeps_jfif_and_other_app_segments() {
    let dir = temporary_test_directory("jpeg-no-exif");
    let image = dir.join("image.jpg");
    let jfif = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
    let rest = b"\xff\xe1\0\x06XMP\0\xff\xe2\0\x08other!\xff\xd9";
    let original = [jfif.as_slice(), rest.as_slice()].concat();
    fs::write(&image, &original).unwrap();
    let huge = tag("ImageDescription", &"x".repeat(70000));
    assert!(!write(&image, &[huge], None).errors.is_empty());
    assert_eq!(fs::read(&image).unwrap(), original);
    assert_eq!(write(&image, &[tag("Artist", "A")], None).written, 1);
    let saved = fs::read(&image).unwrap();
    assert!(saved.starts_with(jfif) && saved.ends_with(rest));
    assert!(strip_metadata_from_image(&image, false, true, &StripMode::all()).verified);
    assert_eq!(fs::read(&image).unwrap(), original);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn oversized_app1_is_rejected_before_writing_even_with_strip() {
    let dir = temporary_test_directory("large-app1");
    let image = fixture(&dir, "portrait.jpg");
    let original = fs::read(&image).unwrap();
    for length in [65500, 70000] {
        for mode in [None, Some(StripMode::all())] {
            let tags = [tag("ImageDescription", &"x".repeat(length))];
            let result = write(&image, &tags, mode.as_ref());
            assert!(
                result.errors.iter().any(|e| e.contains("APP1")),
                "{:?}",
                result.errors
            );
            assert_eq!(result.written, 0);
            assert!(!result.stripped);
            assert_eq!(fs::read(&image).unwrap(), original);
        }
    }
    let text = "x".repeat(65000);
    assert_eq!(
        write(&image, &[tag("ImageDescription", &text)], None).written,
        1
    );
    assert_eq!(
        exif_ascii_field_value(&image, Tag::ImageDescription),
        Some(text)
    );
    fs::remove_dir_all(dir).unwrap();
}

// Both Pillow fixtures contain two images and a little-endian MP index
// with three directory entries. Read their fixed fields independently.
fn mp_base(bytes: &[u8]) -> usize {
    bytes.windows(4).position(|s| s == b"MPF\0").unwrap() + 4
}

fn secondary(bytes: &[u8]) -> &[u8] {
    let base = mp_base(bytes);
    let table = base + 50;
    let number = |pos| u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
    let start = base + number(table + 24);
    assert_eq!(number(table + 4), start);
    assert_eq!(&bytes[start - 2..start + 2], &[0xff, 0xd9, 0xff, 0xd8]);
    assert_eq!(start + number(table + 20), bytes.len());
    &bytes[start..]
}

#[test]
fn mpf_updates_size_and_relative_offsets_in_either_marker_order() {
    let dir = temporary_test_directory("mpf");
    for name in ["mpfirst.jpg", "stereo.jpg"] {
        let image = fixture(&dir, name);
        let original = fs::read(&image).unwrap();
        for artist in ["Updated", "a much longer name than the original", "A"] {
            let result = write(&image, &[tag("Artist", artist)], None);
            assert_eq!(result.written, 1, "{:?}", result.errors);
            assert_eq!(secondary(&fs::read(&image).unwrap()), secondary(&original));
        }
        for mode in [StripMode::privacy(), StripMode::all()] {
            let result = strip_metadata_from_image(&image, false, true, &mode);
            assert!(result.verified, "{:?}", result.errors);
            assert_eq!(secondary(&fs::read(&image).unwrap()), secondary(&original));
        }
        let mut broken = original;
        let offset = mp_base(&broken) + 50 + 24;
        broken[offset..offset + 4].fill(0xff);
        fs::write(&image, &broken).unwrap();
        let result = write(&image, &[tag("Artist", "A")], None);
        assert!(!result.errors.is_empty());
        assert_eq!(fs::read(&image).unwrap(), broken);
    }
    fs::remove_dir_all(dir).unwrap();
}
