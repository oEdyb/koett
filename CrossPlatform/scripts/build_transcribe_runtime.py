#!/usr/bin/env python3
"""Build the pinned, relocatable Linux Cohere CPU runtime (Ubuntu 22.04 floor)."""
import argparse
import json
import os
import platform
import shutil
import subprocess
import tarfile
from pathlib import Path

from build_asr_native import download_archive, sha256

DEFAULT_ROOT = Path('native-build/transcribe')
DEFAULT_OUTPUT = Path('native-build/transcribe-runtime')

SOURCE_COMMIT = 'fcdf11ce393741db1bf7a84c9d3b6d74c6684866'
SOURCE_SHA256 = '2549f11a50447b95db742844b0c1f7c9eb4a9fa9408aa23ff800e34aa7a1a8a2'
SOURCE_URL = f'https://codeload.github.com/handy-computer/transcribe.cpp/tar.gz/{SOURCE_COMMIT}'
LICENSES = {'LICENSE': 'LICENSE', 'ggml/LICENSE': 'LICENSE.ggml',
            'src/third_party/miniz/LICENSE': 'LICENSE.miniz',
            'src/third_party/silero_vad/LICENSE': 'LICENSE.silero_vad'}
# Ubuntu 22.04's toolchain predates ARM SME. Keep the armv8 baseline and
# dotprod/FP16/SVE/i8mm/SVE2 variants; only omit the two SME modules.
ARM_SME_LINES = (
    '            ggml_add_cpu_backend_variant(armv9.2_1    DOTPROD FP16_VECTOR_ARITHMETIC SVE MATMUL_INT8 SME)\n',
    '            ggml_add_cpu_backend_variant(armv9.2_2    DOTPROD FP16_VECTOR_ARITHMETIC SVE MATMUL_INT8 SVE2 SME)\n',
)


def native_options(architecture):
    if architecture not in ('x86_64', 'aarch64'):
        raise ValueError(f'unsupported Linux architecture: {architecture}')
    return {
        'CMAKE_BUILD_TYPE': 'Release', 'CMAKE_C_COMPILER': 'clang',
        'CMAKE_CXX_COMPILER': 'clang++', 'CMAKE_INSTALL_LIBDIR': 'lib',
        'CMAKE_INSTALL_RPATH': '$ORIGIN', 'CMAKE_BUILD_WITH_INSTALL_RPATH': 'ON',
        'TRANSCRIBE_BUILD_SHARED': 'ON', 'TRANSCRIBE_BUILD_TESTS': 'OFF',
        'TRANSCRIBE_BUILD_EXAMPLES': 'OFF', 'TRANSCRIBE_BUILD_TOOLS': 'OFF',
        'TRANSCRIBE_INSTALL': 'ON', 'TRANSCRIBE_GGML_BACKEND_DL': 'ON',
        'TRANSCRIBE_X86_CONSERVATIVE': 'ON', 'GGML_NATIVE': 'OFF',
        'GGML_CPU_ALL_VARIANTS': 'ON', 'TRANSCRIBE_USE_OPENMP': 'OFF',
        'TRANSCRIBE_USE_SYSTEM_BLAS': 'OFF', 'TRANSCRIBE_CUDA': 'OFF',
        'TRANSCRIBE_VULKAN': 'OFF', 'TRANSCRIBE_METAL': 'OFF',
    }


def prepare_source(root):
    archive = root / 'source.tar.gz'
    if not archive.exists():
        temporary = root / 'source.download'
        download_archive(SOURCE_URL, temporary)
        if sha256(temporary) != SOURCE_SHA256:
            raise ValueError('transcribe source checksum mismatch')
        temporary.replace(archive)
    if sha256(archive) != SOURCE_SHA256:
        raise ValueError('cached transcribe source checksum mismatch')
    # Extract the verified bytes on every build; never reuse locally edited sources.
    source = root / f'transcribe.cpp-{SOURCE_COMMIT}'
    if source.exists():
        shutil.rmtree(source)
    with tarfile.open(archive) as package:
        package.extractall(root, members=(m for m in package if m.isfile() or m.isdir()))
    cmake = source / 'ggml/src/CMakeLists.txt'
    original = cmake.read_text()
    for line in ARM_SME_LINES:
        if original.count(line) != 1:
            raise ValueError('pinned ggml ARM variant list changed')
        original = original.replace(line, '')
    cmake.write_text(original)
    return source


