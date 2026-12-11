## Completed feature inventory

### Core dictation

- Koett is a hidden menu-bar Login Item with no Dock icon or main window.
- A hidden Edit main menu gives the API key, model, and endpoint prompts
  working Command-X, -C, -V, and -A. Do not remove it when trimming menus.
- Toggle recording is the default. Either Option key is the default shortcut.
- Hold mode remains available from the menu.
- The menu records and saves custom dictation, media, and Ask shortcuts.
- In Toggle mode, a plain modifier tap controls dictation and a
  modifier-plus-key chord can control another feature. Hold mode rejects that
  prefix conflict because recording starts on modifier-down.
- One active Core Graphics event tap receives modifier changes and mouse presses. AppKit
  receives ordinary key-down and key-up events. If macOS disables the event
  tap, Koett resyncs the physical modifier state before it continues; that resync
  counts a key as held if either `keyState` or the session's device flags say so.
- A mouse press while the modifier is down, or a modifier change during a drag,
  is Option-click or Option-drag, not a tap. The existing event tap needs no extra
  permission.
- A tap while transcribing is ignored. A new recording requires a new tap after
  the prior result completes; recording never starts from a queued tap.
- Modifier-only shortcuts use the event's device-specific left/right flag as
  their primary state. Do not replace this with a second
  `CGEventSource.keyState` check: that check returned `false` during real Right
  Option down events on this Mac.
- Recording sounds are off by default. Sound Settings persists an explicit toggle
  and a shared 0–100% volume (50% initially). The slider is disabled while muted
  or capturing; releasing it previews the start cue. Start is a soft 440 Hz tone;
  stop uses Basso. No historical Mac sound preference existed, so untouched
  upgrades also become silent. Optional playback failures never block dictation.
- After the stop sound, the same pill keeps the frozen, dimmed strip with a
  spinner until the text is pasted or an error replaces it. A too-short
  recording shows nothing. Every pill state is one 300×48 row; nothing ever
  grows taller. A successful paste morphs the pill in place (0.24 s crossfade)
  into the coral mark, a one-line transcript preview and **Copy** on the
  right. It stays 1.75 s, or for as long as it is hovered, then fades out over
  0.25 s. A paste failure verifies the clipboard's transcript (and drawing, if any).
  Verified recovery shows `Copied to clipboard` with the same Done timing and
  hover hold. Failed clipboard verification keeps `Copy failed` with **Paste**
  and **Copy** until acted on. Newer clipboard copies are never overwritten.
  Linux and Windows differ in three ways. Only a text-only result can become
  `Copied to clipboard`; one with a drawing keeps `Not pasted · saved` with
  **Paste** and **Copy**, as does a failed clipboard or history. They copy the
  text again if it isn't there, so a copy made in that instant could be
  replaced. And the sticky row says `Not pasted · saved`, not `Copy failed`.
  Errors that hold text or audio to rescue also stay until clicked; other
  errors leave after five seconds. Reduce Motion skips the morph and fade.
- A nonactivating bottom-center 300×48 pill shows a fixed-width strip of the
  last 9.6 seconds of real microphone levels (64 columns of 150 ms; see
  `docs/pill-timeline.md`) and elapsed wall time. The strip is full width from
  the first frame and slides left continuously; it never grows or re-bins, so
  20 minutes looks like 5 seconds. It stays above apps without taking keyboard focus and
  follows the system light or dark appearance.
- Hovering a dictation pill keeps its waveform fixed and replaces the timer
  with one right-side cancel icon. History stays in the menu and window.
  Recording Pause and Resume have no UI, shortcut, or script command.
  The same cancel icon remains available while transcribing. Esc also cancels;
  its monitor exists only while a dictation records or transcribes and never
  consumes Esc. Each dictation has its own session ID, so a stale Cancel never
  touches the next one. Cancel applies until delivery begins. It deletes the
  audio without pasting or saving text, then morphs to `Cancelled` and fades
  after 1.75 seconds, even while hovered. Clicking the waveform only supports
  dragging; only the cancel icon cancels. Ask recordings have no hover action.
