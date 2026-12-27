use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::{CohereTranscriber, MODEL_SAMPLE_RATE, TranscriptStyle};

static SILENCE: [f32; MODEL_SAMPLE_RATE as usize * 10] = [0.0; MODEL_SAMPLE_RATE as usize * 10];

impl CohereTranscriber {
    /// The next recorded audio, or `None` once the recording ends or is cancelled.
    pub(super) fn next_chunk(
        &mut self,
        audio_chunks: &Receiver<Vec<f32>>,
        cancelled: &AtomicBool,
        rest_until: &mut Instant,
    ) -> Option<Vec<f32>> {
        while !cancelled.load(Ordering::Acquire) {
            self.keep_gpu_awake(rest_until);
            match audio_chunks.recv_timeout(Duration::from_millis(25)) {
                Ok(chunk) => return Some(chunk),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    /// An idle NVIDIA card drops its clocks and the real decode then takes 5-10
    /// times longer. Decoding silence half the time keeps it at full speed.
    fn keep_gpu_awake(&mut self, rest_until: &mut Instant) {
        let started = Instant::now();
        if started < *rest_until || !self.backend.starts_with("CUDA") {
            return;
        }
        let _ = self.run_once(&SILENCE, TranscriptStyle::Clean, false, std::ptr::null());
        *rest_until = Instant::now() + started.elapsed();
    }
}
