use super::{TrayAction, control, menu_preferences, window};
use crate::{
    corrections::Corrections, history::HistoryStore, model::LocalModel, settings::Settings,
};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;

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
        "history-delete" | "fix-word" | "microphones" | "settings-set"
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
        "history-delete" | "fix-word" | "microphones" => operation(args),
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
}