- The Microphone submenu selects a persistent Core Audio device UID for dictation
  and Ask. System Default resolves the current macOS input at recording start.
  An unavailable explicit selection is replaced by an available built-in input,
  then the system default or first available input, and the replacement is saved.
  Startup, device/default/alive changes, wake and app activation refresh the choice;
  recording start checks again. System Default remains a mode when selected.
  No available input is shown explicitly and recording fails visibly.
  A lost active input stops the current recording and retains its audio; fallback
  applies to the next session and never mixes devices inside one recording.
  The same stop applies, polled four times a second, to a render or file-write
  failure at once, to a changed format or stopped device after 2 s, and to no
  audio for 5 s while not paused. A failed Nemotron backup file alone does not
  stop a healthy live capture. Stopping with no frames after a second or more
  shows `No audio from microphone` instead of the silent too-short path.
  Multichannel inputs are mixed to mono from the channels carrying signal, so a
  microphone on any interface input is recorded and metered.
  Device choice does not change the macOS default. Both Nemotron capture and its
  recovery WAV use the same resolved device and fresh hardware format.
- Recording Limit is one menu setting: 10, 30, 60 (default), or 120 minutes.
  It counts captured audio, excluding paused time, and is fixed for each session.
  About a minute before it ends, the existing pill says `1 min left` once for
  five seconds and makes one accessibility announcement, keeping its size,
  clock and hover actions. At the limit, normal Stop transcribes, pastes and
  saves once. No extra permission is required.
- Koett records a temporary 16 kHz mono Float32 WAV. Audio is deleted after
  transcription or recovery.
- If local ASR fails, Koett moves the WAV to
  `~/Library/Application Support/Koett/Failed Recordings/`, shows a visible
  failure, and adds **Open Failed Recordings** to the menu. Successful ASR still
  deletes audio, including clipboard or paste failures.
- Completed dictation uses the shared transcript persistence and recovery path
  below, including raw text when cleanup returns an empty result.
- One final transcript is copied and pasted into the focused app with
  Command-V. Koett does not show live partial dictation text.
- Successful paste is posted before transcript storage begins. Clipboard or
  paste failure still saves the final result once and never starts ASR recovery.
- Koett has no account or telemetry.

### Local speech engines

- Cohere Transcribe 2.0 Nano is the default. It runs on cohere-metal on macOS
  26+ when its exported weights are in
  `~/Library/Application Support/Koett/Models/cohere-metal-nano-q8q4`. Without
  them, or after any engine error, it runs through FluidAudio `0.18.6`, loaded
  only then. The GPU stays warm only while Koett records.
  Both Cohere models download once and prewarm at startup. Nano downloads
  about 505 MB. The optional 2B model downloads about 4 GB.
- Cohere uses clean output for dictation, Ask, and Nemotron recovery.
  Media uses verbatim output. Clips under four seconds use explicit English,
  and longer clips use language detection. Choose Parakeet v3 for Swedish.
  cohere-metal gives dictation word times for drawing links; FluidAudio's
  Cohere has none, so links then use Koett's time estimate. Dictionary spelling corrections still apply.
- On the M5 MacBook Air (24 GiB), Nano's automatic and explicit English prompts
  returned identical text on three 1–3 second English excerpts from LibriSpeech
  and FLEURS. The explicit prompt keeps the short-clip language predictable.
  The warmed release adapter decoded those excerpts in 103–129 ms and the
  full 5.855-second LibriSpeech fixture in 189 ms, including WAV reading.
- Compatible 16 kHz mono PCM WAV recordings of at most fifteen minutes use
  bounded chunk reads into Float32 samples outside the main actor. The reader
  must collect every expected frame, including after a short read. Other formats
  and longer files use FluidAudio's file resampler for Cohere and URL
  transcription for Parakeet.
- Buffered Parakeet dictation and Ask recordings pass through FluidAudio's Silero VAD
  before ASR (threshold 0.5, 0.5 s minimum silence, 0.25 s minimum speech,
  0.25 s padding). Each silence longer than 0.4 s keeps only its first and last
  0.2 s; shorter pauses stay whole. No detected speech returns empty text
  without running ASR and without a warning. The detector loads in the
  background after Parakeet is ready and never delays readiness; until it is
  loaded, or after a load or run failure, the full recording goes to ASR.
  Token timings are mapped back to the original recording clock. Media and the
  URL path are not trimmed.
- Nemotron Streaming EN 0.6B at the 560 ms configuration is an experimental
  menu option. It processes microphone audio while the user speaks.
