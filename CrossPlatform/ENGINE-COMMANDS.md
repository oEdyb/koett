# Engine command verification

Only CrossPlatform changed. No commits, install, or host Koett execution. The private koettengine lab is stopped.

## Real command responses

`koett history-delete engine-delete`
```json
{"id":"engine-delete","ok":true}
```

`koett fix-word engine-fix keutt Koett`
```json
{"id":"engine-fix","ok":true,"text":"Koett makes dictation."}
```

`koett settings-reload`
```json
{"ok":true}
```

`koett microphones`
```json
{"devices":[{"id":"alsa:null","label":"Discard all samples (playback) or generate zero samples (capture)"},{"id":"alsa:lavrate","label":"Rate Converter Plugin Using Libav/FFmpeg Library"},{"id":"alsa:samplerate","label":"Rate Converter Plugin Using Samplerate Library"},{"id":"alsa:speexrate","label":"Rate Converter Plugin Using Speex Resampler"},{"id":"alsa:jack","label":"JACK Audio Connection Kit"},{"id":"alsa:oss","label":"Open Sound System"},{"id":"alsa:pipewire","label":"PipeWire Sound Server"},{"id":"alsa:pulse","label":"PulseAudio Sound Server"},{"id":"alsa:speex","label":"Plugin using Speex DSP (resample, agc, denoise, echo, dereverb)"},{"id":"alsa:upmix","label":"Plugin for channel upmix (4,6,8)"},{"id":"alsa:vdownmix","label":"Plugin for channel downmix (stereo) with a simple spacialization"},{"id":"alsa:default","label":"Default ALSA Output (currently PipeWire Media Server)"},{"id":"alsa:usbstream:CARD=NVidia","label":"HDA NVidia"},{"id":"alsa:usbstream:CARD=Generic","label":"HD-Audio Generic"},{"id":"alsa:sysdefault:CARD=Generic_1","label":"HD-Audio Generic, ALC1220 Analog"},{"id":"alsa:front:CARD=Generic_1,DEV=0","label":"HD-Audio Generic, ALC1220 Analog"},{"id":"alsa:usbstream:CARD=Generic_1","label":"HD-Audio Generic"},{"id":"alsa:sysdefault:CARD=O2","label":"OBSBOT Meet 2, USB Audio"},{"id":"alsa:front:CARD=O2,DEV=0","label":"OBSBOT Meet 2, USB Audio"},{"id":"alsa:usbstream:CARD=O2","label":"OBSBOT Meet 2"},{"id":"alsa:sysdefault:CARD=USB","label":"RØDE PodMic USB, USB Audio"},{"id":"alsa:front:CARD=USB,DEV=0","label":"RØDE PodMic USB, USB Audio"},{"id":"alsa:usbstream:CARD=USB","label":"RØDE PodMic USB"},{"id":"alsa:sysdefault:CARD=Dongle","label":"Audeze Maxwell Dongle, USB Audio"},{"id":"alsa:front:CARD=Dongle,DEV=0","label":"Audeze Maxwell Dongle, USB Audio"},{"id":"alsa:usbstream:CARD=Dongle","label":"Audeze Maxwell Dongle"},{"id":"alsa:hw:CARD=2,DEV=0","label":"HD-Audio Generic, ALC1220 Analog"},{"id":"alsa:plughw:CARD=2,DEV=0","label":"HD-Audio Generic, ALC1220 Analog"},{"id":"alsa:hw:CARD=2,DEV=2","label":"HD-Audio Generic, ALC1220 Alt Analog"},{"id":"alsa:plughw:CARD=2,DEV=2","label":"HD-Audio Generic, ALC1220 Alt Analog"},{"id":"alsa:hw:CARD=3,DEV=0","label":"OBSBOT Meet 2, USB Audio"},{"id":"alsa:plughw:CARD=3,DEV=0","label":"OBSBOT Meet 2, USB Audio"},{"id":"alsa:hw:CARD=4,DEV=0","label":"RØDE PodMic USB, USB Audio"},{"id":"alsa:plughw:CARD=4,DEV=0","label":"RØDE PodMic USB, USB Audio"},{"id":"alsa:hw:CARD=5,DEV=0","label":"Audeze Maxwell Dongle, USB Audio"},{"id":"alsa:plughw:CARD=5,DEV=0","label":"Audeze Maxwell Dongle, USB Audio"}],"ok":true}
```

`koett models`
```json
{"models":[{"downloaded":false,"downloading":null,"id":"cohere_transcribe_2","languages":["ar","de","el","en","es","fr","it","ja","ko","nl","pl","pt","vi","zh"],"name":"Cohere Transcribe 2.0 · 2B · 14 languages","recommended":false,"selected":false,"size":2353005710},{"downloaded":false,"downloading":null,"id":"cohere_transcribe_2_nano","languages":["ar","de","el","en","es","fr","it","ja","ko","nl","pl","pt","vi","zh"],"name":"Cohere Transcribe 2.0 Nano · 450M · Fast","recommended":false,"selected":false,"size":528441134},{"downloaded":true,"downloading":null,"id":"parakeet_v3","languages":["en","es","fr","de","bg","hr","cs","da","nl","et","fi","el","hu","it","lv","lt","mt","pl","pt","ro","sk","sl","sv","ru","uk"],"name":"Parakeet v3 600M · Multilingual incl. Swedish","recommended":false,"selected":false,"size":487855297},{"downloaded":true,"downloading":null,"id":"compact","languages":["en"],"name":"Parakeet 110M · English","recommended":true,"selected":true,"size":104981681},{"downloaded":false,"downloading":null,"id":"nemotron","languages":["en"],"name":"Nemotron 0.6B · 560 ms · Experimental","recommended":false,"selected":false,"size":464588905}],"ok":true}
```

