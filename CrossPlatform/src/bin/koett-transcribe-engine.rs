use std::{env, ffi::OsString, path::PathBuf, process::ExitCode, sync::atomic::AtomicBool};

use koett_engine::{
    annotation::TimedWord,
    audio::AudioRecording,
    model::{self, LocalModel},
    transcription::{CohereTranscriber, ParakeetTranscriber, Transcriber, TranscriptStyle},
};

const USAGE: &str = "usage: koett-transcribe-engine [--offline] [--words] [--verbatim | --style clean|verbatim] --model-version compact|cohere|cohere-nano|v2|v3 --results-json OUTPUT WAV";

struct Arguments {
    selection: LocalModel,
    offline: bool,
    words: bool,
    style: Option<TranscriptStyle>,
    output: PathBuf,
    input: PathBuf,
}

impl Arguments {
    fn parse(args: &[OsString]) -> Result<Self, String> {
        let mut offline = false;
        let mut words = false;
        let mut style: Option<TranscriptStyle> = None;
        let mut selection: Option<LocalModel> = None;
        let mut output: Option<PathBuf> = None;
        let mut index = 0;

        while index < args.len() {
            match args[index].to_str() {
                Some("--offline") => {
                    offline = true;
                    index += 1;
                }
                Some("--words") => {
                    words = true;
                    index += 1;
                }
                Some("--verbatim") => {
                    if style == Some(TranscriptStyle::Clean) {
                        return Err("cannot combine --verbatim with --style clean".into());
                    }
                    style = Some(TranscriptStyle::Verbatim);
                    index += 1;
                }
                Some("--style") => {
                    let value = args
                        .get(index + 1)
                        .and_then(|arg| arg.to_str())
                        .ok_or_else(|| {
                            "missing value for --style (expected clean or verbatim)".to_string()
                        })?;
                    let parsed = match value {
                        "clean" => TranscriptStyle::Clean,
                        "verbatim" => TranscriptStyle::Verbatim,
                        _ => return Err("--style must be clean or verbatim".into()),
                    };
                    if let Some(existing) = style
                        && existing != parsed
                    {
                        return Err("conflicting --style/--verbatim flags".into());
                    }
                    style = Some(parsed);
                    index += 2;
                }
                Some("--model-version") => {
                    if selection.is_some() {
                        return Err("duplicate --model-version".into());
                    }
                    let value = args
                        .get(index + 1)
                        .and_then(|arg| arg.to_str())
                        .ok_or_else(|| USAGE.to_string())?;
                    selection = Some(match value {
                        "compact" => LocalModel::Compact,
                        "cohere" => LocalModel::CohereTranscribe2,
                        "cohere-nano" | "v2" => LocalModel::CohereTranscribe2Nano,
                        "v3" => LocalModel::ParakeetV3,
                        _ => {
                            return Err(
                                "model must be compact, cohere, cohere-nano, v2 or v3".into()
                            );
                        }
                    });
                    index += 2;
                }
                Some("--results-json") => {
                    if output.is_some() {
                        return Err("duplicate --results-json".into());
                    }
                    let value = args.get(index + 1).ok_or_else(|| USAGE.to_string())?;
                    output = Some(PathBuf::from(value));
                    index += 2;
                }
                Some(flag) if flag.starts_with('-') => {
                    return Err(USAGE.into());
                }
                _ => break,
            }
        }

        if args.len().saturating_sub(index) != 1 {
            return Err(USAGE.into());
        }
        let selection = selection.ok_or_else(|| USAGE.to_string())?;
        let output = output.ok_or_else(|| USAGE.to_string())?;
        let input = PathBuf::from(&args[index]);

        if style.is_some() && !selection.is_cohere() {
            return Err(
                "--style/--verbatim is only supported with Cohere models (cohere, cohere-nano)"
                    .into(),
            );
        }
        if words && !selection.is_cohere() {
            return Err(
                "--words is only supported with Cohere models (cohere, cohere-nano)".into(),
            );
        }
        if output == input
            || (output.exists() && output.canonicalize().ok() == input.canonicalize().ok())
        {
            return Err("Result output must differ from the input WAV".into());
        }
        Ok(Self {
            selection,
            offline,
            words,
            style,
            output,
            input,
        })
    }

    fn model_directory(&self) -> Result<PathBuf, String> {
        if self.offline {
            let directory = self.selection.directory()?;
            model::validate_local_model(self.selection, &directory)
                .map_err(|error| format!("Offline model is unavailable or invalid: {error}"))?;
            Ok(directory)
        } else {
            model::ensure_model(self.selection, &AtomicBool::new(false), |progress| {
                eprintln!("{progress:?}");
            })
        }
    }
}

fn round_ms(seconds: f32) -> f64 {
    (f64::from(seconds) * 1000.0).round() / 1000.0
}

fn serialize_words(words: &[TimedWord]) -> Vec<serde_json::Value> {
    words
        .iter()
        .map(|word| {
            serde_json::json!({
                "word": word.text,
                "start": round_ms(word.start),
                "end": round_ms(word.end),
            })
        })
        .collect()
}