- Nemotron live storage allocates five-second chunks on its consumer thread as
  audio arrives, rather than preallocating the configured duration. The audio
  callback only copies into prepared chunks. A one-second buffer margin lets
  the capture poll Stop normally at the selected limit without overflowing.
- Every Nemotron recording also keeps a complete temporary WAV. Cohere Nano
  recovers dictation after capture, streaming, or finalization fails, and
  handles Ask and media when Nemotron is selected.
- Model changes restart Koett. The model flags override one launch. The legacy
  `--parakeet` flag now selects Cohere Nano, as does a saved `parakeet` preference.
- A saved WAV in Failed Recordings can be retried through Transcribe Media File
  with the current offline model. The saved source WAV remains available.
- Pause drops both Nemotron live and backup buffers before storage. It does
  not finalize/reset the stream; resume continues the same ordered audio clock.
  Buffered dictation has the same drop-before-storage pause behavior.
- The repo includes standalone audio, corpus, noise, Apple Speech, Parakeet,
  and Nemotron benchmark executables. These harnesses stay separate from the
  small production app path.
- Direct ASR output is the default. S1-mini by Superwhisper is an optional
  local cleanup mode because every tested quantization and style removed
  uncertainty in at least one meaning test.
- `Formatting: Raw…` or `Formatting: S1-mini…` opens one small transient AppKit
  popover. It stays open while the user changes Output, Styling, Structure, and
  Context, then closes on Escape or an outside click. The Output control alone
  enables or disables S1-mini; formatting choices can be prepared while Raw is
  active.
- The popover exposes all official S1-mini controls: Styling (Casual,
  Semi-casual, Semi-formal, Formal), Structure (Prose, Lists), and Context
  (General, Email).
- S1-mini uses the official Q4_K_M GGUF, exact control line, thinking disabled,
  greedy decoding, and the measured N7/M48 llama.cpp configuration. The first
  enable downloads and verifies the 462 MiB model. `llama-server` must be
  installed through `brew install llama.cpp`.
- Koett keeps S1-mini loaded while the mode is active. Any cleanup error falls
  back to raw text. History stores both the raw and cleaned transcript. The
  benchmark and full measurements are in `Benchmarks/S1Mini/`.

### Focused media transcription

- The default shortcut is Control-Shift-T and can be rebound.
- Koett reads the focused Chrome or Safari page URL and gives one HTTP or HTTPS
  item to `yt-dlp`. YouTube, TikTok, Instagram, X, Vimeo, Facebook, Twitch, and
  SoundCloud get clear source labels; other supported sites use their hostname.
- `yt-dlp` and FFmpeg fetch and convert temporary audio. `--no-playlist` plus
  `--playlist-end 1` bounds the request to one item. Koett does not read browser
  cookies. The warmed local batch model transcribes the audio in the
  background, then Koett deletes it.
- Koett rejects live media and media longer than three hours, caps the fetched
  source at 2 GiB, uses a 30-second network socket timeout, and stops the full
  fetch after 30 minutes. Task cancellation also terminates the child process.
- Each result is saved in Koett's local transcript history with its source URL,
  title, and text. If that save fails, shared transcript recovery retains the
  same details and the pill reports the fallback or storage warning.
- The existing pill shows fetch and transcription progress. The 300×48 result
  shows Koett's coral waveform mark, one normalized transcript preview line
  with a trailing ellipsis, and a **Copy** button on the right. Copy shows
  **Copied** and the pill fades one second later. The media result fades by
  itself after ten seconds, longer while hovered; the menu keeps the latest
  result.
- Do not bundle third-party platform logos in the first version. Their trademark
  rules differ; TikTok requires prior written permission, and YouTube's in-app
  icon rules require a link back to YouTube content. Known platform names use
  exact root-domain or subdomain boundaries for saved metadata. Unknown sites
  use their hostname. Spoofed lookalike hosts never receive a known label.
- A live user-owned 4:11 video fetched and converted in 2.19 seconds. Warmed
  Parakeet ASR took 0.646 seconds at 388.8x real time with 0.973 confidence.
- Platform terms and source rights remain distribution constraints. Describe
  this as user-directed processing for media the user owns or may process. Use
  “supported media”; do not promise that every page or protected item works.

### Koett Ask

