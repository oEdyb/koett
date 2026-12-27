use std::ffi::{CStr, c_char, c_int};

use super::{
    CohereTranscriber, DecodeOptions, MODEL_SAMPLE_RATE, Purpose, TRANSCRIBE_BACKEND_CPU,
    TRANSCRIBE_ERR_BACKEND, TRANSCRIBE_ERR_OUTPUT_REPETITION, TRANSCRIBE_ERR_OUTPUT_TRUNCATED,
    TRANSCRIBE_OK, TimedText, extract_words, is_all_zero_pcm, open_session, status_message,
    verify_segment_alignment,
};

enum Attempt {
    Complete(TimedText),
    Unusable(&'static str),
}

impl CohereTranscriber {
    pub(super) fn decode_pcm(
        &mut self,
        pcm: &[f32],
        offset: f32,
        options: DecodeOptions,
    ) -> Result<TimedText, String> {
        // Splitting an auto-detected window must not force its short halves to English.
        let language = super::super::language_route::cohere_language(pcm.len());
        decode(pcm, offset, options.purpose, |piece, start| {
            self.decode_piece(piece, start, options, language)
        })
    }

    fn run_with_fallback(
        &mut self,
        pcm: &[f32],
        options: DecodeOptions,
        language: *const c_char,
    ) -> Result<c_int, String> {
        let status = self.run_once(pcm, options.style, options.want_words, language)?;
        if status == TRANSCRIBE_ERR_BACKEND && !self.using_cpu_fallback {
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
            self.run_once(pcm, options.style, options.want_words, language)
        } else {
            Ok(status)
        }
    }

