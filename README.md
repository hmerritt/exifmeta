<img src="./assets/icon.png" draggable="false" width="100px" />

# `exifmeta`

[![Release](https://img.shields.io/github/v/release/hmerritt/exifmeta?link=https%3A%2F%2Fgithub.com%2Fhmerritt%2Fexifmeta%2Freleases%2Flatest)](https://github.com/hmerritt/exifmeta/releases/latest) [![Downloads](https://img.shields.io/github/downloads/hmerritt/exifmeta/total?link=https%3A%2F%2Fgithub.com%2Fhmerritt%2Fexifmeta%2Freleases%2Flatest)](https://github.com/hmerritt/exifmeta/releases/latest) [![Coverage](https://img.shields.io/coverallsCoverage/github/hmerritt/exifmeta)](https://coveralls.io/github/hmerritt/exifmeta?branch=master)

EXIF read/write/remove tool — useful for film photographers.

- [Features](#features-)
- [Download](#download-)
- [CLI Commands](#cli-commands)
- [Usage](#usage)

## Features ⚡

- Read EXIF
- Write EXIF
- Remove/Strip EXIF
- Read/Write **custom** EXIF tags
- Easily write to all images in the current directory (using a `metadata.yml` template file)
- Includes an embeded database of locations that can search GPS data to find the nearest town/city; this happens **instantly**, completely offline, without any internet connection required!

## Download 💾

#### [➡️ Manually Download The Latest Release Here](https://github.com/hmerritt/exifmeta/releases/latest)

Or via one of the supported package managers:

#### ➡️ macOS / Linux via [Homebrew](https://brew.sh/)

```sh
brew install hmerritt/tap/exifmeta
```

#### ➡️ Windows via [Scoop](https://scoop.sh/)

```sh
scoop bucket add hmerritt https://github.com/hmerritt/scoop-bucket
```

```sh
scoop install exifmeta
```

## CLI Commands

| Command                       | Function                                                               |
| :---------------------------- | :--------------------------------------------------------------------- |
| [`new`](#new)                 | Create `metadata.yml` file                                             |
| [`check`](#check)             | Checks `metadata.yml` file is valid                                    |
| [`read`](#read)               | Read an image file's EXIF tags                                         |
| [`write`](#write)             | Writes EXIF tags defined in `metadata.yml` to target image files       |
| [`strip`](#strip)             | Remove EXIF tags while preserving protected image data                 |
| [`interactive`](#interactive) | Interactively read/write EXIF tags and traverse different folders      |

### Flags

| Command          | Function                                                                                                                                   |
| :--------------- | :----------------------------------------------------------------------------------------------------------------------------------------- |
| `--dry-run`      | Runs the program in 'simulation' mode, without making any changes to any files                                                             |
| `--jobs N`       | Limit simultaneous writes to N files. Use `--jobs 1` for sequential writes. |
| `--strip`        | With `write`, remove unprotected EXIF tags before adding new data |
| `--no-overwrite` | Prevents overwriting exif data if there is already data there                                                                              |
| `--datetime-offset` | With `write`, stagger DateTimeOriginal and CreateDate by one second per written file and update file create/modify timestamps          |
| `--extensions`   | Restricts processing to specified file typologies to prevent the script from attempting to modify unsupported binaries (e.g., -e jpg,tiff) |
| `--recursive`    | Find image files across all subdirectories, applying the root configuration to nested image repositories                                   |
| `--verify`       | With `strip`, check that the selected tags were removed. This does not decode the image. |
| `--keep`         | Keep protected tags and the specified comma-separated tag names |
| `--remove`       | Remove the named tags. Overrides `--keep` and `--privacy` for unprotected tags. |
| `--privacy`      | With `write` or `strip`, remove known privacy-sensitive EXIF tags while keeping harmless technical and unknown tags                        |

### Supported Image File Formats

- JPEG / JPG
- JXL
- HEIF / HEIC / HIF / AVIF
- PNG
- TIFF
- WebP (only lossless and extended)

## Usage

### `new`

Create a `metadata.yml` file in the current directory. This creates a template file you can edit and add your own EXIF tags and organisational data to.

```sh
exifmeta new
```

Optionally, specify a directory

```sh
exifmeta new "Photos/shoot-001"
```

### `check`

Checks `metadata.yml` file is valid. If anything is wrong, the exact error will be shown and how to fix it.

Common reasons for the check to fail:

- The `metadata.yml` file does not exist
- The YAML fails to parse (the file is invalid)
- There are formatting errors, invalid YAML structure, or broken frame references

```sh
exifmeta check
```

```sh
exifmeta check "Photos/shoot-001"
```

### `write`

Write the EXIF tags from `metadata.yml` to images.

This writes to all images in the current directory:

```sh
exifmeta write metadata.yml
```

You can also write to one image:

```sh
exifmeta write metadata.yml "10.tif"
```

For a batch, `write` processes independent files in parallel. It uses up to eight workers by default, based on available CPU threads and memory. Use `--jobs` to set a different maximum. A single file runs directly.

```sh
exifmeta write metadata.yml --jobs 4
exifmeta write metadata.yml --jobs 1
```

The memory estimate can lower the worker count even with an explicit limit. If two paths point to the same file or file identity is uncertain, the batch runs sequentially. Reports and timestamp offsets follow the resolved filename order, even when files finish out of order.

For TIFF and BigTIFF, `write`, `strip` and interactive edits leave pixel data in place. If the final tags are unchanged, exifmeta skips the metadata write and still applies any requested timestamp changes.

The first change reserves two areas at the end of the file. Later edits alternate between them so the previous version stays readable during an update. File size stays fixed while the metadata fits. Larger edits can expand the reservation. If another editor changes the layout and exifmeta cannot verify the space is safe to reuse, it can start a new reservation.

Earlier file growth remains. Removed values can still be recovered from older metadata, including after `strip --privacy`. Use a separate sanitization workflow if you need secure erasure.

Use `--datetime-offset` to keep images with the same date in filename order when apps sort by capture time. Each file with metadata gets a one-second offset in the resolved write order, and the file create/modify timestamps are set to the same offset time:

```sh
exifmeta write metadata.yml --datetime-offset
```

With `DateTimeOriginal: 2026-05-16`, the written values are:

```text
01.tif: 2026:05:16 00:00:00
02.tif: 2026:05:16 00:00:01
03.tif: 2026:05:16 00:00:02
```

### `read`

Read and print the EXIF tags from one image.

```sh
exifmeta read "10.tif"
```

### `strip`

Remove EXIF tags from images.

Running `strip` without a target processes all supported images in the current directory.

```sh
exifmeta strip
```

Use `--keep` to retain selected tags or `--remove` to delete specific tags.

```sh
exifmeta strip --keep "Make,Model,LensMake,LensModel"
```

```sh
exifmeta strip --remove "GPSLatitude,GPSLongitude"
```

Use `--privacy` to remove known identifying tags such as GPS coordinates.

```sh
exifmeta strip --privacy
```

#### Image safety

Both `strip` and `write` preserve JPEG orientation and TIFF fields needed for decoding, color and layout. These fields can remain after `--verify` succeeds. Explicit attempts to remove a protected field fail. To change orientation deliberately, write an `Orientation` value from 1 through 8.

An image stack can store its dimensions or channel colors in metadata. If an edit would delete or replace recognized stack information, including an ImageJ description, exifmeta rejects that file. This also applies to `--privacy`. Use a stack-aware editor to review sensitive information in a structured description.

JPEG edits preserve the image streams and update supported MPF indexes. An invalid index or an EXIF segment over 65,535 bytes causes the edit to fail before writing. When a write includes a removal option, an invalid tag value also stops the edit for that file before stripping.

### `interactive`

Interactive is a TLI whereby a user can easily traverse different folders to read and write EXIF tags all at once.

Open an interactive browser for folders and images. It starts in read mode by default, press `Tab` to toggle write mode.

```sh
exifmeta interactive
```

You can also open a specific directory:

```sh
exifmeta interactive "Photos/shoot-001"
```

Key bindings:

| Key   | Function                                                                                  |
| :---- | :---------------------------------------------------------------------------------------- |
| `Tab` | Toggles `write` mode. EXIF tags can be edited, or new ones added                          |
| `a`   | Add a new tag. Input can search standard EXIF tags, or you can enter your own custom ones |
| `Esc` | Back / Cancel button                                                                      |

### `metadata.yml` file

This file is used to write EXIF tags, and can be used to either write to a single file or many at once (an entire directory of images).

An example `metadata.yml` file that sets the camera and lens make+model:

```yml
exif:
    # Camera & Lens
    Make: Zenza Bronica
    Model: ETRS
    LensMake: Zenza Bronica
    LensModel: Zenzanon 75mm f/2.8
    FocalLength: 75mm
    MaxApertureValue: 2.8
```

---

- [EXIF Tags reference](https://exiftool.org/TagNames/EXIF.html)
- [Locations reference](https://www.geonames.org)

See an [example `metadata.yml`](./examples/metadata.yml) file in [`./examples`](./examples/metadata.yml) directory.

---

<small>
    <a href="https://www.flaticon.com/free-icons/ui" title="ui icons">Ui icons created by smashingstocks - Flaticon</a>
</small>