`koett model-use parakeet_v3`
```json
{"ok":true,"status":"change_requested"}
```

`koett model-download nemotron`
```json
{"ok":true,"status":"download_requested"}
```

`koett model-cancel nemotron`
```json
{"ok":true}
```

`koett fix-word engine-common cat Katt`
```json
{"confirm": true, "error": "“cat” is an everyday word. Adding it changes every “cat” you say.", "ok": false}
```

`koett fix-word engine-common cat Katt --confirm` → `{"id":"engine-common","ok":true,"text":"I saw a Katt today."}`

`koett watch` during lab start/cancel:
```json
{"level":0.7611501897262354,"mode":"dictation","seconds":0.561393548,"state":"recording"}
```

22.325 lines/second under the lab CPU limit. Initial/idle/start/cancel/output-close/app-quit checks passed. A unit test fills a stalled socket and verifies that the reader is dropped without waiting.

## Checks

All cargo commands used the requested SHERPA_ONNX_LIB_DIR and CARGO_TARGET_DIR.

- `cargo build --release --locked --bin koett`: exit 0; Finished release profile [optimized], 50.75 s.
- `cargo check --locked --lib --features ask`: exit 0; Finished dev profile, 27.96 s.
- `python3 scripts/guardrails.py --fmt --clippy`: exit 0; Guardrails passed (232 Rust files); clippy completed without warnings.
- `python3 scripts/generate_supply_chain_inventory.py --check`: exit 0.
- `cargo test --locked --lib model::`: 29 passed, 0 failed, 1 ignored (existing local cache latency probe).
- `cargo test --locked --lib linux::engine_`: 2 passed, 0 failed.
- `cargo test --locked --lib history::store::deletion_tests`: 1 passed, 0 failed.
- `cargo test --locked --lib linux::control::tests`: 5 passed, 0 failed.
- `cargo test --locked --lib linux::cli::tests`: 2 passed, 0 failed.
- `cargo test --locked --lib linux::recording_overlay::timeline::tests`: 8 passed, 0 failed.
- `git diff --check`: exit 0.

Lab checks also passed: every new command, download/cancel, bad IDs/arguments, missing sentences, common-word confirmation, offline history/fix/microphones, and offline errors for commands requiring the app. Settings reload enabled/disabled copied autostart, rejected malformed JSON, and recovered after restoring settings. Old v3 model copy loaded without downloading. The replacement v3 tar passed its archive hash and all eight ASR file byte counts/hashes. Replacement v2 streamed hash: 482440461 bytes, 6fc4426b54aa549a0019b8a75b8dea59164e71790a37ac56a045ad57f915f714; ONNX hashes matched the immutable Hugging Face revision.

## Limits and decisions

- Disk: 5.6 GB initially; 1.4–1.5 GB after final checks. Further builds/lab work stopped at the required 2 GB floor. Full command smoke predates final watch duration/meeting-state/subscriber pruning and actual-active selection refinements; those passed compilation/unit checks, but their final lab rerun was blocked by the disk floor.
- Ask feature compiles; live Ask/meeting watch and actual shortcut registration were not exercised. The private lab lacks an installed Koett portal app ID. Existing shortcut backend reload paths remain in place.
- This checkout already replaces v2 with Cohere Nano (parakeet_v2 is an alias). Both archived manifests are repaired, but v2 runtime loading cannot be exercised through the current catalog.
- Kept the archive installer: its manifest accepts one archive plus VAD, not direct Hugging Face file downloads. New archives are pinned; old complete file sets remain separately accepted.
- Fix-word follows the current view: corrections go to Corrections.json and the response; SQLite retains the original transcript. Dictionary learning applies to the next dictation.
- Model download does not select. Model use follows the existing switch path. Models reports the actual active selection, including fallback.

## Changed files

- `CrossPlatform/ENGINE-COMMANDS.md`
- `CrossPlatform/README.md`
- `CrossPlatform/model-manifests/README.md`
- `CrossPlatform/model-manifests/parakeet-tdt-600m-v2-int8-legacy.json`
- `CrossPlatform/model-manifests/parakeet-tdt-600m-v2-int8.json`
- `CrossPlatform/model-manifests/parakeet-tdt-600m-v3-int8-legacy.json`
- `CrossPlatform/model-manifests/parakeet-tdt-600m-v3-int8.json`
- `CrossPlatform/scripts/guardrails.py`
- `CrossPlatform/src/history/store.rs`
- `CrossPlatform/src/linux.rs`
- `CrossPlatform/src/linux/cli.rs`
- `CrossPlatform/src/linux/control.rs`
- `CrossPlatform/src/linux/engine_commands.rs`
- `CrossPlatform/src/linux/engine_watch.rs`
- `CrossPlatform/src/linux/recording_overlay.rs`
- `CrossPlatform/src/linux/timeline.rs`
- `CrossPlatform/src/linux/window.rs`
- `CrossPlatform/src/model.rs`
- `CrossPlatform/src/model/compat.rs`
- `CrossPlatform/src/model/downloads.rs`
- `CrossPlatform/src/model/tests.rs`
- `CrossPlatform/supply-chain/generated/inventory.json`
- `CrossPlatform/supply-chain/generated/koett-source.cdx.json`
- `CrossPlatform/supply-chain/generated/notice-gaps.json`
- `CrossPlatform/supply-chain/inventory-policy.json`
