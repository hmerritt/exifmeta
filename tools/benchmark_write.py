"""Time release binaries on fresh image copies. Requires ExifTool on PATH."""

import argparse
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def measure(binary, sources, count, jobs, scratch, edits, identical):
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        folder = Path(tmp)
        images = []
        for index in range(count):
            src = sources[index % len(sources)]
            images.append(shutil.copyfile(src, folder / f"{index:06}{src.suffix}"))

        metadata = folder / "metadata.yml"
        command = [binary.resolve(), "write", metadata]
        if jobs is not None:
            command.extend(["--jobs", str(jobs)])

        original = [path.stat().st_size for path in images]
        timings = []
        max_growth = 0
        for edit in range(edits):
            model = "Test123" if identical or edit % 2 == 0 else "Test456"
            metadata.write_text(f"exif:\n  Make: Benchmark\n  Model: {model}\n", encoding="utf-8")

            start = time.perf_counter()
            run = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            timings.append(time.perf_counter() - start)
            if run.returncode:
                raise RuntimeError(run.stdout.decode("utf-8", errors="replace")[-2000:])

            # Verify outside the timed interval so failures never count as speedups.
            tags = subprocess.check_output([
                "exiftool", "-api", "LargeFileSupport=1", "-T", "-Make", "-Model", folder
            ]).splitlines()
            if len(tags) != count or any(row != f"Benchmark\t{model}".encode() for row in tags):
                raise RuntimeError(f"ExifTool could not confirm both tags on all {count} images")
            sizes = [path.stat().st_size for path in images]
            if edit == 0:
                initial = sizes
            max_growth = max(max_growth, max(a - b for a, b in zip(sizes, initial)))

        return timings, sum(initial) - sum(original), max_growth


def report(label, count, timings):
    median = statistics.median(timings)
    print(
        f"{label}, {count} file{'s' if count != 1 else ''}, "
        f"{len(timings)} run{'s' if len(timings) != 1 else ''}, "
        f"median {median * 1000:.2f} ms, "
        f"range {min(timings) * 1000:.2f} to {max(timings) * 1000:.2f} ms, "
        f"{count / median:.1f} files/s"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("images", nargs="+", type=Path)
    parser.add_argument("--count", type=positive, help="total files per run, cycling through inputs")
    parser.add_argument("--repeat", type=positive, default=3)
    parser.add_argument("--edits", type=positive, default=1,
                        help="writes per copy, alternating between two equal-length Model values")
    parser.add_argument("--identical", action="store_true", help="repeat the same Model value")
    parser.add_argument("--jobs", type=positive)
    parser.add_argument("--scratch", type=Path, help="directory on the volume to measure")
    args = parser.parse_args()
    if not shutil.which("exiftool"):
        parser.error("ExifTool must be on PATH to verify output")
    count = args.count or len(args.images)
    runs = [
        measure(args.binary, args.images, count, args.jobs, args.scratch, args.edits, args.identical)
        for _ in range(args.repeat)
    ]
    report("First write", count, [times[0] for times, _, _ in runs])
    if args.edits > 1:
        report("Repeat writes", count, [t for times, _, _ in runs for t in times[1:]])
        print(f"First write size change (median batch): {statistics.median(r[1] for r in runs)} bytes")
        print(f"Maximum growth per file after first write: {max(r[2] for r in runs)} bytes")


if __name__ == "__main__":
    main()
