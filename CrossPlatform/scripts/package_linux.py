#!/usr/bin/env python3
"""Package a local Linux candidate without installing it or publishing a release."""

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import tarfile
from pathlib import Path

from check_linux_notices import validate
from build_asr_native import SOURCE_COMMIT
from build_transcribe_runtime import validate_runtime
from shared_context_patch import PATCHED_SHA256


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def validate_native_receipt(path):
    try:
        receipt = json.loads(path.read_text())
    except (OSError, ValueError) as error:
        raise ValueError("native build receipt is missing or invalid; rerun scripts/build_asr_native.py") from error
    if (not isinstance(receipt, dict)
            or receipt.get('source_commit') != SOURCE_COMMIT
            or receipt.get('shared_context_sha256') != PATCHED_SHA256):
        raise ValueError("native build lacks the reviewed shared-context decoder; rerun scripts/build_asr_native.py")
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/koett"))
    parser.add_argument("--window-binary", type=Path, default=Path("../Window/target/release/koett-window"))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--flavor", choices=["current-pc", "system-runtime"], default="current-pc")
    parser.add_argument("--gtk-runtime", type=Path)
    parser.add_argument("--asr-runtime", type=Path)
    parser.add_argument("--llama-runtime", type=Path)
    parser.add_argument("--transcribe-runtime", type=Path)
    parser.add_argument("--native-build-receipt", type=Path, help="Receipt for the native libraries linked into --binary (system flavor defaults to native-build/build-receipt.json)")
    args = parser.parse_args()
    if args.flavor == "current-pc" and not all([args.gtk_runtime, args.asr_runtime, args.llama_runtime]):
        parser.error("current-pc requires --gtk-runtime, --asr-runtime and --llama-runtime")
    if args.flavor == "system-runtime" and any([args.gtk_runtime, args.asr_runtime, args.llama_runtime]):
        parser.error("system-runtime uses host libraries; runtime inputs are not accepted")
    if args.flavor == "system-runtime" and args.transcribe_runtime is None:
        parser.error("system-runtime requires --transcribe-runtime; build it with scripts/build_transcribe_runtime.py")
    if args.transcribe_runtime is not None:
        runtime = args.transcribe_runtime.resolve()
        if not (runtime / "lib/libtranscribe.so").is_file():
            parser.error("--transcribe-runtime must contain lib/libtranscribe.so")
        if args.flavor == "system-runtime":
            validate_runtime(runtime)
    root = Path(__file__).resolve().parents[1]
    binary = args.binary.resolve()
    if not binary.is_file():
        parser.error(f"binary not found: {binary}")
    window = args.window_binary.resolve()
    if not window.is_file() or not os.access(window, os.X_OK):
        parser.error(f"window binary missing or not executable: {window}")
    native = args.native_build_receipt or ((args.asr_runtime / "build-receipt.json") if args.flavor == "current-pc" else root / "native-build/build-receipt.json")
    validate_native_receipt(native)
    validate(root)
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=root, text=True))
    suffix = "-system-runtime" if args.flavor == "system-runtime" else ""
    name = f"Koett-Linux-{platform.machine()}{suffix}-{revision[:8]}"
    output = args.output.resolve()
    destination = output / name
    destination.mkdir(parents=True, exist_ok=False)
    (destination / "libexec").mkdir()
    shutil.copy2(binary, destination / "libexec/koett")
    shutil.copy2(window, destination / "libexec/koett-window")
    shutil.copy2(root / "packaging/linux/koett-launcher", destination / "koett")
    (destination / "koett").chmod(0o755)
    shutil.copy2(root / "packaging/linux/install.py", destination / "install.py")
    shutil.copy2(root / "packaging/linux/preflight.py", destination / "preflight.py")
    if args.flavor == "current-pc":
        for kind, runtime in [("gtk", args.gtk_runtime)]:
            shutil.copytree(runtime.resolve(), destination / "runtime" / kind, symlinks=False)
        shutil.copytree(args.llama_runtime.resolve(), destination / "runtime/llama", symlinks=False)
        (destination / "runtime/bin").mkdir()
        wrapper = destination / "runtime/bin/llama-server"
        wrapper.write_text('#!/bin/sh\nROOT=$(dirname -- "$(readlink -f -- "$0")")/../llama\nexport LD_LIBRARY_PATH="$ROOT${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"\nexec "$ROOT/llama-server" "$@"\n')
        wrapper.chmod(0o755)
        sources = destination / "sources"
        sources.mkdir()
        shutil.copy2(args.llama_runtime.resolve().parent / "provenance.json", sources / "llama-provenance.json")
        gtk_build = args.gtk_runtime.resolve().parent
        for source_name in ["gtk-4.24.1.tar.xz", "21d3eb76b68d6758122eddaf00b5823f9b2d7f34.patch", "runtime-receipt.json"]:
            shutil.copy2(gtk_build / source_name, sources / source_name)
        shutil.copy2(root / "scripts/build_linux_gtk_runtime.py", sources / "build_linux_gtk_runtime.py")
        shutil.copy2(args.asr_runtime.resolve() / "build-receipt.json", sources / "asr-build-receipt.json")
    sources = destination / "sources"
    sources.mkdir(exist_ok=True)
    if args.transcribe_runtime is not None:
        shutil.copytree(args.transcribe_runtime.resolve(), destination / "runtime/transcribe", symlinks=True)
        transcribe_receipt = args.transcribe_runtime / "build-receipt.json"
        if transcribe_receipt.is_file():
            shutil.copy2(transcribe_receipt, sources / "transcribe-build-receipt.json")
        shutil.copy2(root / "scripts/build_transcribe_runtime.py", sources / "build_transcribe_runtime.py")
    for source_name in ("build_asr_native.py", "shared_context_patch.py", "shared_context.patch"):
        shutil.copy2(root / "scripts" / source_name, sources / source_name)
    for filename in ["install.sh", "com.olledyberg.Koett.desktop", "com.olledyberg.Koett.svg"]:
        shutil.copy2(root / "packaging/linux" / filename, destination / filename)
    (destination / "install.sh").chmod(0o755)
    (destination / "libexec/koett").chmod(0o755)
    (destination / "libexec/koett-window").chmod(0o755)
    for filename in ["README.md", "THIRD_PARTY_NOTICES.md"]:
        shutil.copy2(root / filename, destination / filename)
    shutil.copy2(root.parent / "LICENSE", destination / "LICENSE")
    shutil.copytree(root / "integrations/gnome", destination / "integrations/gnome")
    receipt = {"kind": "linux-preview-candidate" if args.flavor == "system-runtime" else "local-candidate-not-public-release", "flavor": args.flavor,
               "runtime": "app-scoped CachyOS GTK and llama; ASR statically linked" if args.flavor == "current-pc" else "host GTK >= 4.6, ALSA and ELF dependencies; Parakeet statically linked; bundled Cohere CPU; llama optional", "source_revision": revision,
               "source_dirty": dirty, "binary_sha256": digest(binary),
               "binary_bytes": binary.stat().st_size, "window_binary_sha256": digest(window),
               "window_binary_bytes": window.stat().st_size, "cohere_runtime": args.transcribe_runtime is not None}
    if args.flavor == "current-pc":
        shutil.copy2(root / "packaging/linux/CURRENT-PC.md", destination / "CURRENT-PC.md")
    if args.flavor == "system-runtime":
        shutil.copy2(root / "packaging/linux/SYSTEM-RUNTIME.md", destination / "SYSTEM-RUNTIME.md")
    notices = root / "packaging/notices"
    shutil.copytree(notices, destination / "notices")
    shutil.copy2(native, destination / "native-build-receipt.json")
    (destination / "candidate.json").write_text(json.dumps(receipt, indent=2) + "\n")
    files = {str(path.relative_to(destination)): digest(path)
             for path in sorted(destination.rglob("*")) if path.is_file()}
    (destination / "files.json").write_text(json.dumps(files, indent=2) + "\n")
    archive = output / f"{name}.tar.gz"
    with tarfile.open(archive, "w:gz") as package:
        package.add(destination, arcname=name)
    (output / f"{name}.tar.gz.sha256").write_text(f"{digest(archive)}  {archive.name}\n")
    print(json.dumps({"archive": str(archive), **receipt}, indent=2))


if __name__ == "__main__":
    main()
