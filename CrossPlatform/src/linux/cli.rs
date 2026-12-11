use super::{control, meeting_control, set_start_at_login, unknown_command, updates};
use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OfflineMode {
    Error,
    NotRunningJson,
    UpdatesOffline,
}

use OfflineMode::{Error, NotRunningJson, UpdatesOffline};

type ForwardSpec = (&'static str, OfflineMode, bool);

const FORWARD_COMMANDS: &[ForwardSpec] = &[
    ("paste-target-status", Error, false),
    ("permissions", Error, false),
    ("permissions-status", Error, false),
    ("drawing-status", Error, true),
    ("undo-drawing", Error, true),
    ("undo", NotRunningJson, true),
    ("draw-lock", Error, true),
    ("status", NotRunningJson, true),
    ("history", NotRunningJson, false),
    ("dictionary", NotRunningJson, false),
    ("check-updates", NotRunningJson, true),
    ("update-status", UpdatesOffline, false),
    ("rollback-update", UpdatesOffline, true),
    ("shortcuts-status", Error, false),
    ("shortcuts-edit", Error, false),
    ("media-current", Error, false),
    ("media-status", Error, false),
    ("media-copy", Error, false),
    ("copy-last", Error, true),
    ("paste-last", Error, true),
    ("copy-unsaved", Error, true),
    ("retry-unsaved", Error, true),
    ("recovery-status", Error, true),
    ("media-transcripts", Error, true),
    ("failed-transcripts", Error, true),
    ("failed-recordings", Error, true),
    ("quit", Error, true),
];

fn forward_spec(name: &str) -> Option<&'static ForwardSpec> {
    FORWARD_COMMANDS.iter().find(|spec| spec.0 == name)
}
fn forward(command: &str, offline: OfflineMode, fail_on_false: bool) -> Result<(), String> {
    let response = match control::request(command) {
        Ok(response) => response,
        // Rollback acts, so this must only run once: not in a guard and again here.
        Err(_) if offline == OfflineMode::UpdatesOffline => {
            let answer = updates::offline(command).unwrap_or_default();
            println!("{answer}");
            std::process::exit(if answer["ok"] == true { 0 } else { 1 });
        }
        Err(_) if offline == OfflineMode::NotRunningJson => {
            println!(
                "{}",
                serde_json::json!({"ok":false,"error":{"code":"not_running","message":"Start Koett and retry"}})
            );
            std::process::exit(1);
        }
        Err(error) => return Err(error),
    };
    println!("{response}");
    if fail_on_false
        && serde_json::from_str::<serde_json::Value>(&response).map_err(|e| e.to_string())?["ok"]
            == false
    {
        std::process::exit(1);
    }
    Ok(())
}
#[cfg(feature = "ask")]
fn read_stdin(limit: u64, error: &'static str) -> Result<String, String> {
    use std::io::Read;
    let mut input = String::new();
    std::io::stdin()
        .take(limit)
        .read_to_string(&mut input)
        .map_err(|_| error)?;
    Ok(input)
}
fn shortcuts_help() -> serde_json::Value {
    serde_json::json!({"ok":true,"commands":["shortcuts-status","shortcuts-edit","settings"],"editing":"X11: Settings > Shortcuts. Wayland: shortcuts-edit opens the live desktop session."})
}
fn media_help() -> serde_json::Value {
    serde_json::json!({"ok":true,"commands":["media HTTP(S)_URL","transcribe-url HTTP(S)_URL","transcribe-file ABSOLUTE_PATH","media-current","media-status","media-copy","cancel-media","media-transcripts"],"current":"Reads only the focused accessible document; otherwise opens manual URL entry","result":"Separate media cache; status never prints transcript text"})
}
fn recovery_help() -> serde_json::Value {
    serde_json::json!({"commands":["copy-last","paste-last","paste-target-status","copy-unsaved","retry-unsaved","recovery-status","media-transcripts","failed-transcripts","failed-recordings","quit"],"paste_last":"Posts paste to the unchanged niri/KWin/X11 target; otherwise copies with an error. Success confirms key posting, not target consumption."})
}
pub(super) fn run_if_command() -> Result<bool, String> {
    if super::engine_commands::cli(&std::env::args().skip(1).collect::<Vec<_>>()) {
        return Ok(true);
    }
    let mut command = std::env::args().nth(1).unwrap_or_else(|| "show".into());
    if command == "meeting" {
        std::process::exit(meeting_control::run(
            &std::env::args().skip(2).collect::<Vec<_>>(),
        ));
    }
    if command == "update-build" {
        updates::print_build();
        return Ok(true);
    }
    if command == "update-watch" {
        updates::watch(&std::env::args().skip(2).collect::<Vec<_>>())?;
        return Ok(true);
    }
    if command.starts_with("menu-") {
        if command == "menu-help" {
            println!(
                "{}",
                serde_json::json!({"ok":true,"commands":["menu-status","menu-image-paste APP_ID ctrl_v|ctrl_shift_v|default","menu-model compact|parakeet_v2|parakeet_v3|nemotron","menu-mode toggle|hold","menu-microphone default|CPAL_ID","menu-login on|off", "menu-dictionary-import ABSOLUTE_PATH", "menu-format raw|s1-mini", "menu-format style casual|semi-casual|semi-formal|formal", "menu-format structure prose|lists", "menu-format context general|email", "menu-open models|formatting|about|settings"]})
            );
        } else {
            let forwarded = std::iter::once(command)
                .chain(std::env::args().skip(2))
                .collect::<Vec<_>>()
                .join(" ");
            forward(&forwarded, OfflineMode::Error, true)?;
        }
        return Ok(true);
    }
    let help = match command.as_str() {
        "shortcuts-help" => Some(shortcuts_help()),
        "media-help" => Some(media_help()),
        "recovery-help" => Some(recovery_help()),
        _ => None,
    };
    if let Some(help) = help {
        println!("{help}");
        return Ok(true);
    }
    if let Some(&(name, offline, fail_on_false)) = forward_spec(&command) {
        forward(name, offline, fail_on_false)?;
        return Ok(true);
    }
    #[cfg(feature = "ask")]
    if command == "ask-status" {
        println!("{}", control::ask_status()?);
        return Ok(true);
    }
    #[cfg(feature = "ask")]
    if command == "ask-help" {
        println!(
            "{}",
            serde_json::json!({"commands": ["ask", "ask-start", "ask-stop", "ask-cancel", "ask-status", "ask-configure < configuration.json", "ask-key PROVIDER < secret", "ask-key cartesia < secret", "ask-speech-configure < configuration.json", "ask-speech-status"], "desktop_shortcut": "Ctrl+Alt+Space; portal-managed on Wayland", "configuration": {"enabled": false, "provider": "groq|openRouter|custom", "model": "provider model identifier", "endpoint": "HTTPS chat completions URL"}})
        );
        return Ok(true);
    }
    #[cfg(feature = "ask")]
    if command == "ask-speech-configure" {
        let input = read_stdin(4097, "Cannot read speech configuration")?;
        if input.len() > 4096 {
            return Err("Speech configuration exceeds limit".into());
        }
        let config: crate::assistant::speech::Configuration =
            serde_json::from_str(&input).map_err(|_| "Invalid speech configuration")?;
        config.save()?;
        println!("{{\"ok\":true}}");
        return Ok(true);
    }
    #[cfg(feature = "ask")]
    if command == "ask-speech-status" {
        println!(
            "{}",
            serde_json::json!({"ok":true,"configuration":crate::assistant::speech::Configuration::load()?,"voices":crate::assistant::speech::VOICES.map(|v|v.0)})
        );
        return Ok(true);
    }
    #[cfg(feature = "ask")]
    if command == "ask-configure" {
        let input = read_stdin(16385, "Cannot read configuration")?;
        if input.len() > 16384 {
            return Err("Configuration exceeds limit".into());
        }
        let configuration: crate::assistant::Configuration =
            serde_json::from_str(&input).map_err(|_| "Invalid Ask configuration")?;
        configuration.save()?;
        println!("{{\"ok\":true}}");
        return Ok(true);
    }
    #[cfg(feature = "ask")]
    if command == "ask-key" {
        let provider = std::env::args()
            .nth(2)
            .ok_or("Usage: koett ask-key PROVIDER < secret")?;
        let key = read_stdin(8193, "Cannot read key")?;
        crate::assistant::secret(
            &provider,
            Some(key.trim()),
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        println!("{{\"ok\":true}}");
        return Ok(true);
    }
    #[cfg(not(feature = "ask"))]
    if command == "ask" || command.starts_with("ask-") {
        return Err("Ask is not available in this build".into());
    }
    if command == "media" {
        let source = std::env::args()
            .nth(2)
            .ok_or("Usage: koett media HTTP(S)_URL")?;
        if std::env::args().count() != 3 {
            return Err("Usage: koett media HTTP(S)_URL".into());
        }
        crate::media_transcription::validate_url(&source)?;
        command = format!("media {source}");
    }
    // The Mac control names, for scripts that work on both.
    if command == "transcribe-url" || command == "transcribe-file" {
        let usage = format!(
            "Usage: koett {command} {}",
            if command == "transcribe-url" {
                "HTTP(S)_URL"
            } else {
                "ABSOLUTE_PATH"
            }
        );
        let source = std::env::args().nth(2).ok_or(usage.clone())?;
        if std::env::args().count() != 3 {
            return Err(usage);
        }
        if command == "transcribe-url" {
            crate::media_transcription::validate_url(&source)?;
        } else {
            crate::media_transcription::validate_file(&source)?;
        }
        command = format!("media {source}");
    }
    if matches!(command.as_str(), "show" | "--background")
        && let Ok(settings) = Settings::load()
        && let Err(error) = set_start_at_login(settings.start_at_login)
    {
        eprintln!("Launch at login: {error}");
    }
    if !matches!(command.as_str(), "show" | "--background")
        && control::tray_action(&command).is_none()
    {
        println!("{}", unknown_command());
        std::process::exit(1);
    }
    if control::send(&command).is_ok() {
        if command.starts_with("ask") {
            println!("{{\"ok\":true,\"accepted\":true}}");
        }
        return Ok(true);
    }
    if !matches!(command.as_str(), "show" | "--background") {
        return Err("Koett is not running. Launch Koett first".into());
    }
    Ok(false)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_table_preserves_offline_modes_and_failure_flags() {
        for (name, expected) in [
            ("status", (NotRunningJson, true)),
            ("history", (NotRunningJson, false)),
            ("update-status", (UpdatesOffline, false)),
            ("rollback-update", (UpdatesOffline, true)),
            ("permissions", (Error, false)),
            ("media-copy", (Error, false)),
            ("quit", (Error, true)),
        ] {
            let behavior = forward_spec(name).map(|&(_, offline, fail)| (offline, fail));
            assert_eq!(behavior, Some(expected));
        }
        assert!(forward_spec("not-a-command").is_none());
    }

    #[test]
    fn help_json_lists_stay_aligned_with_forward_table() {
        for (help, expected) in [
            (shortcuts_help(), "shortcuts-status,shortcuts-edit"),
            (
                media_help(),
                "media-current,media-status,media-copy,media-transcripts",
            ),
            (
                recovery_help(),
                "copy-last,paste-last,paste-target-status,copy-unsaved,retry-unsaved,recovery-status,media-transcripts,failed-transcripts,failed-recordings,quit",
            ),
        ] {
            let forwarded = help["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .filter(|name| forward_spec(name).is_some())
                .collect::<Vec<_>>()
                .join(",");
            assert_eq!(forwarded, expected);
        }
    }
}