- The default shortcut is Control-Shift-Space and can be rebound.
- The first press starts a local voice question and captures one JPEG from the
  active display. The second press stops recording and sends the request.
- Ask uses the warmed local batch model for the question. Its completed
  question uses shared transcript persistence before later cancellation or cloud
  work. A storage warning stays visible in the panel independently of its phase.
- ScreenCaptureKit keeps one image in memory. Koett does not save it. The panel
  says **Screen included** so the cloud boundary is visible.
- Ask streams the response into a right-side floating panel that stays above
  apps, spaces, Stage Manager, and full-screen apps. It can see the captured
  frame but cannot click, type, or control other apps.
- The provider-neutral client supports Groq, OpenRouter, and a custom
  OpenAI-compatible HTTPS chat-completions endpoint.
- Current defaults are Groq `qwen/qwen3.6-27b`, OpenRouter
  `~openai/gpt-latest`, and no custom model. The menu can change the provider,
  model, custom endpoint, and API key.
- The request does not set `max_tokens` or `max_completion_tokens`. The selected
  provider controls its output limit. Length is controlled by the system prompt
  instead: the answer in one sentence, then why in the fewest words, a list or
  code only for steps, comparisons, or code, and 120 words unless the user asks
  for detail. Ask is a general quick-answer tool; the screen is context, not
  the subject. Temperature is 0.4.
  The prompt tells the model that the question is a raw speech-to-text
  transcript, so it reads for intent and resolves misheard words against the
  screen instead of commenting on them.
- Provider API keys stay in macOS Keychain. Never put keys in source,
  `AGENTS.md`, README, logs, screenshots, commits, or test fixtures.
- The local renderer supports sanitized GFM, headings, lists, task lists,
  quotes, links, tables, emphasis, strike-through, inline code, highlighted
  fenced code, and inline or block LaTeX math.
- Marked `18.0.10`, KaTeX `0.18.4`, highlight.js `11.12.0`, and DOMPurify
  `3.4.14` are pinned inside the app. A strict Content Security Policy blocks
  runtime network access. WebKit uses a nonpersistent data store.
- The WebKit answer surface disables its opaque background and uses a clear
  under-page color so Markdown appears directly on Liquid Glass. A snapshot
  regression test checks that an unused answer pixel has alpha below `0.05`.
- Pressing Ask while a response is running cancels it and starts a new question.
- Normal dictation does not use Ask, ScreenCaptureKit, WebKit, or a cloud model.

### Optional spoken Ask replies

- Cartesia Sonic 3.5 is the first TTS adapter. Speech is optional and off by
  default for public installs.
- The Cartesia key stays in macOS Keychain. The menu selects Katie, Skylar,
  Jameson, Gemma, or Archie.
- Ask opens one Cartesia WebSocket while the user is still recording. This
  hides the connection setup behind local question capture and transcription.
- Complete response sentences stream to Cartesia while the full text answer
  continues to render. AVFoundation plays raw 44.1 kHz Float32 PCM.
- Koett speaks at most the opening paragraph or three sentences. It strips
  Markdown and URLs and stops before code fences or detailed sections.
- Starting dictation, media transcription, or another Ask stops speech
  immediately. A TTS failure must never stop or hide the text answer.
- The stable model ID is `sonic-3.5-2026-05-04`. A real persistent-WebSocket
  benchmark produced first audio in 96.5, 83.3, 84.6, 86.1, and 81.8 ms after
  each first sentence was sent. Socket setup took 126.5 ms and was hidden
  behind recording. This passes the sub-300 ms first-audio product gate.

### Packaging and permissions

- `/Applications/Koett.app` uses bundle ID `com.olledyberg.Koett`, runs as an
  accessory app, and registers through `SMAppService.mainApp`.
- Koett requires Microphone and Accessibility for normal dictation. Media tab
  detection also needs browser automation access when macOS requests it. Ask
  needs Screen Recording.
- First run uses the existing pill and menu to show permission checks, exact
  model download percentages, model load, warm-up, ready state, and short
  errors. Permission errors include direct System Settings actions and Retry.
- `install-macos.sh` builds and verifies a staged release app before it stops
  the installed app. It then makes an atomic same-volume replacement, verifies
  the final signature, keeps the existing Login Item registered, and launches
  Koett. Any failure
  after replacement restores the previous app and Login Item.
