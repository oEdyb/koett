"""Portable build policy and receipt/integrity tests; no model download required."""
import json
from pathlib import Path
import tempfile
import subprocess
import unittest

import build_transcribe_runtime as build


def runtime_fixture(root):
    runtime = root / 'transcribe'
    (runtime / 'lib').mkdir(parents=True)
    (runtime / 'notices').mkdir()
    for name in ('libtranscribe.so.0.6.0', 'libggml-cpu-x64.so'):
        (runtime / 'lib' / name).write_bytes(b'ELF fixture')
    (runtime / 'lib/libtranscribe.so').symlink_to('libtranscribe.so.0.6.0')
    for name in build.LICENSES.values():
        (runtime / 'notices' / name).write_text('license fixture')
    receipt = {'source_commit': build.SOURCE_COMMIT, 'source_sha256': build.SOURCE_SHA256,
               'architecture': 'x86_64', 'cmake_options': build.native_options('x86_64'),
               'libraries': {p.name: build.sha256(p) for p in (runtime / 'lib').iterdir()},
               'notices': {p.name: build.sha256(p) for p in (runtime / 'notices').iterdir()}}
    (runtime / 'build-receipt.json').write_text(json.dumps(receipt))
    return runtime


class TranscribeBuildTests(unittest.TestCase):
    def test_default_build_outputs_are_ignored_by_release_source_identity(self):
        root = Path(__file__).resolve().parents[1]
        for folder in (build.DEFAULT_ROOT, build.DEFAULT_OUTPUT):
            subprocess.run(['git', 'check-ignore', str(folder / 'probe')], cwd=root,
                           check=True, capture_output=True)

    def test_cpu_dispatch_and_baseline_are_portable_on_both_architectures(self):
        for architecture in ('x86_64', 'aarch64'):
            options = build.native_options(architecture)
            self.assertEqual(options['GGML_NATIVE'], 'OFF')
            self.assertEqual(options['GGML_CPU_ALL_VARIANTS'], 'ON')
            self.assertEqual(options['TRANSCRIBE_GGML_BACKEND_DL'], 'ON')
            self.assertEqual(options['TRANSCRIBE_X86_CONSERVATIVE'], 'ON')
            self.assertEqual(options['TRANSCRIBE_VULKAN'], 'OFF')
            self.assertEqual(options['CMAKE_INSTALL_RPATH'], '$ORIGIN')
        with self.assertRaisesRegex(ValueError, 'unsupported'):
            build.native_options('riscv64')

    def test_receipt_rejects_tampering_missing_modules_and_unlisted_files(self):
        with tempfile.TemporaryDirectory() as directory:
            runtime = runtime_fixture(Path(directory))
            build.validate_runtime(runtime)
            extra = runtime / 'lib/unlisted.so'
            extra.write_bytes(b'unlisted')
            with self.assertRaisesRegex(ValueError, 'file set mismatch'):
                build.validate_runtime(runtime)
            extra.unlink()
            library = runtime / 'lib/libggml-cpu-x64.so'
            library.write_bytes(b'tampered')
            with self.assertRaisesRegex(ValueError, 'integrity failure'):
                build.validate_runtime(runtime)
            library.unlink()
            with self.assertRaisesRegex(ValueError, 'file set mismatch'):
                build.validate_runtime(runtime)

    def test_receipt_rejects_nonportable_and_wrong_source_builds(self):
        for key, value in [('source_commit', 'stale'), ('cmake_options', {})]:
            with tempfile.TemporaryDirectory() as directory:
                runtime = runtime_fixture(Path(directory))
                path = runtime / 'build-receipt.json'
                receipt = json.loads(path.read_text())
                receipt[key] = value
                path.write_text(json.dumps(receipt))
                with self.assertRaisesRegex(ValueError, 'portable build'):
                    build.validate_runtime(runtime)

    def test_cached_source_checksum_is_always_checked(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'source.tar.gz').write_bytes(b'bad download')
            with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
                build.prepare_source(root)
