"""Measure clean builds and real incremental edits in temporary source copies."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
from statistics import median
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def measure(label, directory, env, flags):
    phase_log = env.get("NERUVIK_BENCH_PHASE_LOG")
    if phase_log:
        Path(phase_log).write_text("", encoding="utf-8")
    start = time.monotonic()
    subprocess.run(
        ["cargo", "build", "--locked", "--offline", "--timings", *flags],
        check=True, cwd=directory, env=env,
    )
    elapsed = time.monotonic() - start
    sample = {"label": label, "total": elapsed}
    details = ""
    if phase_log:
        records = [json.loads(row) for row in Path(phase_log).read_text().splitlines()]
        compile_times = [item["seconds"] for item in records if item["phase"] == "rustc"]
        link_times = [item["seconds"] for item in records if item["phase"] == "linker"]
        if len(compile_times) != 1 or len(link_times) != 1:
            raise RuntimeError(f"Expected one measured rustc and linker invocation for {label}")
        linker = link_times[0]
        compiler = compile_times[0] - linker
        sample.update(rustc_excluding_linker=compiler, linker=linker)
        details = f"\trustc outside linker={compiler:.3f} s\tlinker={linker:.3f} s"
    print(f"{label}\t{elapsed:.3f} s{details}", flush=True)
    return sample


def edit(file, original, replacement):
    text = file.read_text(encoding="utf-8")
    if text.count(original) != 1:
        raise ValueError(f"Benchmark edit must match exactly once in {file}")
    file.write_text(text.replace(original, replacement, 1), encoding="utf-8")


def summary(label, results):
    for key in ("total", "rustc_excluding_linker", "linker"):
        if key not in results[0]:
            continue
        timings = [sample[key] for sample in results]
        print(
            f"{label}\t{key}\tn={len(timings)} median={median(timings):.3f} s "
            f"range={min(timings):.3f}..{max(timings):.3f} s",
            flush=True,
        )


def series(label, source, env, flags, file, pattern, values, samples, *, binary=None):
    results = []
    previous_hash = digest(binary) if binary is not None else None
    for index in range(samples):
        before = pattern.format(values[index % len(values)])
        after = pattern.format(values[(index + 1) % len(values)])
        edit(source / file, before, after)
        results.append(measure(f"{label}/{index + 1}", source, env, flags))
        if binary is not None:
            current_hash = digest(binary)
            if current_hash == previous_hash:
                raise RuntimeError(f"Editing {file} did not change {binary.name}")
            previous_hash = current_hash
    summary(label, results)
    return results


def install_wrappers(directory, env, linker):
    compiler_wrapper = directory / "rustc-phase"
    linker_wrapper = directory / "cc"
    for path in (compiler_wrapper, linker_wrapper):
        shutil.copyfile(Path(__file__).with_name("bench-build-phase.py"), path)
        path.chmod(0o700)
    env.update(
        RUSTC_WORKSPACE_WRAPPER=str(compiler_wrapper),
        NERUVIK_BENCH_PHASE_LOG=str(directory / "phases.jsonl"),
        NERUVIK_BENCH_LINKER=linker,
    )


def digest(path):
    with path.open("rb") as binary:
        return hashlib.file_digest(binary, "sha256").hexdigest()


def verify_ide_fresh(source, env, flags, ide, before_hash):
    build = subprocess.run(
        ["cargo", "build", "--locked", "--offline", "--color", "never", "--verbose", *flags],
        check=True, cwd=source, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    if not any(line.lstrip().startswith("Fresh neruvik v") for line in build.stderr.splitlines()):
        raise RuntimeError(f"Building the worker invalidated the IDE:\n{build.stderr}")
    if digest(ide) != before_hash:
        raise RuntimeError("Building the Elasticsearch worker changed the IDE binary")


def bench(mode, revision, args):
    with tempfile.TemporaryDirectory(prefix="neruvik-bench-", dir=args.scratch) as tmp:
        directory = Path(tmp)
        source = directory / "source"
        if revision is not None:
            archive = directory / "baseline.tar"
            subprocess.run(
                ["git", "archive", "-o", archive, revision], check=True, cwd=ROOT
            )
            shutil.unpack_archive(archive, source, filter="data")
        else:
            shutil.copytree(
                ROOT, source,
                ignore=shutil.ignore_patterns(".git", "target", ".neruvik", ".kern"),
            )
        target = directory / "target"
        env = dict(os.environ, CARGO_TARGET_DIR=str(target))
        if args.phases:
            install_wrappers(directory, env, args.linker)
        flags = ["--no-default-features", "--features", "minimal"] if mode == "minimal" else []
        results = [measure(f"{mode}/clean", source, env, flags)]
        results += series(f"{mode}/editor", source, env, flags, "src/ui/editor.rs",
                          "rect.max.y -= {}.0", (6, 7, 8), args.samples)

        if not (source / "crates/elastic/src/lib.rs").exists() and revision is None:
            return results

        suffix = ".exe" if os.name == "nt" else ""
        binaries = target / "debug"
        backend = "src/elasticsearch.rs"
        rebuilt = binaries / f"neruvik{suffix}"
        ide_flags = flags
        if revision is None:
            ide = rebuilt
            rebuilt = binaries / f"neruvik-elastic{suffix}"
            ide_hash = digest(ide)
            backend = "crates/elastic/src/lib.rs"
            flags = ["-p", "neruvik-elastic"]
            results.append(measure(f"{mode}/worker-setup", source, env, flags))
        results += series(f"{mode}/elastic", source, env, flags, backend,
                          "MAX_RESPONSE: u64 = {} * 1024", (2, 3, 4), args.samples, binary=rebuilt)
        if revision is None:
            verify_ide_fresh(source, env, ide_flags, ide, ide_hash)
            print(f"{mode}\tIDE SHA-256 after worker edits {ide_hash}", flush=True)
        return results


def report_context(args, compiler):
    def git(*flags):
        return subprocess.check_output(["git", *flags], cwd=ROOT, text=True).strip()

    return {
        "rustc": compiler.splitlines(),
        "platform": platform.platform(),
        "revision": git("rev-parse", "HEAD"),
        "worktree_has_changes": bool(git("status", "--porcelain")),
        "baseline": git("rev-parse", args.baseline + "^{commit}") if args.baseline else None,
        "jobs": os.environ.get("CARGO_BUILD_JOBS"),
        "incremental_override": os.environ.get("CARGO_INCREMENTAL"),
        "dev_debug_override": os.environ.get("CARGO_PROFILE_DEV_DEBUG"),
        "linker_driver": args.linker if args.phases else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", help="Git revision with an embedded Elasticsearch client")
    parser.add_argument("--baseline-only", action="store_true", help="run only the embedded baseline")
    parser.add_argument("--samples", type=int, default=5, help="edits per series (default 5)")
    parser.add_argument("--mode", choices=("minimal", "full"), help="run only this IDE configuration")
    parser.add_argument("--phases", action="store_true", help="measure rustc and linker separately on Linux")
    parser.add_argument("--linker", default="cc", help="C linker driver for --phases (default cc)")
    parser.add_argument("--scratch", type=Path, help="parent directory for disposable builds")
    parser.add_argument("--report", type=Path, help="write all samples to a JSON file")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    if args.baseline_only and not args.baseline:
        parser.error("--baseline-only requires --baseline")
    if args.phases and platform.system() != "Linux":
        parser.error("--phases requires Linux")
    if args.phases and os.environ.get("RUSTC_WORKSPACE_WRAPPER"):
        parser.error("--phases needs to set RUSTC_WORKSPACE_WRAPPER")
    compiler = subprocess.check_output(["rustc", "-Vv"], cwd=ROOT, text=True)
    print(compiler, end="", flush=True)
    context = report_context(args, compiler) if args.report else None
    results = []
    if args.baseline:
        results += bench("baseline", args.baseline, args)
    if not args.baseline_only:
        for configuration in ([args.mode] if args.mode else ["minimal", "full"]):
            results += bench(configuration, None, args)
    if args.report:
        report = {"context": context, "samples": results}
        args.report.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
