use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use sherpa_onnx::{LinearResampler, VoiceActivityDetector};

use super::{
    DIRECT_DECODE_LIMIT, MODEL_SAMPLE_RATE, Transcriber, Transcript, VAD_WINDOW_SIZE,
    bounded_decode_ranges, load_vad, merge_overlapping_text, needs_segmentation, progress_plan,
    progress_reset, progress_step,
};
use crate::annotation::{TimedText, TimedWord, estimate_words};
use crate::audio::AudioRecording;

pub const COHERE_MODEL_FILE: &str = "model.gguf";
/// transcribe.cpp rejects audio shorter than two frame hops (320 samples / 20 ms).
const MIN_COHERE_SAMPLES: usize = 320;
/// Clips shorter than 4 seconds use explicit English to avoid auto-language
/// misdetection on 1-2 word utterances; longer clips use auto language detect.
const SHORT_CLIP_EN_SAMPLES: usize = MODEL_SAMPLE_RATE as usize * 4;

const TRANSCRIBE_OK: c_int = 0;
const TRANSCRIBE_ERR_BACKEND: c_int = 8;
const TRANSCRIBE_ERR_OUTPUT_TRUNCATED: c_int = 18;
const TRANSCRIBE_ERR_OUTPUT_REPETITION: c_int = 19;

const TRANSCRIBE_ABI_MODEL_LOAD_PARAMS: c_int = 0;
const TRANSCRIBE_ABI_SESSION_PARAMS: c_int = 1;
const TRANSCRIBE_ABI_RUN_PARAMS: c_int = 2;
const TRANSCRIBE_ABI_SEGMENT: c_int = 6;
const TRANSCRIBE_ABI_WORD: c_int = 7;

const TRANSCRIBE_BACKEND_AUTO: c_int = 0;
const TRANSCRIBE_BACKEND_CPU: c_int = 1;
const TRANSCRIBE_TIMESTAMPS_NONE: c_int = 0;
const TRANSCRIBE_TIMESTAMPS_WORD: c_int = 3;
const TRANSCRIBE_TRANSCRIPT_STYLE_VERBATIM: c_int = 1;
const TRANSCRIBE_TRANSCRIPT_STYLE_CLEAN: c_int = 2;

/// Output style for Cohere Transcribe 2.0 models.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TranscriptStyle {
    /// Fillers, repetitions, and false starts removed (dictation default).
    #[default]
    Clean,
    /// Spoken words kept verbatim, including fillers, repetitions, and false starts.
    Verbatim,
}

impl TranscriptStyle {
    #[cfg(target_os = "linux")]
    fn as_c_int(self) -> c_int {
        match self {
            Self::Clean => TRANSCRIBE_TRANSCRIPT_STYLE_CLEAN,
            Self::Verbatim => TRANSCRIBE_TRANSCRIPT_STYLE_VERBATIM,
        }
    }
}

#[repr(C)]
struct TranscribeModelLoadParams {
    struct_size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
    metadata_only: bool,
}

#[repr(C)]
struct TranscribeSessionParams {
    struct_size: u64,
    n_threads: c_int,
    kv_type: c_int,
    n_ctx: i32,
}

#[repr(C)]
struct TranscribeRunParams {
    struct_size: u64,
    task: c_int,
    timestamps: c_int,
    pnc: c_int,
    itn: c_int,
    diarize: c_int,
    language: *const c_char,
    target_language: *const c_char,
    keep_special_tags: bool,
    family: *const c_void,
    spec_k_drafts: i32,
    vocabulary: *const *const c_char,
    n_vocabulary: i32,
    prompt: *const c_char,
    prefix: *const c_char,
    transcript_style: c_int,
}

#[repr(C)]
struct TranscribeSegment {
    struct_size: u64,
    t0_ms: i64,
    t1_ms: i64,
    first_word: c_int,
    n_words: c_int,
    first_token: c_int,
    n_tokens: c_int,
    text: *const c_char,
    speaker_id: i32,
}

#[repr(C)]
struct TranscribeWord {
    struct_size: u64,
    t0_ms: i64,
    t1_ms: i64,
    seg_index: c_int,
    first_token: c_int,
    n_tokens: c_int,
    text: *const c_char,
}

