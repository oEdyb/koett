#!/usr/bin/env python3
"""Load a packaged engine and transcribe 16 kHz PCM WAV without Koett or a GUI."""
import argparse
import array
import ctypes as c
import json
from pathlib import Path
import sys
import time
import wave


class LoadParams(c.Structure):
    _fields_ = [('struct_size', c.c_uint64), ('backend', c.c_int),
                ('device', c.c_void_p), ('no_mmap', c.c_bool), ('metadata_only', c.c_bool)]


class SessionParams(c.Structure):
    _fields_ = [('struct_size', c.c_uint64), ('n_threads', c.c_int),
                ('kv_type', c.c_int), ('n_ctx', c.c_int32)]


def verify(library, model_path, wav_path, threads=4, seconds=10):
    lib = c.CDLL(str(library.resolve()))
    lib.transcribe_init_backends_default.restype = c.c_int
    lib.transcribe_model_load_params_init.argtypes = [c.POINTER(LoadParams)]
    lib.transcribe_session_params_init.argtypes = [c.POINTER(SessionParams)]
    lib.transcribe_model_load_file.argtypes = [c.c_char_p, c.POINTER(LoadParams), c.POINTER(c.c_void_p)]
    lib.transcribe_model_load_file.restype = c.c_int
    lib.transcribe_session_init.argtypes = [c.c_void_p, c.POINTER(SessionParams), c.POINTER(c.c_void_p)]
    lib.transcribe_session_init.restype = c.c_int
    lib.transcribe_run.argtypes = [c.c_void_p, c.POINTER(c.c_float), c.c_int, c.c_void_p]
    lib.transcribe_run.restype = c.c_int
    lib.transcribe_full_text.argtypes = [c.c_void_p]
    lib.transcribe_full_text.restype = c.c_char_p
    lib.transcribe_session_free.argtypes = [c.c_void_p]
    lib.transcribe_model_free.argtypes = [c.c_void_p]
    assert lib.transcribe_init_backends_default() == 0, 'backend initialization failed'
    with wave.open(str(wav_path), 'rb') as wav:
        assert (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) == (16000, 1, 2)
        samples = array.array('h', wav.readframes(seconds * 16000))
    if sys.byteorder != 'little':
        samples.byteswap()
    pcm = (c.c_float * len(samples))(*(sample / 32768 for sample in samples))
    load, session_params = LoadParams(), SessionParams()
    lib.transcribe_model_load_params_init(c.byref(load))
    load.backend = 1  # CPU; do not allow a host GPU to change the CPU measurement.
    lib.transcribe_session_params_init(c.byref(session_params))
    session_params.n_threads = threads
    model, session = c.c_void_p(), c.c_void_p()
    start = time.monotonic()
    assert lib.transcribe_model_load_file(str(model_path).encode(), c.byref(load), c.byref(model)) == 0, 'model load failed'
    load_seconds = time.monotonic() - start
    try:
        assert lib.transcribe_session_init(model, c.byref(session_params), c.byref(session)) == 0, 'session init failed'
        try:
            start = time.monotonic()
            assert lib.transcribe_run(session, pcm, len(samples), None) == 0, 'transcription failed'
            elapsed = time.monotonic() - start
            text = lib.transcribe_full_text(session).decode()
            assert text.strip(), 'empty transcript'
            return {'library': str(library), 'threads': threads, 'audio_seconds': len(samples) / 16000,
                    'load_seconds': load_seconds, 'transcribe_seconds': elapsed,
                    'seconds_per_10s': elapsed * 160000 / len(samples), 'text': text}
        finally:
            lib.transcribe_session_free(session)
    finally:
        lib.transcribe_model_free(model)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--library', type=Path, required=True)
    parser.add_argument('--model', type=Path, required=True)
    parser.add_argument('--wav', type=Path, required=True)
    parser.add_argument('--threads', type=int, default=4)
    args = parser.parse_args()
    print(json.dumps(verify(args.library, args.model, args.wav, args.threads), indent=2))
