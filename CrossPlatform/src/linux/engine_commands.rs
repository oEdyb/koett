use super::{TrayAction, control, menu_preferences, window};
use crate::{
    audio::AudioRecording,
    corrections::Corrections,
    history::{HistoryStore, TranscriptVersion},
    model::LocalModel,
    settings::Settings,
    transcription::{CohereTranscriber, ParakeetTranscriber, Transcriber},
};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::Instant;

pub(super) const ROUTE: &[u8] = b"engine ";

fn error(message: impl std::fmt::Display) -> Value {
    json!({"ok":false,"error":message.to_string()})
}

pub(super) fn cli(args: &[String]) -> bool {
    let Some(command) = args.first().map(String::as_str) else {
        return false;
    };
    if !matches!(
        command,
        "history-delete"
            | "history-versions"
            | "history-retranscribe"
            | "history-restore"
            | "fix-word"
            | "settings-reload"
            | "settings-set"
            | "microphones"
            | "models"
            | "model-use"
            | "model-download"
            | "model-cancel"
            | "watch"
    ) {
        return false;
    }
    let result = if command == "watch" && args.len() == 1 {
        super::engine_watch::client().map(|()| None)
    } else if matches!(
        command,
        "history-delete"
            | "history-versions"
            | "history-retranscribe"
            | "history-restore"
            | "fix-word"
            | "microphones"
            | "settings-set"
    ) {
        operation(args).map(Some)
    } else {
        serde_json::to_string(args)
            .map_err(|e| e.to_string())
            .and_then(|arguments| {
                let response = control::request(&format!("engine {arguments}"))
                    .map_err(|_| "Koett is not running. Launch Koett first".to_string())?;
                serde_json::from_str::<Value>(&response)
                    .map(Some)
                    .map_err(|_| "Invalid engine response".into())
            })
    };
    match result {
        Ok(None) => (),
        result => {
            let answer = result
                .map(|value| value.unwrap_or_else(|| json!({"ok":true})))
                .unwrap_or_else(error);
            let success = answer["ok"] == true;
            println!("{answer}");
            if !success {
                std::process::exit(1);
            }
        }
    }
    true
}

pub(super) fn serve(
    stream: &mut UnixStream,
    bytes: &[u8],
    sender: &Sender<TrayAction>,
    ui: &Sender<window::Update>,
) {
    let value = serde_json::from_slice::<Vec<String>>(bytes)
        .map_err(|_| "Invalid engine command".into())
        .and_then(|args| live_operation(&args, sender, ui))
        .unwrap_or_else(error);
    let _ = stream.write_all(value.to_string().as_bytes());
}

fn operation(args: &[String]) -> Result<Value, String> {
    match args.first().map(String::as_str) {
        Some("history-delete") if args.len() == 2 => {
            let deleted = match transcribed_file(&args[1])? {
                Some(path) => std::fs::remove_file(path).is_ok(),
                None => HistoryStore::open_default()?.delete(&args[1])?,
            };
            if !deleted {
                return Err("Sentence not found".into());
            }
            Ok(json!({"ok":true,"id":args[1]}))
        }
        Some("history-versions") if args.len() == 2 => history_versions(&args[1]),
        Some("history-retranscribe") => history_retranscribe(&args[1..]),
        Some("history-restore") if args.len() == 2 || args.len() == 3 => {
            history_restore(&args[1..])
        }
        Some("fix-word") if args.len() == 4 || (args.len() == 5 && args[4] == "--confirm") => {
            fix_word(&args[1], &args[2], &args[3], args.len() == 5)
        }
        Some("settings-set") if args.len() == 2 => set_settings(&args[1]),
        Some("microphones") if args.len() == 1 => Ok(
            json!({"ok":true,"devices":crate::audio::input_devices()?.iter().map(|device| json!({"id":device.id,"label":device.label})).collect::<Vec<_>>()}),
        ),
        _ => Err("Invalid arguments for engine command".into()),
    }
}