#[cfg(target_os = "linux")]
struct TranscribeApi {
    _library: libloading::Library,
    status_string: unsafe extern "C" fn(c_int) -> *const c_char,
    abi_struct_size: unsafe extern "C" fn(c_int) -> usize,
    model_load_params_init: unsafe extern "C" fn(*mut TranscribeModelLoadParams),
    session_params_init: unsafe extern "C" fn(*mut TranscribeSessionParams),
    run_params_init: unsafe extern "C" fn(*mut TranscribeRunParams),
    segment_init: unsafe extern "C" fn(*mut TranscribeSegment),
    word_init: unsafe extern "C" fn(*mut TranscribeWord),
    open: unsafe extern "C" fn(
        *const c_char,
        *const TranscribeModelLoadParams,
        *const TranscribeSessionParams,
        *mut *mut c_void,
    ) -> c_int,
    session_free: unsafe extern "C" fn(*mut c_void),
    get_model: unsafe extern "C" fn(*const c_void) -> *const c_void,
    model_backend: unsafe extern "C" fn(*const c_void) -> *const c_char,
    run: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const TranscribeRunParams) -> c_int,
    full_text: unsafe extern "C" fn(*const c_void) -> *const c_char,
    n_segments: unsafe extern "C" fn(*const c_void) -> c_int,
    get_segment: unsafe extern "C" fn(*const c_void, c_int, *mut TranscribeSegment) -> c_int,
    n_words: unsafe extern "C" fn(*const c_void) -> c_int,
    get_word: unsafe extern "C" fn(*const c_void, c_int, *mut TranscribeWord) -> c_int,
}

#[cfg(target_os = "linux")]
unsafe impl Send for TranscribeApi {}
#[cfg(target_os = "linux")]
unsafe impl Sync for TranscribeApi {}

#[cfg(target_os = "linux")]
static TRANSCRIBE_API: OnceLock<Result<Arc<TranscribeApi>, String>> = OnceLock::new();

