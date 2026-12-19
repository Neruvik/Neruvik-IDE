#!/usr/bin/env python3
"""Cargo workspace Rust compiler and C linker wrappers for bench-build.py."""

import json
import os
from pathlib import Path
import subprocess
import sys
import time


def record(phase, elapsed):
    with open(os.environ["NERUVIK_BENCH_PHASE_LOG"], "a", encoding="utf-8") as log:
        log.write(json.dumps({"phase": phase, "seconds": elapsed}) + "\n")


def value(arguments, name):
    if name in arguments:
        index = arguments.index(name)
        return arguments[index + 1] if index + 1 < len(arguments) else None
    prefix = f"{name}="
    return next((arg.removeprefix(prefix) for arg in arguments if arg.startswith(prefix)), None)


def run(phase, command):
    started = time.monotonic()
    # Cargo passes jobserver file descriptors to rustc through this wrapper.
    result = subprocess.run(command, check=False, close_fds=False)
    record(phase, time.monotonic() - started)
    return result.returncode


def main():
    directory = Path(__file__).parent
    if Path(sys.argv[0]).name == "cc":
        return run("linker", [os.environ["NERUVIK_BENCH_LINKER"], *sys.argv[1:]])

    compiler, *arguments = sys.argv[1:]
    measured = (
        value(arguments, "--crate-name") in {"neruvik", "neruvik_elastic"}
        and value(arguments, "--crate-type") == "bin"
    )
    if not measured:
        os.execvp(compiler, [compiler, *arguments])
    return run("rustc", [compiler, *arguments, "-C", f"linker={directory / 'cc'}"])


if __name__ == "__main__":
    sys.exit(main())