/// Words from a file are kept as a file of their own, and its name is their id.
fn transcribed_file(id: &str) -> Result<Option<std::path::PathBuf>, String> {
    let named = id
        .strip_prefix("Media-")
        .and_then(|rest| rest.strip_suffix(".md"))
        .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    if !named {
        return Ok(None);
    }
    Ok(Some(crate::paths::media_transcripts_directory()?.join(id)))
}

/// Changes the named settings and leaves the rest as they are on disk.
fn set_settings(changes: &str) -> Result<Value, String> {
    let changes: serde_json::Map<String, Value> =
        serde_json::from_str(changes).map_err(|error| format!("Invalid settings: {error}"))?;
    let mut edit = Settings::edit()?;
    let mut all = serde_json::to_value(&edit.settings).map_err(|error| error.to_string())?;
    all.as_object_mut()
        .ok_or("Invalid settings")?
        .extend(changes);
    edit.settings =
        serde_json::from_value(all).map_err(|error| format!("Invalid settings: {error}"))?;
    edit.commit()?;
    Ok(json!({"ok":true}))
}

fn fix_word(id: &str, wrong: &str, right: &str, confirm: bool) -> Result<Value, String> {
    if wrong.trim().is_empty() || right.trim().is_empty() || wrong == right {
        return Err("Give a misheard word and a different correction".into());
    }
    let heard = match transcribed_file(id)? {
        Some(path) => std::fs::read_to_string(path)
            .ok()
            .and_then(|all| Some(all.split_once("\n\n")?.1.trim().to_string())),
        None => HistoryStore::open_default()?
            .get(id)?
            .map(|record| record.text),
    }
    .ok_or("Sentence not found")?;
    let mut corrections = Corrections::load()?;
    let current = corrections
        .get(id)
        .map_or(heard.as_str(), |c| c.corrected.as_str());
    let corrected = replace_word(current, wrong, right)?;
    let mut edit = Settings::edit()?;
    let dictionary = crate::dictionary::add_form(&edit.settings.dictionary, right, wrong)?;
    if crate::dictionary::is_common(wrong)
        && !crate::dictionary::covers(&edit.settings.dictionary, right, wrong)
        && !confirm
    {
        return Ok(
            json!({"ok":false,"error":format!("“{wrong}” is an everyday word. Adding it changes every “{wrong}” you say."),"confirm":true}),
        );
    }
    corrections.record(
        id,
        &heard,
        &corrected,
        time::OffsetDateTime::now_utc()
            .unix_timestamp_nanos()
            .div_euclid(1_000_000) as i64,
    );
    corrections.save()?;
    edit.settings.dictionary = dictionary;
    edit.commit()?;
    Ok(json!({"ok":true,"id":id,"text":corrected}))
}

fn replace_word(text: &str, wrong: &str, right: &str) -> Result<String, String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut output = String::new();
    let mut end = 0;
    for (start, found) in text.match_indices(wrong) {
        let stop = start + found.len();
        if text[..start].chars().next_back().is_some_and(word)
            || text[stop..].chars().next().is_some_and(word)
        {
            continue;
        }
        output.push_str(&text[end..start]);
        output.push_str(right);
        end = stop;
    }
    if end == 0 {
        return Err("The misheard word is not in this sentence".into());
    }
    output.push_str(&text[end..]);
    Ok(output)
}

fn now_unix_ms() -> i64 {
    time::OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as i64
}

fn clear_correction(id: &str) -> Result<(), String> {
    let mut corrections = Corrections::load()?;
    let before = corrections.entries.len();
    corrections.entries.retain(|entry| entry.id != id);
    if corrections.entries.len() != before {
        corrections.save()?;
    }
    Ok(())
}

fn apply_text_rules(raw: &str, settings: &Settings) -> String {
    let spelled = crate::dictionary::apply(raw, &settings.dictionary);
    crate::replacements::apply_with_snippets(
        &spelled,
        &settings.replacements,
        &settings.snippets,
        |_, _| {},
    )
}

