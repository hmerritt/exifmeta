<img src="./assets/icon.png" draggable="false" width="100px" />

# Exif Metadata

[![Release](https://img.shields.io/github/v/release/hmerritt/exifmeta?link=https%3A%2F%2Fgithub.com%2Fhmerritt%2Fexifmeta%2Freleases%2Flatest)](https://github.com/hmerritt/exifmeta/releases/latest) [![Downloads](https://img.shields.io/github/downloads/hmerritt/exifmeta/total?link=https%3A%2F%2Fgithub.com%2Fhmerritt%2Fexifmeta%2Freleases%2Flatest)](https://github.com/hmerritt/exifmeta/releases/latest) [![Coverage](https://img.shields.io/coverallsCoverage/github/hmerritt/exifmeta)](https://coveralls.io/github/hmerritt/exifmeta?branch=master)

EXIF tool for photographers.

A simple program to read a standardised `metadata.yml` file and write the data as EXIF to all image files in the same directory.

## Development

Development and testing can be Windows, Linux, and macOS.

### Prerequisites

- Rust stable toolchain (rustup, cargo)
- Windows development: MSVC toolchain/Visual Studio Build Tools (C++ build tools)
- Linux/macOS: standard native build tools (clang/gcc and linker)

```sh
rustup toolchain install stable
```

### Benchmarking writes

Build the release binary and put ExifTool on your path. The benchmark copies the input images into a fresh temporary directory for each run. It times the whole command with output captured, then checks the saved Make and Model with ExifTool. It reports the median, range and files per second.

```sh
cargo build --release --locked
python tools/benchmark_write.py target/release/exifmeta photo.jpg --count 1000
python tools/benchmark_write.py target/release/exifmeta photo.jpg --count 1000 --jobs 1
python tools/benchmark_write.py target/release/exifmeta scan.tif --edits 101
python tools/benchmark_write.py target/release/exifmeta scan.tif --edits 101 --identical
```

With `--edits 101`, each run starts with a fresh copy and edits it 100 more times. The benchmark alternates between equal-length Model values unless you specify `--identical`. It reports initial and repeat timings separately and tracks the largest increase over each file's size after the first write. Expect zero additional bytes on TIFF and BigTIFF once both values fit in a verified reservation.

On Windows, use `target/release/exifmeta.exe`. Pass several images to cycle through a mix of formats. Use `--scratch` to select the volume and `--repeat` to change the default of three runs. Allow space for a full batch of copies. Compare the same inputs on the same volume and check image integrity separately, especially when changing a container writer.

### GeoNames database generation

`tools/geonames_to_sqlite.py` converts the GeoNames `cities1000.txt` dump into the compact SQLite database used for location lookups.

Download `cities1000.zip` from the [GeoNames export dump](https://download.geonames.org/export/dump/), extract `cities1000.txt`, and place it in the repository root. The script only uses the Python standard library.

```sh
python tools/geonames_to_sqlite.py
```

By default, the script reads `cities1000.txt` and writes `assets/geonames/cities1000.sqlite`. To use different paths:

```sh
python tools/geonames_to_sqlite.py --input path/to/cities1000.txt --output assets/geonames/cities1000.sqlite
```

Each run deletes and recreates the output database. The generated database contains a `locations` table with `geoname_id`, `name`, `country_code`, `latitude`, `longitude`, `population`, and `elevation`, plus an index on case-insensitive `name` and `country_code`.

During import, the script validates that each GeoNames row has 19 tab-separated fields and parses the ID, coordinates, population, and any non-empty elevation as numeric values. When it finishes, it prints the number of rows written and the final SQLite file size.

### Implementation

- [https://github.com/TechnikTobi/little_exif](TechnikTobi/little_exif) — A library for reading and writing EXIF data in pure Rust.
- [GeoNames](https://www.geonames.org/) — The GeoNames geographical database `cities1000.zip`. Used to match location names to EXIF GPS data.

---

<small>
    <a href="https://www.flaticon.com/free-icons/ui" title="ui icons">Ui icons created by smashingstocks - Flaticon</a>
</small>
