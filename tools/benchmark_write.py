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


def measure(binary, sources, count, jobs, scratch):
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        folder = Path(tmp)
        for index in range(count):
            src = sources[index % len(sources)]
            shutil.copyfile(src, folder / f"{index:06}{src.suffix}")

        metadata = folder / "metadata.yml"
        metadata.write_text("exif:\n  Make: Benchmark\n  Model: Test123\n", encoding="utf-8")
        command = [binary.resolve(), "write", metadata]
        if jobs is not None:
            command.extend(["--jobs", str(jobs)])

        start = time.perf_counter()
        run = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        elapsed = time.perf_counter() - start
        if run.returncode:
            raise RuntimeError(run.stdout.decode("utf-8", errors="replace")[-2000:])

        # Verify outside the timed interval so failures never count as speedups.
        tags = subprocess.check_output([
            "exiftool", "-api", "LargeFileSupport=1", "-T", "-Make", "-Model", folder
        ]).splitlines()
        if len(tags) != count or any(row != b"Benchmark\tTest123" for row in tags):
            raise RuntimeError(f"ExifTool could not confirm both tags on all {count} images")
        return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("images", nargs="+", type=Path)
    parser.add_argument("--count", type=positive, help="total files per run, cycling through inputs")
    parser.add_argument("--repeat", type=positive, default=3)
    parser.add_argument("--jobs", type=positive)
    parser.add_argument("--scratch", type=Path, help="directory on the volume to measure")
    args = parser.parse_args()
    if not shutil.which("exiftool"):
        parser.error("ExifTool must be on PATH to verify output")
    count = args.count or len(args.images)
    timings = [
        measure(args.binary, args.images, count, args.jobs, args.scratch)
        for _ in range(args.repeat)
    ]
    median = statistics.median(timings)
    print(
        f"{count} file{'s' if count != 1 else ''}, "
        f"{len(timings)} run{'s' if len(timings) != 1 else ''}, "
        f"median {median * 1000:.2f} ms, "
        f"range {min(timings) * 1000:.2f} to {max(timings) * 1000:.2f} ms, "
        f"{count / median:.1f} files/s"
    )


if __name__ == "__main__":
    main()