- The installer prefers Developer ID Application, then Apple Development, then
  ad-hoc signing. It enables hardened runtime with the audio-input and Apple
  Events entitlements. The public `v0.1.1` ZIP is signed by
  `Developer ID Application: Dyberg & Co AB (LF8KF3G42Q)`, notarized, and
  stapled.
- Keep one stable signing identity. An ad-hoc or changing identity makes
  macOS ask for every permission again after an update; over an Apple-signed
  install the installer refuses that change unless
  `KOETT_ALLOW_SIGNATURE_CHANGE=1`. Startup and menus never raise a system
  prompt; the permissions window's Allow button does, and so does a first
  drawing or Ask capture before Screen Recording is granted. See
  [Mac permission prompts](mac-permissions.md).

### Recording feedback accessibility

- The recording pill has one stable `AXStaticText` element with the label
  `Koett status` and value `Recording`. Its 30 Hz timeline redraw
  never changes the accessibility value. Each action-row button is its own
  `AXButton`.
- Status, done and not-pasted states are static text. Download progress and
  long-dictation decode progress are an `AXProgressIndicator` with a numeric
  0...1 value and a spoken percentage.
- When macOS Reduce Motion is on, the meter keeps sampling at 30 Hz so the
  timeline has no gaps, but the pill redraws once per second and the spinner
  stops. Koett observes the workspace display-options notification so a live
  recording follows a settings change.
- The menu ends with a disabled `Koett <version>` item read from the bundle.
- The menu keeps the latest result or failure after its transient pill closes.
  This state is session-only; durable transcript recovery remains in the
  transcript and failed-transcript stores.
