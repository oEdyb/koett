use std::ffi::{c_char, c_int, c_void};

pub(super) const COHERE_MODEL_FILE: &str = "model.gguf";
/// transcribe.cpp rejects audio shorter than two frame hops (320 samples / 20 ms).
pub(super) const MIN_COHERE_SAMPLES: usize = 320;

pub(super) const TRANSCRIBE_OK: c_int = 0;
pub(super) const TRANSCRIBE_ERR_BACKEND: c_int = 8;
pub(super) const TRANSCRIBE_ERR_OUTPUT_TRUNCATED: c_int = 18;
pub(super) const TRANSCRIBE_ERR_OUTPUT_REPETITION: c_int = 19;

pub(super) const TRANSCRIBE_ABI_MODEL_LOAD_PARAMS: c_int = 0;
pub(super) const TRANSCRIBE_ABI_SESSION_PARAMS: c_int = 1;
pub(super) const TRANSCRIBE_ABI_RUN_PARAMS: c_int = 2;
pub(super) const TRANSCRIBE_ABI_SEGMENT: c_int = 6;
pub(super) const TRANSCRIBE_ABI_WORD: c_int = 7;

pub(super) const TRANSCRIBE_BACKEND_AUTO: c_int = 0;
pub(super) const TRANSCRIBE_BACKEND_CPU: c_int = 1;
pub(super) const TRANSCRIBE_TIMESTAMPS_NONE: c_int = 0;
pub(super) const TRANSCRIBE_TIMESTAMPS_WORD: c_int = 3;
pub(super) const TRANSCRIBE_TRANSCRIPT_STYLE_VERBATIM: c_int = 1;
pub(super) const TRANSCRIBE_TRANSCRIPT_STYLE_CLEAN: c_int = 2;

#[repr(C)]
pub(super) struct TranscribeModelLoadParams {
    pub(super) struct_size: u64,
    pub(super) backend: c_int,
    pub(super) device: *mut c_void,
    pub(super) no_mmap: bool,
    pub(super) metadata_only: bool,
}

#[repr(C)]
pub(super) struct TranscribeSessionParams {
    pub(super) struct_size: u64,
    pub(super) n_threads: c_int,
    pub(super) kv_type: c_int,
    pub(super) n_ctx: i32,
}

#[repr(C)]
pub(super) struct TranscribeRunParams {
    pub(super) struct_size: u64,
    pub(super) task: c_int,
    pub(super) timestamps: c_int,
    pub(super) pnc: c_int,
    pub(super) itn: c_int,
    pub(super) diarize: c_int,
    pub(super) language: *const c_char,
    pub(super) target_language: *const c_char,
    pub(super) keep_special_tags: bool,
    pub(super) family: *const c_void,
    pub(super) spec_k_drafts: i32,
    pub(super) vocabulary: *const *const c_char,
    pub(super) n_vocabulary: i32,
    pub(super) prompt: *const c_char,
    pub(super) prefix: *const c_char,
    pub(super) transcript_style: c_int,
}

#[repr(C)]
pub(super) struct TranscribeSegment {
    pub(super) struct_size: u64,
    pub(super) t0_ms: i64,
    pub(super) t1_ms: i64,
    pub(super) first_word: c_int,
    pub(super) n_words: c_int,
    pub(super) first_token: c_int,
    pub(super) n_tokens: c_int,
    pub(super) text: *const c_char,
    pub(super) speaker_id: i32,
}

#[repr(C)]
pub(super) struct TranscribeWord {
    pub(super) struct_size: u64,
    pub(super) t0_ms: i64,
    pub(super) t1_ms: i64,
    pub(super) seg_index: c_int,
    pub(super) first_token: c_int,
    pub(super) n_tokens: c_int,
    pub(super) text: *const c_char,
}

pub(super) fn initialize_backends(library: &libloading::Library) -> Result<(), String> {
    // SAFETY: transcribe.h declares transcribe_status transcribe_init_backends_default(void).
    let status = unsafe {
        let init = library
            .get::<unsafe extern "C" fn() -> c_int>(b"transcribe_init_backends_default\0")
            .map_err(|error| error.to_string())?;
        init()
    };
    if status != TRANSCRIBE_OK {
        return Err(format!("Cohere backend initialization failed ({status})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn portable_runtime_registers_a_device_before_model_load() {
        let Some(path) = std::env::var_os("KOETT_TEST_TRANSCRIBE_LIB") else {
            return;
        };
        let api = super::super::load_api_from(std::path::Path::new(&path)).unwrap();
        // SAFETY: transcribe.h declares int transcribe_device_count(void).
        let devices = unsafe {
            api._library
                .get::<unsafe extern "C" fn() -> std::ffi::c_int>(b"transcribe_device_count\0")
                .unwrap()()
        };
        assert!(devices > 0, "Cohere found no compute device in the package");
    }
}