    fn decode_piece(
        &mut self,
        pcm: &[f32],
        offset: f32,
        options: DecodeOptions,
        language: *const c_char,
    ) -> Result<Attempt, String> {
        let status = self.run_with_fallback(pcm, options, language)?;
        let strict_offline = options.purpose == Purpose::Offline;
        if status != TRANSCRIBE_OK {
            if !strict_offline {
                match status {
                    TRANSCRIBE_ERR_OUTPUT_TRUNCATED => return Ok(Attempt::Unusable("truncated")),
                    TRANSCRIBE_ERR_OUTPUT_REPETITION => return Ok(Attempt::Unusable("repetition")),
                    _ => {}
                }
            }
            return Err(format!(
                "Cohere transcription failed: {}",
                status_message(&self.session.api, status)
            ));
        }

        let raw = unsafe { (self.session.api.full_text)(self.session.ptr) };
        if raw.is_null() {
            return Ok(Attempt::Complete(TimedText::default()));
        }
        // Copy the session-owned buffer before any further native calls.
        let text = unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .trim()
            .to_owned();
        if text.is_empty() {
            return Ok(Attempt::Complete(TimedText::default()));
        }
        if !strict_offline && corrupt(&text) {
            return Ok(Attempt::Unusable("invalid or looping text"));
        }
        let words = if options.want_words {
            if strict_offline {
                verify_segment_alignment(&self.session)?;
            }
            let duration = pcm.len() as f32 / MODEL_SAMPLE_RATE as f32;
            extract_words(&self.session, offset, duration, &text, strict_offline)?
        } else {
            Vec::new()
        };
        Ok(Attempt::Complete(TimedText { text, words }))
    }
}

fn corrupt(text: &str) -> bool {
    if text.contains(char::REPLACEMENT_CHARACTER) {
        return true;
    }
    // A dictation window is at most 20 seconds. Allow ordinary stutters and emphasis.
    let mut previous = "";
    let mut run = 0;
    for word in text.split_whitespace() {
        run = if word == previous { run + 1 } else { 1 };
        if run >= 32 {
            return true;
        }
        previous = word;
    }
    false
}

/// Retry only the affected window, once. Never expose a partial result to the live
/// preview or to final delivery, even if the first half succeeded.
fn decode(
    pcm: &[f32],
    offset: f32,
    purpose: Purpose,
    mut attempt: impl FnMut(&[f32], f32) -> Result<Attempt, String>,
) -> Result<TimedText, String> {
    let reason = match attempt(pcm, offset)? {
        Attempt::Complete(result) => return Ok(result),
        Attempt::Unusable(reason) => reason,
    };
    let failed = |why: &str| {
        if purpose == Purpose::Media {
            // A downloaded media job may span hours. Keep the surrounding transcript.
            eprintln!("cohere_media_gap={why}");
            Ok(TimedText {
                text: "[inaudible]".into(),
                words: Vec::new(),
            })
        } else {
            Err(format!("Cohere transcription failed ({why})"))
        }
    };
    let Some(split) = quiet_split(pcm) else {
        return failed(reason);
    };
    eprintln!("cohere_retry={reason} split_sample={split}");
    let (left, right) = pcm.split_at(split);
    let mut result = TimedText::default();
    let right_start = offset + split as f32 / MODEL_SAMPLE_RATE as f32;
    let mut marked_gap = false;
    for (piece, start) in [(left, offset), (right, right_start)] {
        if is_all_zero_pcm(piece) {
            continue;
        }
        let reason = match attempt(piece, start)? {
            Attempt::Complete(part) if !part.text.is_empty() => {
                result.push(&part.text, part.words);
                continue;
            }
            Attempt::Complete(_) => "empty retry",
            Attempt::Unusable(reason) => reason,
        };
        // Dictation still fails as a whole. For media, keep either recovered
        // half and mark adjacent failures with one gap.
        if !marked_gap {
            let gap = failed(reason)?;
            result.push(&gap.text, gap.words);
            marked_gap = true;
        }
    }
    if result.text.is_empty() {
        return failed("empty retry");
    }
    Ok(result)
}

// Cut at the quietest 40 ms frame in the middle third. Keep at least half
// a second on either side and prefer the midpoint on flat audio.
fn quiet_split(pcm: &[f32]) -> Option<usize> {
    const RATE: usize = MODEL_SAMPLE_RATE as usize;
    const FRAME: usize = RATE / 25;
    let middle = pcm.len() / 2;
    let margin = (pcm.len() / 3).max(RATE / 2);
    if middle < margin {
        return None;
    }
    let energy = |at: usize| {
        pcm[at - FRAME / 2..at + FRAME / 2]
            .iter()
            .map(|x| x * x)
            .sum::<f32>()
    };
    let mut best = middle;
    let mut lowest = energy(middle);
    for step in 1..=(middle - margin) / FRAME {
        for at in [middle - step * FRAME, middle + step * FRAME] {
            let value = energy(at);
            if value < lowest {
                best = at;
                lowest = value;
            }
        }
    }
    Some(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::estimate_words;

    const RATE: usize = MODEL_SAMPLE_RATE as usize;

    fn complete(text: &str, start: f32, samples: usize) -> Attempt {
        Attempt::Complete(TimedText {
            text: text.into(),
            words: estimate_words(text, start, start + samples as f32 / RATE as f32),
        })
    }

    #[test]
    fn rejects_both_observed_loops_even_without_a_decoder_warning() {
        for bad in ["�".repeat(505), "P. ".repeat(205)] {
            assert!(corrupt(&format!("Before. {bad} After.")));
        }
        assert!(corrupt(&String::from_utf8_lossy(b"bad \xff byte")));
        assert!(!corrupt("P. P. P. Very, very, very good. Tack så mycket."));
    }

    #[test]
    fn retries_disjoint_audio_at_a_pause_on_the_recording_clock() {
        let mut pcm = vec![0.1; 4 * RATE + 1];
        let split = 2 * RATE + RATE / 5;
        pcm[split - 320..split + 320].fill(0.0);
        let mut calls = Vec::new();
        let result = decode(&pcm, 15.0, Purpose::Dictation, |piece, offset| {
            calls.push((piece.as_ptr(), piece.len()));
            Ok(match calls.len() {
                1 => Attempt::Unusable("truncated"),
                2 => complete("First.", offset, piece.len()),
                3 => complete("Second.", offset, piece.len()),
                _ => panic!("unexpected retry"),
            })
        })
        .unwrap();
        assert_eq!(
            calls,
            [(&pcm[..]), &pcm[..split], &pcm[split..]].map(|s| (s.as_ptr(), s.len()))
        );
        assert_eq!(result.text, "First. Second.");
        assert_eq!(result.words.len(), 2);
        assert_eq!(result.words[0].start, 15.0);
        assert_eq!(result.words[0].end, result.words[1].start);
        assert_eq!(result.words[1].start, 17.2);
    }

    #[test]
    fn unusable_or_empty_second_half_never_returns_the_first() {
        for last in [
            Attempt::Unusable("repetition"),
            Attempt::Complete(TimedText::default()),
        ] {
            let mut replies = [
                Attempt::Unusable("truncated"),
                complete("First.", 0.0, RATE),
                last,
            ]
            .into_iter();
            let result = decode(&vec![0.1; 2 * RATE], 0.0, Purpose::Dictation, |_, _| {
                Ok(replies.next().unwrap())
            });
            assert!(result.is_err());
            assert_eq!(replies.len(), 0);
        }
    }

    #[test]
    fn silent_padding_does_not_discard_a_recovered_phrase() {
        let mut pcm = vec![0.1; 2 * RATE];
        pcm[RATE..].fill(0.0);
        let mut replies = [
            Attempt::Unusable("truncated"),
            complete("First.", 0.0, RATE),
        ]
        .into_iter();
        let recovered = decode(&pcm, 0.0, Purpose::Dictation, |_, _| {
            Ok(replies.next().unwrap())
        })
        .unwrap();
        assert_eq!(recovered.text, "First.");
    }

    #[test]
    fn media_keeps_a_recovered_half_on_either_side_of_a_gap() {
        let pcm = vec![0.1; 2 * RATE];
        for (left, right, expected) in [
            (
                complete("First.", 0.0, RATE),
                Attempt::Unusable("repetition"),
                "First. [inaudible]",
            ),
            (
                Attempt::Complete(TimedText::default()),
                complete("Second.", 1.0, RATE),
                "[inaudible] Second.",
            ),
        ] {
            let mut replies = [Attempt::Unusable("truncated"), left, right].into_iter();
            let recovered = decode(&pcm, 0.0, Purpose::Media, |_, _| {
                Ok(replies.next().unwrap())
            })
            .unwrap();
            assert_eq!(recovered.text, expected);
            assert_eq!(replies.len(), 0);
        }
    }

    #[test]
    fn media_marks_an_unrecoverable_gap_but_still_propagates_backend_errors() {
        let pcm = vec![0.1; RATE];
        let gap = decode(&pcm, 0.0, Purpose::Media, |_, _| {
            Ok(Attempt::Unusable("repetition"))
        })
        .unwrap();
        assert_eq!(gap.text, "[inaudible]");
        assert!(decode(&pcm, 0.0, Purpose::Media, |_, _| Err("backend".into())).is_err());
    }

    #[test]
    fn clean_silence_and_fatal_errors_are_never_retried() {
        for reply in [
            Ok(complete("Go.", 0.0, RATE)),
            Ok(Attempt::Complete(TimedText::default())),
            Err("backend failed".to_owned()),
        ] {
            let mut reply = Some(reply);
            let result = decode(&vec![0.1; RATE], 0.0, Purpose::Dictation, |_, _| {
                reply.take().unwrap()
            });
            assert!(reply.is_none());
            if let Err(message) = result {
                assert_eq!(message, "backend failed");
            }
        }
    }

    #[test]
    fn short_corrupt_clip_fails_without_sending_tiny_fragments() {
        let mut calls = 0;
        assert!(
            decode(&vec![0.1; RATE - 1], 0.0, Purpose::Dictation, |_, _| {
                calls += 1;
                Ok(Attempt::Unusable("truncated"))
            })
            .is_err()
        );
        assert_eq!(calls, 1);
    }
}