fn run() -> Result<(), String> {
    let args = Arguments::parse(&env::args_os().skip(1).collect::<Vec<_>>())?;
    let audio = AudioRecording::read_wav(&args.input)?;
    if audio.sample_rate != 16000 || audio.duration().as_secs_f64() > 10800.0 {
        return Err("expected 16 kHz mono WAV, at most three hours".into());
    }
    let directory = args.model_directory()?;
    let result = if args.selection.is_cohere() {
        let mut engine = CohereTranscriber::load(&directory, 4)?;
        let style = args.style.unwrap_or(TranscriptStyle::Clean);
        engine.transcribe_long_form(&audio, style, args.words)?
    } else {
        let mut engine = ParakeetTranscriber::load(&directory, 4)?;
        engine.transcribe(&audio)?
    };
    let mut record = serde_json::Map::new();
    record.insert("text".into(), serde_json::json!(result.text));
    record.insert(
        "audioSeconds".into(),
        serde_json::json!(result.audio_duration.as_secs_f64()),
    );
    record.insert(
        "engineMilliseconds".into(),
        serde_json::json!(result.transcription.as_secs_f64() * 1000.0),
    );
    if args.words {
        record.insert(
            "words".into(),
            serde_json::Value::Array(serialize_words(&result.words)),
        );
    }
    let output = serde_json::Value::Array(vec![serde_json::Value::Object(record)]);
    std::fs::write(args.output, output.to_string())
        .map_err(|error| format!("could not write result: {error}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn legacy_model_calls_keep_their_selection_and_paths() {
        for (name, selection) in [
            ("cohere", LocalModel::CohereTranscribe2),
            ("cohere-nano", LocalModel::CohereTranscribe2Nano),
            ("v2", LocalModel::CohereTranscribe2Nano),
            ("v3", LocalModel::ParakeetV3),
        ] {
            let options = Arguments::parse(&args(&[
                "--model-version",
                name,
                "--results-json",
                "result å.json",
                "speech ö.wav",
            ]))
            .unwrap();
            assert_eq!(options.selection, selection);
            assert!(!options.offline);
            assert!(!options.words);
            assert_eq!(options.style, None);
            assert_eq!(options.output, PathBuf::from("result å.json"));
            assert_eq!(options.input, PathBuf::from("speech ö.wav"));
        }
    }

    #[test]
    fn offline_compact_is_explicit_and_does_not_change_legacy_defaults() {
        let options = Arguments::parse(&args(&[
            "--offline",
            "--model-version",
            "compact",
            "--results-json",
            "result.json",
            "speech.wav",
        ]))
        .unwrap();
        assert_eq!(options.selection, LocalModel::Compact);
        assert!(options.offline);
    }

    #[test]
    fn malformed_arguments_and_input_overwrite_are_rejected() {
        for values in [
            vec![],
            vec!["--offline"],
            vec![
                "--model-version",
                "nemotron",
                "--results-json",
                "r.json",
                "s.wav",
            ],
            vec![
                "--model-version",
                "v2",
                "--results-json",
                "same.wav",
                "same.wav",
            ],
            vec![
                "--model-version",
                "v2",
                "--results-json",
                "r.json",
                "s.wav",
                "--offline",
            ],
        ] {
            assert!(Arguments::parse(&args(&values)).is_err());
        }
    }

    #[test]
    fn words_and_style_flags_parse_and_validate() {
        let verbatim = Arguments::parse(&args(&[
            "--model-version",
            "cohere",
            "--words",
            "--verbatim",
            "--results-json",
            "result.json",
            "speech.wav",
        ]))
        .unwrap();
        assert_eq!(verbatim.selection, LocalModel::CohereTranscribe2);
        assert!(verbatim.words);
        assert_eq!(verbatim.style, Some(TranscriptStyle::Verbatim));

        let clean = Arguments::parse(&args(&[
            "--style",
            "clean",
            "--model-version",
            "cohere-nano",
            "--results-json",
            "result.json",
            "speech.wav",
        ]))
        .unwrap();
        assert_eq!(clean.selection, LocalModel::CohereTranscribe2Nano);
        assert!(!clean.words);
        assert_eq!(clean.style, Some(TranscriptStyle::Clean));

        for invalid in [
            vec![
                "--model-version",
                "v3",
                "--words",
                "--results-json",
                "r.json",
                "s.wav",
            ],
            vec![
                "--model-version",
                "v3",
                "--verbatim",
                "--results-json",
                "r.json",
                "s.wav",
            ],
            vec![
                "--model-version",
                "compact",
                "--style",
                "clean",
                "--results-json",
                "r.json",
                "s.wav",
            ],
            vec![
                "--model-version",
                "cohere",
                "--verbatim",
                "--style",
                "clean",
                "--results-json",
                "r.json",
                "s.wav",
            ],
            vec![
                "--model-version",
                "cohere",
                "--style",
                "raw",
                "--results-json",
                "r.json",
                "s.wav",
            ],
        ] {
            assert!(Arguments::parse(&args(&invalid)).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn serialize_words_rounds_timestamps_to_milliseconds() {
        let serialized = serialize_words(&[TimedWord {
            text: "hello".into(),
            start: 0.21,
            end: 1800.42,
        }]);
        assert_eq!(
            serialized,
            vec![serde_json::json!({
                "word": "hello",
                "start": 0.21,
                "end": 1800.42,
            })]
        );
    }
}
