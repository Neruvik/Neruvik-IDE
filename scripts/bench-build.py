"""Measure clean builds and real incremental edits in temporary source copies."""

import argparse
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def measure(label, directory, env, flags):
    start = time.monotonic()
    subprocess.run(
        ["cargo", "build", "--locked", "--offline", "--timings", *flags],
        check=True, cwd=directory, env=env,
    )
    elapsed = time.monotonic() - start
    print(f"{label}\t{elapsed:.3f} s", flush=True)
    return elapsed


def edit(file, original, replacement):
    text = file.read_text(encoding="utf-8")
    if original not in text:
        raise ValueError(f"Benchmark edit no longer matches {file}")
    file.write_text(text.replace(original, replacement, 1), encoding="utf-8")


def series(label, source, env, flags, file, pattern, values, samples):
    timings = []
    for index in range(samples):
        before = pattern.format(values[index % len(values)])
        after = pattern.format(values[(index + 1) % len(values)])
        edit(source / file, before, after)
        timings.append(measure(f"{label}/{index + 1}", source, env, flags))
    print(
        f"{label}\tn={samples} median={median(timings):.3f} s "
        f"range={min(timings):.3f}..{max(timings):.3f} s",
        flush=True,
    )


def bench(mode, revision, samples):
    with tempfile.TemporaryDirectory(prefix="neruvik-bench-") as tmp:
        source = Path(tmp) / "source"
        if mode == "baseline":
            archive = Path(tmp) / "baseline.tar"
            subprocess.run(
                ["git", "archive", "-o", archive, revision], check=True, cwd=ROOT
            )
            shutil.unpack_archive(archive, source, filter="data")
        else:
            shutil.copytree(
                ROOT, source,
                ignore=shutil.ignore_patterns(".git", "target", ".neruvik", ".kern"),
            )
        env = dict(os.environ, CARGO_TARGET_DIR=str(Path(tmp) / "target"))
        flags = ["--no-default-features", "--features", "minimal"] if mode == "minimal" else []
        measure(f"{mode}/clean", source, env, flags)
        series(f"{mode}/editor", source, env, flags, "src/ui/editor.rs",
               "rect.max.y -= {}.0", (6, 7, 8), samples)
        backend = "src/elasticsearch.rs"
        if mode != "baseline":
            backend = "crates/elastic/src/lib.rs"
            flags = ["-p", "neruvik-elastic"]
            measure(f"{mode}/worker-setup", source, env, flags)
        series(f"{mode}/elastic", source, env, flags, backend,
               "MAX_RESPONSE: u64 = {}", (2, 3, 4), samples)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", help="Git revision before the workspace split")
    parser.add_argument("--samples", type=int, default=5, help="edits per series (default 5)")
    parser.add_argument("--mode", choices=("minimal", "full"), help="run only this configuration")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    subprocess.run(["rustc", "-Vv"], check=True, cwd=ROOT)
    if args.baseline:
        bench("baseline", args.baseline, args.samples)
    for configuration in ([args.mode] if args.mode else ["minimal", "full"]):
        bench(configuration, None, args.samples)