- This implementation follows Apple's current
  [AppKit custom-control guidance](https://developer.apple.com/documentation/appkit/custom-controls),
  [`NSAccessibilityProtocol`](https://developer.apple.com/documentation/appkit/nsaccessibilityprotocol),
  and
  [`accessibilityDisplayShouldReduceMotion`](https://developer.apple.com/documentation/appkit/nsworkspace/accessibilitydisplayshouldreducemotion).
  Apple does not publish an exact reference implementation for a nonactivating
  dictation pill. Koett therefore uses the smallest direct AppKit solution from
  those APIs. FluidAudio 0.18.6 is not part of this UI path and remains pinned.

### Failed meetings

- A meeting that fails to transcribe or save opens its own panel beside the
  pill. It stays until closed or a retry succeeds, even during dictation.
  Linux uses `FailureState` and macOS uses `MeetingFailureState`.
- The panel claims the recording is safe only when every captured track in the
  seal is on disk at its sealed size. Reasons never show paths or file names.
- Retry sends the existing `recover` command. After a restart, the newest
  failed meeting returns unless it was closed. A recording kept without a
  transcript on purpose is not a failure.
- Recording starts immediately. Linux downloads a missing Parakeet v3 in the
  background. macOS checks the worker's model files by size and downloads
  missing ones from `Models.tsv`. Transcription waits for verification and
  replacement of damaged files.

### Transcript persistence and recovery

- Dictation, completed Ask questions, and failed media saves share one persistence
  boundary. Records preserve a stable ID, timestamp, model, text, and optional
  raw text.
- Before attempting normal history, Koett stages each record as readable Markdown
  with exact recovery metadata under
  `~/Library/Application Support/Koett/Failed Transcripts/`. Successful dictation
  still posts paste before these writes.
- `Transcripts.md` uses atomic replacement under a stable sidecar advisory lock
  for cooperating writers. Record IDs make replay idempotent: interrupted recovery
  cleanup cannot append the same row again.
- Pending records retry after successful startup, before the next completed
  result, and before quitting with memory-only records. A recovery file is removed
  only after synchronized history succeeds. Replay does not replace Last Transcript.
- Older failed-transcript Markdown is imported intact. Unreadable history and
  recovery files remain untouched; completed new text remains recoverable and
  failures are visible.
- If history and recovery both fail, Koett retains every pending record in memory.
  **Copy Unsaved Transcripts** copies them in timestamp order, using raw text for an
  empty cleaned result. It runs no ASR and creates no history rows.
- Quit and model restart are rejected during recording or processing. Memory-only
  records retry before exit; if they still lack durable history or recovery files,
  Koett rejects exit with a visible warning. New sessions cannot start while a
  model relaunch is pending.

### Last transcript recovery

- Koett keeps the newest nonempty completed dictation in memory and attempts an
  atomic write to `Last Transcript.txt`. A failed write leaves Copy Last and Paste
  Last usable in the current process and shows a storage warning.
- Copy Last and Paste Last use the latest in-memory text, restored from the file
  on launch. Unsaved Ask or media text can also populate this memory fallback.
  These actions run no ASR and create no history rows. An empty cleaned result
  keeps the prior Last Transcript; its raw text stays in shared recovery.
- Paste Last writes the clipboard first. If Command-V cannot be created, the
  text stays on the clipboard. Menu actions wait for AppKit menu tracking to
  end, then run on the next main-loop turn so the status menu does not own the
  event target.
- This path follows Apple's current
  [`Data.WritingOptions.atomic`](https://developer.apple.com/documentation/foundation/nsdata/writingoptions/atomic),
  [`NSPasteboard`](https://developer.apple.com/documentation/appkit/nspasteboard),
  [`NSMenuDelegate.menuDidClose`](https://developer.apple.com/documentation/appkit/nsmenudelegate/menudidclose(_:)),
  and [`CGEvent.post`](https://developer.apple.com/documentation/coregraphics/cgevent/post(tap:))
  contracts. Apple does not publish an exact status-item Copy Last or Paste Last
  reference implementation. Koett uses the smallest direct combination of
  those APIs. FluidAudio 0.18.6 is not part of this path and remains pinned.

### Dictionary (Linux; Mac pending)

- Entries are a term plus optional sounds-like forms in `Settings.dictionary`;
  plain-text import/export is `Term = form, form`. See `docs/dictionary.md`.
- An empty dictionary must leave decoding exactly as before (single greedy pass).
- Verified transducer builds share one encoder output between a greedy base and
  a biased decoder. Never encode identical audio twice in normal dictation.
  CTC and native builds without that capability keep greedy decoding plus cheap
  spelling. The old duplicate-encoder path is benchmark-only.
- Biased decoding may only change words that become a dictionary term. Keep the
  plain stream as the base; never ship single-stream biasing.
- The spelling pass ignores case, spaces and hyphens, never punctuation. It runs
  before optional S1-mini and restores spelling on successful cleanup output.
  Without cleanup it runs once. Literal replacements remain the final stage.
- Never write derived files (the hotword `bpe.vocab`) into model folders.
- Dictionary edits apply to the next dictation without restarting Koett.
- Fix a word stores corrections apart from history and never edits history text.
  Learned suggestions reach the dictionary only through an explicit Add; forms
  made of common words are labelled and need "Add anyway".

### Drawing clipboard recovery

- Drawing auto-paste sends the drawing, waits after the target reads it (250 ms
  on Linux, 1 s on the Mac and Windows), then sends the text. The text is what the user
  waits for, so it lands last and an Enter pressed as soon as it shows sends both
  in one message; the wait lets T3 Code finish attaching the image, since its
  editor reset at the end of that wipes text pasted meanwhile. Afterwards the
  clipboard always holds one PNG/TIFF/plain-text item: a read only shows an app
  asked for the image, not that it kept it. An unread drawing never counts as
  pasted. Do not replace a newer clipboard owner when restoring it.
- Done/Not pasted Copy and latest-transcript recovery keep the image and text
  together in memory. A plain next result clears the image even for equal text.
  Recovery Paste must not save a duplicate history entry. Images remain off disk;
  after restart the existing last-transcript recovery is text-only.

- Drawing must observe its configured modifier up in the current recording
  before accepting a hold. Other modifiers or ordinary keys end and spoil that
  hold until the draw key is released. Dropping Control from Control-Shift must
  never start drawing. Key events use codes and flags only, not typed characters.
- Draw lock is recording-scoped. Its shortcut/menu starts one sketch per display
  across left-button strokes; unpressed pointer movement leaves no ink. Toggling
  off or the first Esc captures and unlocks; a second distinct Esc cancels the
  dictation. Esc repeats never turn an unlock into a cancellation. Right-click
  undoes a stroke without reaching the app; observed keyboard undo also reaches
  the focused app. Stop captures open lock ink; Cancel discards it.
