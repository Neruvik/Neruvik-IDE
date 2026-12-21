#!/usr/bin/env python3
"""Build a signed local Marketplace catalog for an already-compiled SDK Counter."""

import argparse
import base64
import hashlib
import json
import platform
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def openssl(*args):
    return subprocess.run(["openssl", *args], check=True, stdout=subprocess.PIPE).stdout


def encode(data):
    return base64.b64encode(data).decode("ascii")


def write_catalog(bundle, scratch, release):
    payload = scratch / "payload.json"
    payload.write_bytes(json.dumps({"schema": 1, "revision": 1, "releases": [release]}).encode())
    key = scratch / "key.pem"
    openssl("genpkey", "-algorithm", "ED25519", "-out", key)
    signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", payload)
    public = openssl("pkey", "-in", key, "-pubout", "-outform", "DER")
    # Marketplace accepts the raw public key from Ed25519 SubjectPublicKeyInfo.
    prefix = bytes.fromhex("302a300506032b6570032100")
    if not public.startswith(prefix) or len(public) != len(prefix) + 32:
        raise ValueError("Unexpected Ed25519 public key encoding")
    (bundle / "public-key.txt").write_text(encode(public[len(prefix):]) + "\n", encoding="ascii")
    document = {"payload": encode(payload.read_bytes()), "signature": encode(signature)}
    (bundle / "catalog.json").write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")


def package(binary, output, target_os, target_arch):
    output = output.resolve()
    if output.exists():
        raise FileExistsError(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as directory:
        scratch = Path(directory)
        bundle = scratch / "counter-catalog"
        bundle.mkdir()
        artifact = "counter.exe" if target_os == "windows" else "counter"
        staged = bundle / artifact
        shutil.copyfile(binary, staged)
        release = {
            "id": "example.counter",
            "publisher": "example",
            "name": "SDK Counter",
            "summary": "A panel with a button and a revisioned counter.",
            "version": "0.1.0",
            "format": "native",
            "artifact": artifact,
            "sha256": hashlib.sha256(staged.read_bytes()).hexdigest(),
            "platform": target_os,
            "arch": target_arch,
            "protocol_version": 1,
            "capabilities": ["neruvik.ui.v1"],
        }
        write_catalog(bundle, scratch, release)
        bundle.rename(output)
    print(output / "catalog.json")
    print((output / "public-key.txt").read_text(encoding="ascii").strip())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="compiled Counter executable")
    parser.add_argument("output", type=Path, help="new directory for the signed catalog and artifact")
    target_os = {"win32": "windows", "darwin": "macos"}.get(sys.platform, sys.platform)
    machine = platform.machine().lower()
    target_arch = {"amd64": "x86_64", "arm64": "aarch64", "i686": "x86", "i386": "x86"}.get(
        machine, machine
    )
    parser.add_argument("--platform", default=target_os, help="Rust target_os")
    parser.add_argument("--arch", default=target_arch, help="Rust target_arch")
    args = parser.parse_args()
    package(args.binary, args.output, args.platform, args.arch)


if __name__ == "__main__":
    main()