fn reformat_record(
    store: &HistoryStore,
    id: &str,
    settings: &Settings,
    now_ms: i64,
) -> Result<(TranscriptVersion, Vec<TranscriptVersion>), String> {
    let current = store.get(id)?.ok_or("Sentence not found")?;
    let source = current
        .raw_text
        .as_deref()
        .unwrap_or(&current.text)
        .to_owned();
    let text = apply_text_rules(&source, settings);
    let raw_text = (text != source).then_some(source.as_str());
    let model_label = if current.model.ends_with(" (reformatted)") {
        current.model
    } else {
        format!("{} (reformatted)", current.model)
    };
    let version = store.record_retranscription(id, &model_label, &text, raw_text, 0, now_ms)?;
    let versions = store.versions(id)?;
    Ok((version, versions))
}

fn history_versions(id: &str) -> Result<Value, String> {
    let store = HistoryStore::open_default()?;
    let current = store.get(id)?.ok_or("Sentence not found")?;
    let has_audio = store
        .audio(id)?
        .is_some_and(|audio| Path::new(&audio.audio_path).is_file());
    let versions = store.versions(id)?;
    let models = LocalModel::ALL
        .into_iter()
        .filter(|model| *model != LocalModel::Nemotron)
        .map(|model| {
            let installed = crate::model::downloads::details(model)
                .map(|(_, downloaded)| downloaded)
                .unwrap_or(false);
            let model_name = model
                .directory()
                .ok()
                .and_then(|dir| dir.file_name().map(|n| n.to_string_lossy().into_owned()));
            json!({
                "id": model.id(),
                "label": model.label(),
                "model_name": model_name,
                "installed": installed,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "ok": true,
        "id": id,
        "current": {
            "model": current.model,
            "text": current.text,
            "raw_text": current.raw_text,
        },
        "has_audio": has_audio,
        "versions": versions,
        "models": models,
    }))
}

fn history_retranscribe(args: &[String]) -> Result<Value, String> {
    let (id, model_arg, reformat) = match args {
        [id] => (id.as_str(), None, false),
        [id, flag] if flag == "--reformat" => (id.as_str(), None, true),
        [id, flag, model] if flag == "--model" => (id.as_str(), Some(model.as_str()), false),
        _ => {
            return Err(
                "Usage: history-retranscribe <id> [--model <model_id> | --reformat]".into(),
            );
        }
    };
    let store = HistoryStore::open_default()?;
    let settings = Settings::load()?;
    let now_ms = now_unix_ms();
    if reformat {
        let (version, versions) = reformat_record(&store, id, &settings, now_ms)?;
        clear_correction(id)?;
        return Ok(json!({
            "ok": true,
            "id": id,
            "version": version,
            "versions": versions,
        }));
    }

    let _ = store.get(id)?.ok_or("Sentence not found")?;
    let audio_meta = store
        .audio(id)?
        .ok_or("No archived audio is available for this sentence")?;
    let audio_path = Path::new(&audio_meta.audio_path);
    if !audio_path.is_file() {
        return Err("Archived audio file is no longer on disk".into());
    }
    let audio = AudioRecording::read_wav(audio_path)?;
    let target = match model_arg {
        Some(requested) => LocalModel::ALL
            .into_iter()
            .find(|candidate| {
                candidate.id() == requested
                    || candidate
                        .directory()
                        .ok()
                        .and_then(|dir| {
                            dir.file_name()
                                .map(|name| name.to_string_lossy() == requested)
                        })
                        .unwrap_or(false)
            })
            .ok_or_else(|| format!("Unknown speech model: {requested}"))?,
        None => match settings.selected_model {
            LocalModel::Nemotron => LocalModel::Compact,
            other => other,
        },
    };
    if target == LocalModel::Nemotron {
        return Err(
            "Nemotron streaming does not support offline retranscription; choose another model"
                .into(),
        );
    }
    let directory = target.directory()?;
    let (_, installed) = crate::model::downloads::details(target)?;
    if !installed {
        crate::model::validate_local_model(target, &directory)
            .map_err(|_| format!("{} is not installed", target.label()))?;
    }

    let started = Instant::now();
    let transcript = if target.is_cohere() {
        let mut engine = CohereTranscriber::load(&directory, 4)?;
        engine.transcribe(&audio)?
    } else {
        let mut engine =
            ParakeetTranscriber::load_with_dictionary(&directory, 2, &settings.dictionary)?;
        engine.transcribe(&audio)?
    };
    let asr_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let spoken = transcript.text.trim().to_string();
    if spoken.is_empty() {
        return Err("Retranscription produced no speech".into());
    }
    let text = apply_text_rules(&spoken, &settings);
    let raw_text = (text != spoken).then_some(spoken.as_str());
    let model_label = directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(target.id())
        .to_string();
    let version =
        store.record_retranscription(id, &model_label, &text, raw_text, asr_ms, now_ms)?;
    let versions = store.versions(id)?;
    clear_correction(id)?;
    Ok(json!({
        "ok": true,
        "id": id,
        "version": version,
        "versions": versions,
    }))
}

fn history_restore(args: &[String]) -> Result<Value, String> {
    let id = args.first().ok_or("Missing transcript ID")?;
    let version_id = match args.get(1) {
        Some(raw) => Some(
            raw.parse::<i64>()
                .map_err(|_| format!("Invalid version ID: {raw}"))?,
        ),
        None => None,
    };
    let store = HistoryStore::open_default()?;
    let record = store.restore_version(id, version_id)?;
    let versions = store.versions(id)?;
    clear_correction(id)?;
    Ok(json!({
        "ok": true,
        "id": id,
        "record": record,
        "versions": versions,
    }))
}

fn live_operation(
    args: &[String],
    sender: &Sender<TrayAction>,
    ui: &Sender<window::Update>,
) -> Result<Value, String> {
    let command = args
        .first()
        .map(String::as_str)
        .ok_or("Missing engine command")?;
    match command {
        "models" if args.len() == 1 => models(),
        "settings-reload" if args.len() == 1 => {
            let (tx, rx) = std::sync::mpsc::channel();
            ui.send(window::Update::ReloadSettings(tx))
                .map_err(|_| "Koett is stopping")?;
            rx.recv_timeout(std::time::Duration::from_secs(3))
                .map_err(|_| "Settings reload timed out".into())
        }
        "model-use" | "model-download" | "model-cancel" if args.len() == 2 => {
            let model = LocalModel::ALL
                .into_iter()
                .find(|model| model.id() == args[1])
                .ok_or("Unknown speech model")?;
            if command == "model-cancel" {
                crate::model::downloads::cancel(model)?;
                return Ok(json!({"ok":true}));
            }
            crate::model::downloads::forget_failure();
            if command == "model-download" {
                return crate::model::downloads::start(model)
                    .map(|()| json!({"ok":true,"status":"download_requested"}));
            }
            if crate::runtime::first_model::waiting() {
                crate::runtime::first_model::choose(model);
                return Ok(json!({"ok":true,"status":"change_requested"}));
            }
            let value = menu_preferences::request(sender, format!("menu-model {}", model.id()));
            if value["ok"] == false {
                return Err(value["error"]["message"]
                    .as_str()
                    .unwrap_or("Model selection failed")
                    .into());
            }
            Ok(json!({"ok":true,"status":"change_requested"}))
        }
        "history-delete"
        | "history-versions"
        | "history-retranscribe"
        | "history-restore"
        | "fix-word"
        | "microphones" => operation(args),
        _ => Err("Invalid arguments for engine command".into()),
    }
}

fn models() -> Result<Value, String> {
    let active = menu_preferences::ACTIVE
        .read()
        .map_err(|e| e.to_string())?
        .clone();
    let recommended = super::app::models::recommended();
    let models = LocalModel::ALL.into_iter().map(|model| {
        let (bytes, downloaded) = crate::model::downloads::details(model)?;
        let selected = model.directory()?.file_name().is_some_and(|name| name.to_string_lossy() == active);
        Ok(json!({"id":model.id(),"name":model.label(),"size":bytes,"downloaded":downloaded,"selected":selected,"downloading":crate::model::downloads::progress(model),"error":crate::model::downloads::failure(model),"recommended":model==recommended,"languages":match model {LocalModel::Compact|LocalModel::Nemotron => vec!["en"], LocalModel::ParakeetV3 => vec!["en","es","fr","de","bg","hr","cs","da","nl","et","fi","el","hu","it","lv","lt","mt","pl","pt","ro","sk","sl","sv","ru","uk"], _ => vec!["ar","de","el","en","es","fr","it","ja","ko","nl","pl","pt","vi","zh"]}}))
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(json!({"ok":true,"models":models}))
}

pub(super) fn reload(saved: &dyn Fn(&Settings)) -> Value {
    let result = (|| {
        let settings = Settings::load()?;
        settings.validate_shortcuts()?;
        super::set_start_at_login(settings.start_at_login)?;
        saved(&settings);
        Ok(json!({"ok":true}))
    })();
    result.unwrap_or_else(|message: String| error(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_use_answers_setup_without_sending_a_tray_switch() {
        let (tray, requests) = std::sync::mpsc::channel();
        let (ui, _) = std::sync::mpsc::channel();
        let model = LocalModel::CohereTranscribe2Nano;
        let mut reply = None;
        let choice = crate::runtime::first_model::test_choice(|| {
            reply = Some(live_operation(
                &["model-use".into(), model.id().into()],
                &tray,
                &ui,
            ));
        });
        assert_eq!(choice, Some(model));
        assert_eq!(reply.unwrap().unwrap()["status"], "change_requested");
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn replacements_respect_word_boundaries_and_keep_punctuation() {
        assert_eq!(
            replace_word("cat, cat! scatter cat.", "cat", "Koett").unwrap(),
            "Koett, Koett! scatter Koett."
        );
        assert!(replace_word("scatter", "cat", "Koett").is_err());
        assert_eq!(
            replace_word("a mis heard word.", "mis heard", "Koett").unwrap(),
            "a Koett word."
        );
    }

    #[test]
    fn reformat_record_applies_dictionary_and_replacements_and_supports_restore() {
        let dir =
            std::env::temp_dir().join(format!("koett-engine-cmd-reformat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("history.sqlite3");
        let store = HistoryStore::open(&db).unwrap();
        store
            .save(&crate::history::HistoryRecord {
                id: "rec-1".into(),
                created_at_ms: 1_000,
                model: "cohere-transcribe-2".into(),
                text: "use fuid audio with foo".into(),
                raw_text: None,
            })
            .unwrap();
        let settings = Settings {
            dictionary: vec![crate::dictionary::DictionaryEntry::new(
                "FluidAudio",
                &["fuid audio"],
            )],
            replacements: vec![crate::replacements::Replacement {
                phrase: "foo".into(),
                replacement: "bar".into(),
            }],
            ..Settings::default()
        };

        let (version, versions) = reformat_record(&store, "rec-1", &settings, 2_000).unwrap();
        assert_eq!(version.text, "use FluidAudio with bar");
        assert_eq!(version.raw_text.as_deref(), Some("use fuid audio with foo"));
        assert_eq!(version.model, "cohere-transcribe-2 (reformatted)");
        assert_eq!(version.asr_ms, 0);
        assert_eq!(versions.len(), 2);

        let restored = store.restore_version("rec-1", None).unwrap();
        assert_eq!(restored.text, "use fuid audio with foo");
        assert_eq!(restored.model, "cohere-transcribe-2");
        assert_eq!(store.versions("rec-1").unwrap().len(), 2);

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