#[cfg(target_os = "linux")]
fn library_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(explicit) = std::env::var_os("KOETT_TRANSCRIBE_LIB") {
        let path = PathBuf::from(explicit);
        if path.is_dir() {
            candidates.push(path.join("libtranscribe.so"));
        } else {
            candidates.push(path);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if let Some(root) = dir.parent() {
            candidates.push(root.join("runtime/transcribe/lib/libtranscribe.so"));
        }
        candidates.push(dir.join("libtranscribe.so"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push(home.join(".local/lib/koett/transcribe/libtranscribe.so"));
        candidates.push(home.join(".cache/koett/runtime-builds/transcribe/lib/libtranscribe.so"));
    }
    candidates.push(PathBuf::from("libtranscribe.so"));
    candidates
}

#[cfg(target_os = "linux")]
fn load_api() -> Result<Arc<TranscribeApi>, String> {
    TRANSCRIBE_API
        .get_or_init(|| {
            let mut errors = Vec::new();
            for candidate in library_candidates() {
                if candidate.is_absolute() && !candidate.is_file() {
                    continue;
                }
                match load_api_from(&candidate) {
                    Ok(api) => {
                        eprintln!("cohere_transcribe_lib={}", candidate.display());
                        return Ok(Arc::new(api));
                    }
                    Err(error) => errors.push(format!("{}: {error}", candidate.display())),
                }
            }
            Err(format!(
                "Cohere Transcribe runtime (libtranscribe.so) was not found ({})",
                if errors.is_empty() {
                    "no candidate paths found".to_string()
                } else {
                    errors.join("; ")
                }
            ))
        })
        .clone()
}

#[cfg(target_os = "linux")]
fn load_api_from(path: &Path) -> Result<TranscribeApi, String> {
    // SAFETY: We resolve well-typed C symbols from transcribe.cpp's libtranscribe.so
    // and immediately validate every struct size via transcribe_abi_struct_size.
    unsafe {
        let library = libloading::Library::new(path).map_err(|error| error.to_string())?;
        macro_rules! sym {
            ($name:literal, $ty:ty) => {
                *library
                    .get::<$ty>($name)
                    .map_err(|error| format!("missing symbol: {error}"))?
            };
        }
        let api = TranscribeApi {
            status_string: sym!(
                b"transcribe_status_string\0",
                unsafe extern "C" fn(c_int) -> *const c_char
            ),
            abi_struct_size: sym!(
                b"transcribe_abi_struct_size\0",
                unsafe extern "C" fn(c_int) -> usize
            ),
            model_load_params_init: sym!(
                b"transcribe_model_load_params_init\0",
                unsafe extern "C" fn(*mut TranscribeModelLoadParams)
            ),
            session_params_init: sym!(
                b"transcribe_session_params_init\0",
                unsafe extern "C" fn(*mut TranscribeSessionParams)
            ),
            run_params_init: sym!(
                b"transcribe_run_params_init\0",
                unsafe extern "C" fn(*mut TranscribeRunParams)
            ),
            segment_init: sym!(
                b"transcribe_segment_init\0",
                unsafe extern "C" fn(*mut TranscribeSegment)
            ),
            word_init: sym!(
                b"transcribe_word_init\0",
                unsafe extern "C" fn(*mut TranscribeWord)
            ),
            open: sym!(
                b"transcribe_open\0",
                unsafe extern "C" fn(
                    *const c_char,
                    *const TranscribeModelLoadParams,
                    *const TranscribeSessionParams,
                    *mut *mut c_void,
                ) -> c_int
            ),
            session_free: sym!(
                b"transcribe_session_free\0",
                unsafe extern "C" fn(*mut c_void)
            ),
            get_model: sym!(
                b"transcribe_get_model\0",
                unsafe extern "C" fn(*const c_void) -> *const c_void
            ),
            model_backend: sym!(
                b"transcribe_model_backend\0",
                unsafe extern "C" fn(*const c_void) -> *const c_char
            ),
            run: sym!(
                b"transcribe_run\0",
                unsafe extern "C" fn(
                    *mut c_void,
                    *const f32,
                    c_int,
                    *const TranscribeRunParams,
                ) -> c_int
            ),
            full_text: sym!(
                b"transcribe_full_text\0",
                unsafe extern "C" fn(*const c_void) -> *const c_char
            ),
            n_segments: sym!(
                b"transcribe_n_segments\0",
                unsafe extern "C" fn(*const c_void) -> c_int
            ),
            get_segment: sym!(
                b"transcribe_get_segment\0",
                unsafe extern "C" fn(*const c_void, c_int, *mut TranscribeSegment) -> c_int
            ),
            n_words: sym!(
                b"transcribe_n_words\0",
                unsafe extern "C" fn(*const c_void) -> c_int
            ),
            get_word: sym!(
                b"transcribe_get_word\0",
                unsafe extern "C" fn(*const c_void, c_int, *mut TranscribeWord) -> c_int
            ),
            _library: library,
        };
        for (which, expected, label) in [
            (
                TRANSCRIBE_ABI_MODEL_LOAD_PARAMS,
                std::mem::size_of::<TranscribeModelLoadParams>(),
                "transcribe_model_load_params",
            ),
            (
                TRANSCRIBE_ABI_SESSION_PARAMS,
                std::mem::size_of::<TranscribeSessionParams>(),
                "transcribe_session_params",
            ),
            (
                TRANSCRIBE_ABI_RUN_PARAMS,
                std::mem::size_of::<TranscribeRunParams>(),
                "transcribe_run_params",
            ),
            (
                TRANSCRIBE_ABI_SEGMENT,
                std::mem::size_of::<TranscribeSegment>(),
                "transcribe_segment",
            ),
            (
                TRANSCRIBE_ABI_WORD,
                std::mem::size_of::<TranscribeWord>(),
                "transcribe_word",
            ),
        ] {
            let actual = (api.abi_struct_size)(which);
            if actual != expected {
                return Err(format!(
                    "libtranscribe ABI mismatch for {label}: library={actual}, koett={expected}"
                ));
            }
        }
        Ok(api)
    }
}

#[cfg(target_os = "linux")]
struct SessionHandle {
    api: Arc<TranscribeApi>,
    ptr: *mut c_void,
}

// SAFETY: transcribe.h guarantees a transcribe_session may be moved between threads
// as long as no two threads use it concurrently. Koett owns one session exclusively
// inside its single transcription worker thread (or &mut self).
#[cfg(target_os = "linux")]
unsafe impl Send for SessionHandle {}

#[cfg(target_os = "linux")]
impl Drop for SessionHandle {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.api.session_free)(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

#[cfg(target_os = "linux")]
pub struct CohereTranscriber {
    session: SessionHandle,
    vad: Option<VoiceActivityDetector>,
    model_directory: PathBuf,
    model_file: PathBuf,
    threads: i32,
    model_load: Duration,
    backend: String,
    using_cpu_fallback: bool,
}

#[cfg(not(target_os = "linux"))]
pub struct CohereTranscriber {
    model_directory: PathBuf,
}

impl CohereTranscriber {
    #[cfg(target_os = "linux")]
    pub fn load(model_directory: &Path, threads: i32) -> Result<Self, String> {
        let model_file = model_directory.join(COHERE_MODEL_FILE);
        if !model_file.is_file() {
            return Err(format!(
                "Cohere model file {} is missing",
                model_file.display()
            ));
        }
        let api = load_api()?;
        let started = Instant::now();
        let (session, backend) = open_session(&api, &model_file, threads, TRANSCRIBE_BACKEND_AUTO)?;
        let vad = load_vad(model_directory)?;
        let model_load = started.elapsed();
        eprintln!(
            "cohere_loaded={} backend={} load_ms={}",
            model_directory.display(),
            backend,
            model_load.as_millis()
        );
        let using_cpu_fallback = backend.eq_ignore_ascii_case("cpu");
        Ok(Self {
            session,
            vad,
            model_directory: model_directory.to_path_buf(),
            model_file,
            threads,
            model_load,
            backend,
            using_cpu_fallback,
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn load(model_directory: &Path, _threads: i32) -> Result<Self, String> {
        let _ = model_directory;
        Err("Cohere Transcribe 2.0 GGUF runtime is currently enabled on Linux only".to_string())
    }

    pub fn model_directory(&self) -> &Path {
        &self.model_directory
    }

    #[cfg(target_os = "linux")]
    pub fn backend(&self) -> &str {
        &self.backend
    }

    #[cfg(target_os = "linux")]
    pub fn model_load(&self) -> Duration {
        self.model_load
    }

    /// Transcribes a complete recording directly through `transcribe.cpp`'s native
    /// long-form energy chunker (non-overlapping <= 35 s pieces) with the requested
    /// transcript style, keeping native 10 ms word timestamps intact across long files.
    #[cfg(target_os = "linux")]
    pub fn transcribe_long_form(
        &mut self,
        audio: &AudioRecording,
        style: TranscriptStyle,
        want_words: bool,
    ) -> Result<Transcript, String> {
        let audio_duration = audio.duration();
        let started = Instant::now();
        let (text, words) = self.decode_with_options(
            audio.sample_rate,
            &audio.samples,
            0.0,
            DecodeOptions {
                style,
                want_words,
                strict_offline: true,
            },
        )?;
        Ok(Transcript {
            raw: None,
            text,
            words,
            audio_duration,
            transcription: started.elapsed(),
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn transcribe_long_form(
        &mut self,
        _audio: &AudioRecording,
        _style: TranscriptStyle,
        _want_words: bool,
    ) -> Result<Transcript, String> {
        Err("Cohere Transcribe 2.0 GGUF runtime is currently enabled on Linux only".to_string())
    }

    #[cfg(target_os = "linux")]
    fn decode_timed_text(
        &mut self,
        sample_rate: i32,
        samples: &[f32],
        offset: f32,
    ) -> Result<(String, Vec<TimedWord>), String> {
        self.decode_with_options(
            sample_rate,
            samples,
            offset,
            DecodeOptions {
                style: TranscriptStyle::Clean,
                want_words: true,
                strict_offline: false,
            },
        )
    }

    #[cfg(target_os = "linux")]
    fn decode_with_options(
        &mut self,
        sample_rate: i32,
        samples: &[f32],
        offset: f32,
        options: DecodeOptions,
    ) -> Result<(String, Vec<TimedWord>), String> {
        if samples.is_empty() {
            return Ok((String::new(), Vec::new()));
        }
        let resampled;
        let pcm = if sample_rate == MODEL_SAMPLE_RATE {
            samples
        } else {
            let resampler = LinearResampler::create(sample_rate, MODEL_SAMPLE_RATE)
                .ok_or_else(|| "sherpa-onnx could not create the audio resampler".to_string())?;
            resampled = resampler.resample(samples, true);
            resampled.as_slice()
        };
        if pcm.len() < MIN_COHERE_SAMPLES {
            return Ok((String::new(), Vec::new()));
        }
        let sanitized: Vec<f32>;
        let pcm = if pcm.iter().all(|s| s.is_finite()) {
            pcm
        } else {
            sanitized = pcm
                .iter()
                .map(|s| if s.is_finite() { *s } else { 0.0 })
                .collect();
            sanitized.as_slice()
        };
        if options.strict_offline && is_all_zero_pcm(pcm) {
            return Ok((String::new(), Vec::new()));
        }

        let status = self.run_once(pcm, options.style, options.want_words)?;
        let status = if status == TRANSCRIBE_ERR_BACKEND && !self.using_cpu_fallback {
            eprintln!("cohere_backend_error=reloading_on_cpu");
            let (session, backend) = open_session(
                &self.session.api,
                &self.model_file,
                self.threads,
                TRANSCRIBE_BACKEND_CPU,
            )?;
            self.session = session;
            self.backend = backend;
            self.using_cpu_fallback = true;
            self.run_once(pcm, options.style, options.want_words)?
        } else {
            status
        };

        let is_partial =
            status == TRANSCRIBE_ERR_OUTPUT_TRUNCATED || status == TRANSCRIBE_ERR_OUTPUT_REPETITION;
        if status != TRANSCRIBE_OK && (options.strict_offline || !is_partial) {
            return Err(format!(
                "Cohere transcription failed: {}",
                status_message(&self.session.api, status)
            ));
        }
        if is_partial {
            eprintln!(
                "cohere_partial_result={}",
                status_message(&self.session.api, status)
            );
        }

        let duration = pcm.len() as f32 / MODEL_SAMPLE_RATE as f32;
        let text = unsafe {
            let raw = (self.session.api.full_text)(self.session.ptr);
            if raw.is_null() {
                String::new()
            } else {
                CStr::from_ptr(raw).to_string_lossy().trim().to_string()
            }
        };
        if text.is_empty() {
            return Ok((String::new(), Vec::new()));
        }
        let words = if options.want_words {
            if options.strict_offline {
                verify_segment_alignment(&self.session)?;
            }
            extract_words(
                &self.session,
                offset,
                duration,
                &text,
                options.strict_offline,
            )?
        } else {
            Vec::new()
        };
        Ok((text, words))
    }

    #[cfg(target_os = "linux")]
    fn run_once(
        &mut self,
        pcm: &[f32],
        style: TranscriptStyle,
        want_words: bool,
    ) -> Result<c_int, String> {
        let n_samples = i32::try_from(pcm.len())
            .map_err(|_| "audio is too long for transcribe.cpp".to_string())?;
        let mut params = unsafe { std::mem::zeroed::<TranscribeRunParams>() };
        unsafe { (self.session.api.run_params_init)(&mut params) };
        params.timestamps = if want_words {
            TRANSCRIBE_TIMESTAMPS_WORD
        } else {
            TRANSCRIBE_TIMESTAMPS_NONE
        };
        params.transcript_style = style.as_c_int();
        // Short clips (< 4 s) default to English to avoid auto-language guesses on
        // 1-2 word dictations; longer clips auto-detect across all 14 languages.
        let lang_en = CString::new("en").expect("static string");
        params.language = if pcm.len() < SHORT_CLIP_EN_SAMPLES {
            lang_en.as_ptr()
        } else {
            std::ptr::null()
        };
        Ok(unsafe { (self.session.api.run)(self.session.ptr, pcm.as_ptr(), n_samples, &params) })
    }

    #[cfg(target_os = "linux")]
    fn decode_timed(
        &mut self,
        samples: &[f32],
        offset: f32,
    ) -> Result<(String, Vec<TimedWord>, usize), String> {
        let mut text = String::new();
        let mut words = None;
        let ranges = bounded_decode_ranges(samples.len());
        let duration = samples.len() as f32 / MODEL_SAMPLE_RATE as f32;
        for range in &ranges {
            let (decoded, timed) =
                self.decode_timed_text(MODEL_SAMPLE_RATE, &samples[range.clone()], offset)?;
            if ranges.len() == 1 {
                words = Some(timed);
            }
            merge_overlapping_text(&mut text, &decoded);
        }
        let words = words.unwrap_or_else(|| estimate_words(&text, offset, offset + duration));
        Ok((text, words, ranges.len()))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn transcribe_while_recording(
        &mut self,
        input_sample_rate: i32,
        audio_chunks: std::sync::mpsc::Receiver<Vec<f32>>,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<TimedText>, String> {
        use std::sync::atomic::Ordering;
        use std::sync::mpsc;

        if self.vad.is_none() {
            while !cancelled.load(Ordering::Acquire) {
                match audio_chunks.recv_timeout(Duration::from_millis(25)) {
                    Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            return Ok(None);
        }

        let mut input_samples = 0_usize;
        let mut initial_audio = Vec::new();
        let mut resampler = None;
        let mut model_samples = Vec::new();
        let mut model_offset = 0_usize;
        let mut parts = TimedText::default();
        let mut is_long = false;

        loop {
            let chunk = match audio_chunks.recv_timeout(Duration::from_millis(25)) {
                Ok(chunk) => chunk,
                Err(mpsc::RecvTimeoutError::Timeout) if !cancelled.load(Ordering::Acquire) => {
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                    break;
                }
            };
            if cancelled.load(Ordering::Acquire) {
                return Err("background transcription was cancelled".to_string());
            }
            input_samples = input_samples.saturating_add(chunk.len());
            if !is_long {
                initial_audio.extend(chunk);
                if input_samples as f64 / input_sample_rate as f64
                    <= DIRECT_DECODE_LIMIT.as_secs_f64()
                {
                    continue;
                }
                is_long = true;
                if let Some(vad) = &self.vad {
                    vad.reset();
                }
                if input_sample_rate != MODEL_SAMPLE_RATE {
                    resampler = Some(
                        LinearResampler::create(input_sample_rate, MODEL_SAMPLE_RATE).ok_or_else(
                            || "sherpa-onnx could not create the live audio resampler".to_string(),
                        )?,
                    );
                }
                if let Some(resampler) = &resampler {
                    model_samples.extend(resampler.resample(&initial_audio, false));
                    initial_audio.clear();
                } else {
                    model_samples.append(&mut initial_audio);
                }
            } else if let Some(resampler) = &resampler {
                model_samples.extend(resampler.resample(&chunk, false));
            } else {
                model_samples.extend(chunk);
            }
            if let Some(vad) = &self.vad {
                super::background::accept_vad_windows(vad, &mut model_samples, &mut model_offset);
            }
            self.decode_ready_vad_segments(&mut parts, false)?;
        }

        if cancelled.load(Ordering::Acquire) {
            return Err("background transcription was cancelled".to_string());
        }
        if !is_long {
            return Ok(None);
        }
        if let Some(resampler) = &resampler {
            model_samples.extend(resampler.resample(&[], true));
        }
        if let Some(vad) = &self.vad {
            super::background::accept_vad_windows(vad, &mut model_samples, &mut model_offset);
            let remainder = &model_samples[model_offset..];
            if !remainder.is_empty() {
                let mut final_window = [0.0_f32; VAD_WINDOW_SIZE];
                final_window[..remainder.len()].copy_from_slice(remainder);
                vad.accept_waveform(&final_window);
            }
            vad.flush();
        }
        self.decode_ready_vad_segments(&mut parts, true)?;
        Ok(Some(parts))
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn transcribe_while_recording(
        &mut self,
        _input_sample_rate: i32,
        _audio_chunks: std::sync::mpsc::Receiver<Vec<f32>>,
        _cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<TimedText>, String> {
        Ok(None)
    }

    #[cfg(target_os = "linux")]
    fn decode_ready_vad_segments(
        &mut self,
        parts: &mut TimedText,
        last: bool,
    ) -> Result<(), String> {
        let mut segments = Vec::new();
        {
            let vad = self
                .vad
                .as_ref()
                .ok_or_else(|| "voice detection is unavailable".to_string())?;
            while let Some(segment) = vad.front() {
                vad.pop();
                segments.push((segment.start(), segment.samples().to_vec()));
            }
        }
        if last {
            progress_plan(segments.len());
        }
        for (start, samples) in segments {
            let offset = start as f32 / MODEL_SAMPLE_RATE as f32;
            let (text, words, _) = self.decode_timed(&samples, offset)?;
            progress_step();
            parts.push(&text, words);
        }
        Ok(())
    }
}

impl Transcriber for CohereTranscriber {
    #[cfg(target_os = "linux")]
    fn transcribe(&mut self, audio: &AudioRecording) -> Result<Transcript, String> {
        let audio_duration = audio.duration();
        if !needs_segmentation(audio_duration) {
            progress_reset();
            progress_plan(1);
            let started = Instant::now();
            let (text, words) = self.decode_timed_text(audio.sample_rate, &audio.samples, 0.0)?;
            let transcription = started.elapsed();
            progress_step();
            return Ok(Transcript {
                raw: None,
                text,
                words,
                audio_duration,
                transcription,
            });
        }

        let started = Instant::now();
        let resampled;
        let samples = if audio.sample_rate == MODEL_SAMPLE_RATE {
            audio.samples.as_slice()
        } else {
            let resampler = LinearResampler::create(audio.sample_rate, MODEL_SAMPLE_RATE)
                .ok_or_else(|| "sherpa-onnx could not create the audio resampler".to_string())?;
            resampled = resampler.resample(&audio.samples, true);
            resampled.as_slice()
        };

        let mut parts = TimedText::default();
        if self.vad.is_some() {
            let mut segments = Vec::new();
            if let Some(vad) = &self.vad {
                vad.reset();
                let (chunks, remainder) = samples.as_chunks::<VAD_WINDOW_SIZE>();
                for chunk in chunks {
                    vad.accept_waveform(chunk);
                }
                if !remainder.is_empty() {
                    let mut final_window = [0.0_f32; VAD_WINDOW_SIZE];
                    final_window[..remainder.len()].copy_from_slice(remainder);
                    vad.accept_waveform(&final_window);
                }
                vad.flush();
                while let Some(segment) = vad.front() {
                    vad.pop();
                    segments.push((segment.start(), segment.samples().to_vec()));
                }
            }
            progress_reset();
            progress_plan(segments.len());
            for (start, seg_samples) in segments {
                let offset = start as f32 / MODEL_SAMPLE_RATE as f32;
                let (text, words, _) = self.decode_timed(&seg_samples, offset)?;
                progress_step();
                parts.push(&text, words);
            }
        } else {
            progress_reset();
            progress_plan(1);
            let (text, words, _) = self.decode_timed(samples, 0.0)?;
            progress_step();
            parts.push(&text, words);
        }

        Ok(Transcript {
            raw: None,
            text: parts.text,
            words: parts.words,
            audio_duration,
            transcription: started.elapsed(),
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn transcribe(&mut self, _audio: &AudioRecording) -> Result<Transcript, String> {
        Err("Cohere Transcribe 2.0 GGUF runtime is currently enabled on Linux only".to_string())
    }
}

#[cfg(target_os = "linux")]
fn open_session(
    api: &Arc<TranscribeApi>,
    model_file: &Path,
    threads: i32,
    backend_request: c_int,
) -> Result<(SessionHandle, String), String> {
    let path_str = model_file
        .to_str()
        .ok_or_else(|| format!("non-UTF-8 model path: {}", model_file.display()))?;
    let c_path = CString::new(path_str).map_err(|_| "model path contains NUL byte".to_string())?;

    let mut load_params = unsafe { std::mem::zeroed::<TranscribeModelLoadParams>() };
    unsafe { (api.model_load_params_init)(&mut load_params) };
    load_params.backend = backend_request;

    let mut session_params = unsafe { std::mem::zeroed::<TranscribeSessionParams>() };
    unsafe { (api.session_params_init)(&mut session_params) };
    session_params.n_threads = threads.max(0);

    let mut session_ptr: *mut c_void = std::ptr::null_mut();
    let status = unsafe {
        (api.open)(
            c_path.as_ptr(),
            &load_params,
            &session_params,
            &mut session_ptr,
        )
    };
    if status != TRANSCRIBE_OK || session_ptr.is_null() {
        return Err(format!(
            "could not load Cohere model {}: {}",
            model_file.display(),
            status_message(api, status)
        ));
    }
    let backend = unsafe {
        let model = (api.get_model)(session_ptr);
        if model.is_null() {
            "unknown".to_string()
        } else {
            let raw = (api.model_backend)(model);
            if raw.is_null() {
                "unknown".to_string()
            } else {
                CStr::from_ptr(raw).to_string_lossy().into_owned()
            }
        }
    };
    Ok((
        SessionHandle {
            api: api.clone(),
            ptr: session_ptr,
        },
        backend,
    ))
}

#[cfg(target_os = "linux")]
fn status_message(api: &TranscribeApi, status: c_int) -> String {
    unsafe {
        let raw = (api.status_string)(status);
        if raw.is_null() {
            format!("status {status}")
        } else {
            CStr::from_ptr(raw).to_string_lossy().into_owned()
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct DecodeOptions {
    style: TranscriptStyle,
    want_words: bool,
    strict_offline: bool,
}

#[cfg(target_os = "linux")]
fn is_all_zero_pcm(pcm: &[f32]) -> bool {
    pcm.iter().all(|sample| *sample == 0.0)
}

#[cfg(target_os = "linux")]
fn has_word_chars(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

#[cfg(target_os = "linux")]
fn validate_segment_word_coverage(segments: &[(&str, c_int, i64, i64)]) -> Result<(), String> {
    for (index, (text, n_words, t0_ms, t1_ms)) in segments.iter().enumerate() {
        if has_word_chars(text) && *n_words <= 0 {
            return Err(format!(
                "Cohere word alignment missing for chunk {} ({:.2}s-{:.2}s)",
                index,
                (*t0_ms).max(0) as f64 / 1000.0,
                (*t1_ms).max(0) as f64 / 1000.0
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn verify_segment_alignment(session: &SessionHandle) -> Result<(), String> {
    let count = unsafe { (session.api.n_segments)(session.ptr) };
    if count < 0 {
        return Err("Cohere word alignment returned an invalid segment count".to_string());
    }
    let mut owned = Vec::with_capacity(count as usize);
    for index in 0..count {
        let mut segment = unsafe { std::mem::zeroed::<TranscribeSegment>() };
        unsafe { (session.api.segment_init)(&mut segment) };
        let status = unsafe { (session.api.get_segment)(session.ptr, index, &mut segment) };
        if status != TRANSCRIBE_OK {
            return Err(format!(
                "Cohere segment read failed at chunk {index}: {}",
                status_message(&session.api, status)
            ));
        }
        let seg_text = if segment.text.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(segment.text) }
                .to_string_lossy()
                .trim()
                .to_string()
        };
        owned.push((seg_text, segment.n_words, segment.t0_ms, segment.t1_ms));
    }
    let borrowed: Vec<(&str, c_int, i64, i64)> = owned
        .iter()
        .map(|(text, n_words, t0_ms, t1_ms)| (text.as_str(), *n_words, *t0_ms, *t1_ms))
        .collect();
    validate_segment_word_coverage(&borrowed)
}

#[cfg(target_os = "linux")]
fn extract_words(
    session: &SessionHandle,
    offset: f32,
    duration: f32,
    text: &str,
    strict_offline: bool,
) -> Result<Vec<TimedWord>, String> {
    let count = unsafe { (session.api.n_words)(session.ptr) };
    if count < 0 {
        if strict_offline {
            return Err("Cohere word alignment returned an invalid word count".to_string());
        }
        return Ok(estimate_words(text, offset, offset + duration));
    }
    if count == 0 {
        if strict_offline {
            return if has_word_chars(text) {
                Err("Cohere word alignment produced no word timestamps".to_string())
            } else {
                Ok(Vec::new())
            };
        }
        return Ok(estimate_words(text, offset, offset + duration));
    }
    let mut words = Vec::with_capacity(count as usize);
    for index in 0..count {
        let mut word = unsafe { std::mem::zeroed::<TranscribeWord>() };
        unsafe { (session.api.word_init)(&mut word) };
        let status = unsafe { (session.api.get_word)(session.ptr, index, &mut word) };
        if status != TRANSCRIBE_OK {
            if strict_offline {
                return Err(format!(
                    "Cohere word alignment read failed at word {index}: {}",
                    status_message(&session.api, status)
                ));
            }
            continue;
        }
        if word.text.is_null() {
            continue;
        }
        let token = unsafe { CStr::from_ptr(word.text) }
            .to_string_lossy()
            .trim()
            .to_string();
        if token.is_empty() {
            continue;
        }
        let start = offset + (word.t0_ms.max(0) as f32 / 1000.0);
        let end = offset + (word.t1_ms.max(word.t0_ms.max(0)) as f32 / 1000.0);
        words.push(TimedWord {
            text: token,
            start,
            end,
        });
    }
    if words.is_empty() {
        if strict_offline {
            if has_word_chars(text) {
                return Err("Cohere word alignment produced no word timestamps".to_string());
            }
            return Ok(Vec::new());
        }
        return Ok(estimate_words(text, offset, offset + duration));
    }
    Ok(words)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn all_zero_pcm_detects_silence_without_dropping_signal() {
        assert!(is_all_zero_pcm(&[]));
        assert!(is_all_zero_pcm(&[0.0, -0.0, 0.0]));
        assert!(!is_all_zero_pcm(&[0.0, 1e-6, 0.0]));
    }

    #[test]
    fn segment_alignment_validator_flags_missing_chunk_words() {
        assert!(
            validate_segment_word_coverage(&[
                ("First chunk.", 2, 0, 30_000),
                ("...", 0, 30_000, 31_000),
                ("Second chunk.", 2, 31_000, 45_000),
            ])
            .is_ok()
        );

        let err = validate_segment_word_coverage(&[
            ("First chunk.", 2, 0, 30_000),
            ("Missing alignment chunk.", 0, 30_000, 45_000),
        ])
        .unwrap_err();
        assert!(err.contains("chunk 1"), "unexpected error: {err}");
    }

    #[test]
    #[ignore = "requires local Cohere model, libtranscribe.so, and sample WAV"]
    fn live_cohere_smoke_returns_clean_text_and_word_timestamps() {
        let model_dir = crate::model::LocalModel::CohereTranscribe2
            .directory()
            .expect("model directory");
        let sample = PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".cache/koett/transcribe-build/src/samples/jfk.wav");
        let audio = AudioRecording::read_wav(&sample).expect("read jfk.wav");
        let mut engine = CohereTranscriber::load(&model_dir, 4).expect("load cohere");
        eprintln!("backend={}", engine.backend());
        let transcript = engine.transcribe(&audio).expect("transcribe jfk.wav");
        eprintln!(
            "text={:?} words={} ms={:.1}",
            transcript.text,
            transcript.words.len(),
            transcript.transcription.as_secs_f64() * 1000.0
        );
        for w in transcript.words.iter().take(10) {
            eprintln!(
                "  word={:?} start={:.3}s end={:.3}s",
                w.text, w.start, w.end
            );
        }
        assert!(transcript.text.contains("fellow Americans"));
        assert!(transcript.words.len() >= 15);
        assert!(
            transcript
                .words
                .windows(2)
                .all(|w| w[0].start <= w[1].start)
        );
        assert!(transcript.words.iter().any(|w| w.end > w.start));
    }

    #[test]
    #[ignore = "requires local Cohere model, libtranscribe.so, and sample WAV"]
    fn live_cohere_long_form_multichunk_and_silence() {
        let model_dir = crate::model::LocalModel::CohereTranscribe2
            .directory()
            .expect("model directory");
        let sample = PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".cache/koett/transcribe-build/src/samples/jfk.wav");
        let single = AudioRecording::read_wav(&sample).expect("read jfk.wav");
        let mut engine = CohereTranscriber::load(&model_dir, 4).expect("load cohere");

        let silence = AudioRecording {
            sample_rate: MODEL_SAMPLE_RATE,
            samples: vec![0.0; MODEL_SAMPLE_RATE as usize * 2],
        };
        let silent = engine
            .transcribe_long_form(&silence, TranscriptStyle::Verbatim, true)
            .expect("silence");
        assert!(silent.text.is_empty(), "got {:?}", silent.text);
        assert!(silent.words.is_empty());

        let mut repeated = Vec::with_capacity(single.samples.len() * 4);
        for _ in 0..4 {
            repeated.extend_from_slice(&single.samples);
        }
        let multi = AudioRecording {
            sample_rate: single.sample_rate,
            samples: repeated,
        };
        assert!(multi.duration().as_secs_f32() > 40.0);

        for style in [TranscriptStyle::Clean, TranscriptStyle::Verbatim] {
            let out = engine
                .transcribe_long_form(&multi, style, true)
                .expect("multi-chunk long form");
            assert!(out.text.contains("fellow Americans"));
            assert!(
                out.words.len() >= 60,
                "style={style:?} words={}",
                out.words.len()
            );
            assert!(
                out.words.windows(2).all(|w| w[0].start <= w[1].start),
                "non-monotonic timestamps for {style:?}"
            );
            assert!(
                out.words.last().unwrap().end > 35.0,
                "expected recording-relative timestamps past 35 s for {style:?}, got {:?}",
                out.words.last()
            );
        }
    }
}
