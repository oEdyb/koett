import importlib.machinery
import importlib.util
import json
import os
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import wave
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

loader = importlib.machinery.SourceFileLoader('cli', str(Path(__file__).with_name('koett-transcribe')))
spec = importlib.util.spec_from_loader(loader.name, loader)
cli = importlib.util.module_from_spec(spec)
loader.exec_module(cli)


class TranscribeTests(unittest.TestCase):
    def test_invalid_sources_and_embedded_credentials(self):
        for source in ('ftp://example.com/video', '--exec=touch /tmp/no', 'https://user:pass@example.com/v'):
            with self.assertRaises(ValueError):
                cli.source_identity(source)

    def test_rejects_malformed_remote_authority_and_control_characters(self):
        for url in ('https://@example.org/file', 'https://example.org:bad/file',
                    'https://exam\nple.org/file', 'https://example.org:99999/file'):
            with self.subTest(url=url), self.assertRaises(ValueError):
                cli.source_identity(url)

    def test_arguments_preserve_url_and_bound_download(self):
        url = 'https://www.instagram.com/p/DWfipnmjYjo/?x=$(touch%20no)'
        with patch.object(cli, 'require', return_value='/bin/yt-dlp'):
            args = cli.download_args(url, Path('/tmp/with spaces'), '/bin/ffmpeg')
        self.assertEqual(args[-2:], ['--', url])
        for flag in ('--ignore-config', '--no-cookies-from-browser', '--no-playlist'):
            self.assertIn(flag, args)
        self.assertEqual(args[args.index('--playlist-end') + 1], '1')

    def test_cache_hit_never_downloads_or_loads_model(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(cli, 'CACHE', Path(temp)):
            url = 'https://example.com/video'
            record = {'source': url, 'model': 'Parakeet v3', 'text': 'Exact raw text.'}
            cli.cache_path(url, 'v3', True).write_text(json.dumps(record))
            with patch.object(cli, 'require', side_effect=AssertionError('cache needs no tools')):
                result = cli.transcribe(url, 'v3')
            self.assertEqual(result['text'], record['text'])
            self.assertTrue(result['cached'])
            self.assertNotEqual(cli.cache_path(url, 'v2', True), cli.cache_path(url, 'v3', True))

    def test_local_change_invalidates_cache(self):
        with tempfile.TemporaryDirectory() as temp:
            media = Path(temp) / 'media.wav'
            media.write_bytes(b'one')
            before = cli.cache_path(str(media), 'v3', False)
            media.write_bytes(b'different')
            self.assertNotEqual(before, cli.cache_path(str(media), 'v3', False))

    @unittest.skipUnless(shutil.which('ffmpeg') and shutil.which('ffprobe'), 'needs FFmpeg')
    def test_empty_resampled_output_never_reaches_asr(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(cli, 'REPO', Path(temp)):
            media = Path(temp) / 'one sample.wav'
            with wave.open(str(media), 'wb') as audio:
                audio.setparams((1, 2, 48000, 0, 'NONE', 'NONE'))
                audio.writeframes(b'\x00\x00')
            engine = Path(temp) / '.build/release/parakeet-baseline'
            engine.parent.mkdir(parents=True)
            engine.touch()
            with self.assertRaisesRegex(RuntimeError, 'ffmpeg failed'):
                cli.transcribe(str(media), 'v3', no_cache=True)

    def test_failed_downloader_terminates_its_process_group(self):
        with tempfile.TemporaryDirectory() as temp:
            pipe = Path(temp) / 'child'
            os.mkfifo(pipe)
            reader = os.open(pipe, os.O_RDONLY | os.O_NONBLOCK)
            self.addCleanup(os.close, reader)
            script = """
import os, sys, time
fd = os.open(sys.argv[1], os.O_WRONLY)
if os.fork() == 0:
    time.sleep(3)
    os._exit(0)
os._exit(7)
"""
            with self.assertRaisesRegex(RuntimeError, 'failed'):
                cli.run([sys.executable, '-c', script, pipe])
            ready, _, _ = select.select([reader], [], [], 1)
            self.assertEqual(ready, [reader], 'downloader child kept its pipe open')
            self.assertEqual(os.read(reader, 1), b'')

    def test_failed_process_and_timeout_are_errors(self):
        with self.assertRaises(RuntimeError):
            cli.run([sys.executable, '-c', 'raise SystemExit(7)'])
        with self.assertRaises(subprocess.TimeoutExpired):
            cli.run([sys.executable, '-c', 'import time; time.sleep(30)'], timeout=0.1)


class TranscriptPipelineTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.media = self.root / "åäö $ [film] #1.wav"
        self.media.write_bytes(b'one')
        self.binary = self.root / '.build/release/parakeet-baseline'
        self.binary.parent.mkdir(parents=True)
        self.binary.touch()
        self.record = {'text': 'Räksmörgås!', 'audioSeconds': 1, 'engineMilliseconds': 40}
        self.probe = {'streams': [{'codec_type': 'audio'}], 'format': {'duration': '1'}}
        self.cache = self.root / 'cache'
        for mock in (patch.object(cli, 'CACHE', self.cache), patch.object(cli, 'REPO', self.root),
                     patch.object(cli, 'require', side_effect=lambda name: name),
                     patch.object(cli, 'run', side_effect=self.run_tool),
                     patch.object(subprocess, 'run', side_effect=self.run_probe)):
            mock.start()
            self.addCleanup(mock.stop)

    def run_probe(self, args, **kwargs):
        self.assertEqual(args[-1], str(self.media.resolve()))
        return subprocess.CompletedProcess(args, 0, stdout=json.dumps(self.probe))

    def run_tool(self, args):
        if args[0] == self.binary:
            args[args.index('--results-json') + 1].write_text(json.dumps([self.record]))
        else:
            self.assertEqual(args[args.index('-i') + 1], self.media.resolve())

    def transcribe(self, **kwargs):
        return cli.transcribe(str(self.media), 'v3', **kwargs)

    def test_equal_size_replacement_preserving_mtime_invalidates_cache(self):
        self.transcribe()
        stat = self.media.stat()
        other = self.root / 'new.wav'
        other.write_bytes(b'two')
        os.utime(other, ns=(stat.st_atime_ns, stat.st_mtime_ns))
        other.replace(self.media)
        self.record['text'] = 'Ny inspelning'
        self.assertEqual(self.transcribe()['text'], 'Ny inspelning')

    def test_corrupt_cache_is_rebuilt_from_the_source(self):
        original = self.transcribe()
        cached, = self.cache.iterdir()
        for data in ('{', '[]', '[' * 2000, json.dumps(dict(original, duration_seconds=-1)),
                     json.dumps(dict(original, asr_seconds=float('nan'))),
                     json.dumps(dict(original, schema_version=99)),
                     json.dumps(dict(original, text='\ud800')),
                     json.dumps(dict(original, title=[])),
                     json.dumps(dict(original, title=None)),
                     json.dumps(dict(original, source_id={}))):
            with self.subTest(data=data[:30]):
                cached.write_text(data)
                result = self.transcribe()
                self.assertFalse(result['cached'])
                self.assertEqual(json.loads(cached.read_text())['text'], 'Räksmörgås!')

    def test_concurrent_refreshes_publish_only_complete_transcripts(self):
        self.transcribe()
        self.record['text'] = 'Ny text'
        gate = threading.Barrier(2, timeout=5)

        def publish(result, handle, **kwargs):
            encoded = json.dumps(result, **kwargs)
            handle.write(encoded[:10])
            handle.flush()
            gate.wait()
            self.assertEqual(self.transcribe()['text'], 'Räksmörgås!')
            gate.wait()
            handle.write(encoded[10:])

        with patch.object(json, 'dump', side_effect=publish), ThreadPoolExecutor(max_workers=2) as pool:
            writes = [pool.submit(self.transcribe, refresh=True) for _ in range(2)]
            for write in writes:
                self.assertEqual(write.result()['text'], 'Ny text')
        self.assertEqual(self.transcribe()['text'], 'Ny text')
        self.assertTrue(self.transcribe()['cached'])
        self.assertEqual(len(list(self.cache.iterdir())), 1)

    def test_failed_cache_write_preserves_previous_result_and_removes_partial_file(self):
        self.transcribe()
        cached, = self.cache.iterdir()
        old = cached.read_bytes()
        self.record['text'] = 'Ny text'

        def fail_write(result, handle, **kwargs):
            handle.write('{"text":')
            raise OSError('disk full')

        with patch.object(json, 'dump', side_effect=fail_write):
            self.assertEqual(self.transcribe(refresh=True)['text'], 'Ny text')
        self.assertEqual(cached.read_bytes(), old)
        self.assertEqual(list(self.cache.iterdir()), [cached])

    def test_invalid_engine_records_fail_without_caching(self):
        valid = self.record
        for record in ({}, None, dict(valid, text=None), dict(valid, text='\ud800'),
                       dict(valid, audioSeconds=0),
                       dict(valid, engineMilliseconds=-1), dict(valid, audioSeconds=float('inf'))):
            with self.subTest(record=record):
                self.record = record
                with self.assertRaises((ValueError, RuntimeError)):
                    self.transcribe()
                self.assertFalse(self.cache.exists())

    def test_malformed_probe_fails_before_decode(self):
        for info in (None, {'streams': [None]}, {'streams': None},
                     dict(self.probe, format={'duration': None}),
                     dict(self.probe, format={'duration': True})):
            with self.subTest(info=info):
                self.probe = info
                with self.assertRaises((ValueError, RuntimeError)):
                    self.transcribe()
                cli.run.assert_not_called()

    def test_invalid_fetch_metadata_never_reaches_probe(self):
        def download(args):
            directory = Path(args[args.index('--output') + 1]).parent
            (directory / 'media.wav').touch()
            (directory / 'metadata.json').write_text('{"title": ["wrong"]}')

        cli.run.side_effect = download
        with self.assertRaises(ValueError):
            cli.transcribe('https://example.com/film?å=ä&ö=1', 'v3')
        subprocess.run.assert_not_called()

    def test_silence_is_a_valid_empty_transcript(self):
        self.record['text'] = ''
        self.assertEqual(self.transcribe(no_cache=True)['text'], '')
        self.assertFalse(self.cache.exists())


if __name__ == '__main__':
    unittest.main()
