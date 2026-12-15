"""Measure clean builds and real incremental edits in temporary source copies."""

import argparse
import os
from pathlib import Path
import shutil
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
    print(f"{label}\t{time.monotonic() - start:.2f} s", flush=True)


def edit(file, original, replacement):
    text = file.read_text(encoding="utf-8")
    if original not in text:
        raise ValueError(f"Benchmark edit no longer matches {file}")
    file.write_text(text.replace(original, replacement, 1), encoding="utf-8")


def bench(mode, revision):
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
        edit(source / "src/ui/editor.rs", "rect.max.y -= 6.0", "rect.max.y -= 7.0")
        measure(f"{mode}/editor", source, env, flags)
        backend = "src/elasticsearch.rs"
        if mode != "baseline":
            backend = "crates/elastic/src/lib.rs"
            flags = ["-p", "neruvik-elastic"]
            measure(f"{mode}/worker-setup", source, env, flags)
        edit(source / backend, "MAX_RESPONSE: u64 = 2", "MAX_RESPONSE: u64 = 3")
        measure(f"{mode}/elastic", source, env, flags)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", help="Git revision before the workspace split")
    args = parser.parse_args()
    subprocess.run(["rustc", "-Vv"], check=True, cwd=ROOT)
    if args.baseline:
        bench("baseline", args.baseline)
    for configuration in ("minimal", "full"):
        bench(configuration, None)