def stage_runtime(source, installed, output, architecture):
    # Stage only runtime libraries and attribution, not headers/build trees.
    libraries = installed / 'lib'
    if not (libraries / 'libtranscribe.so').is_file():
        raise ValueError('installed runtime has no libtranscribe.so')
    baseline = 'x64' if architecture == 'x86_64' else 'armv8.0_1'
    if not (libraries / f'libggml-cpu-{baseline}.so').is_file():
        raise ValueError('installed runtime has no baseline CPU module')
    if output.exists():
        shutil.rmtree(output)
    (output / 'lib').mkdir(parents=True)
    for library in sorted(libraries.glob('*.so*')):
        if library.is_symlink():
            (output / 'lib' / library.name).symlink_to(library.readlink().name)
        else:
            shutil.copy2(library, output / 'lib' / library.name)
            subprocess.run(['strip', '--strip-unneeded', str(output / 'lib' / library.name)], check=True)
    notices = output / 'notices'
    notices.mkdir()
    for source_name, name in LICENSES.items():
        shutil.copy2(source / source_name, notices / name)
    shutil.copy2(source / 'ggml/UPSTREAM', notices / 'ggml-UPSTREAM')
    receipt = {'schema_version': 1, 'source_commit': SOURCE_COMMIT,
               'source_sha256': SOURCE_SHA256, 'source_url': SOURCE_URL,
               'architecture': architecture, 'cmake_options': native_options(architecture),
               'source_modifications': 'Omit ARM SME variants unsupported by Ubuntu 22.04 clang 14',
               'libraries': {p.name: sha256(p) for p in sorted((output / 'lib').iterdir())},
               'notices': {p.name: sha256(p) for p in sorted(notices.iterdir())}}
    (output / 'build-receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')
    return receipt


def validate_runtime(output):
    receipt = json.loads((output / 'build-receipt.json').read_text())
    if (receipt.get('source_commit') != SOURCE_COMMIT or receipt.get('source_sha256') != SOURCE_SHA256
            or receipt.get('cmake_options') != native_options(receipt.get('architecture'))):
        raise ValueError('transcribe runtime receipt does not match the portable build')
    for folder, key in [('lib', 'libraries'), ('notices', 'notices')]:
        recorded = receipt.get(key, {})
        actual = {p.name for p in (output / folder).iterdir()}
        if not recorded or actual != set(recorded):
            raise ValueError(f'transcribe runtime {key} file set mismatch')
        for name, expected in recorded.items():
            path = output / folder / name
            if not path.resolve().is_relative_to((output / folder).resolve()) or sha256(path) != expected:
                raise ValueError(f'transcribe runtime integrity failure: {name}')
    baseline = 'x64' if receipt['architecture'] == 'x86_64' else 'armv8.0_1'
    if not {'libtranscribe.so', f'libggml-cpu-{baseline}.so'} <= set(receipt['libraries']):
        raise ValueError('transcribe runtime lacks the engine or baseline CPU module')
    if not set(LICENSES.values()) <= set(receipt['notices']):
        raise ValueError('transcribe runtime lacks required licenses')
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=DEFAULT_ROOT)
    parser.add_argument('--output', type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument('--jobs', type=int, default=min(os.cpu_count() or 2, 8))
    args = parser.parse_args()
    architecture = platform.machine()
    options = native_options(architecture)
    root, output = args.root.resolve(), args.output.resolve()
    if output == root or root.is_relative_to(output):
        parser.error('--output must not contain the build root')
    root.mkdir(parents=True, exist_ok=True)
    source = prepare_source(root)
    build, installed = root / 'build', root / 'installed'
    subprocess.run(['cmake', '-S', str(source), '-B', str(build), '-G', 'Ninja',
                    f'-DCMAKE_INSTALL_PREFIX={installed}',
                    *[f'-D{k}={v}' for k, v in options.items()]], check=True)
    subprocess.run(['cmake', '--build', str(build), '--parallel', str(args.jobs)], check=True)
    if installed.exists():
        shutil.rmtree(installed)
    subprocess.run(['cmake', '--install', str(build)], check=True)
    receipt = stage_runtime(source, installed, output, architecture)
    validate_runtime(output)
    print(json.dumps(receipt, indent=2))


if __name__ == '__main__':
    main()
