use std::path::PathBuf;

use directories::ProjectDirs;

const QUALIFIER: &str = "com";
const ORGANIZATION: &str = "DybergCo";
const APPLICATION: &str = "Koett";
pub const DEFAULT_MODEL_ID: &str = "sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8";

fn project_directories() -> Result<ProjectDirs, String> {
    ProjectDirs::from(QUALIFIER, ORGANIZATION, APPLICATION)
        .ok_or_else(|| "could not find the current user's data directory".to_string())
}

pub fn settings_file() -> Result<PathBuf, String> {
    Ok(project_directories()?.config_dir().join("settings.json"))
}

pub fn history_database() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("History.sqlite3"))
}

pub fn history_file() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Transcripts.md"))
}

pub fn history_audio_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Audio History"))
}

/// Corrections made with "Fix a word", kept apart from the shared history database.
pub fn corrections_file() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Corrections.json"))
}

pub fn failed_transcripts_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Failed Transcripts"))
}

pub fn default_model_directory() -> Result<PathBuf, String> {
    if let Some(directory) = std::env::var_os("KOETT_MODEL_DIR") {
        return Ok(PathBuf::from(directory));
    }

    let executable = std::env::current_exe()
        .map_err(|error| format!("could not find the Koett executable: {error}"))?;
    let parent = executable
        .parent()
        .ok_or_else(|| "the Koett executable has no parent directory".to_string())?;
    let bundled = parent.join("model");
    if bundled.is_dir() {
        return Ok(bundled);
    }

    Ok(project_directories()?
        .data_local_dir()
        .join("models")
        .join(DEFAULT_MODEL_ID))
}

pub fn formatting_model_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.cache_dir().join("S1-mini"))
}

/// Derived hotword vocabulary for one model; never written into the model folder.
pub fn hotword_vocabulary(model: &str) -> Result<PathBuf, String> {
    Ok(project_directories()?
        .cache_dir()
        .join("Hotwords")
        .join(format!("{model}.vocab")))
}

pub fn last_transcript() -> Result<PathBuf, String> {
    Ok(project_directories()?
        .data_dir()
        .join("Last Transcript.txt"))
}
pub fn media_transcripts_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Media Transcripts"))
}
pub fn meetings_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Meetings"))
}
pub fn updates_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_local_dir().join("updates"))
}
pub fn failed_recordings_directory() -> Result<PathBuf, String> {
    Ok(project_directories()?.data_dir().join("Failed Recordings"))
}

#[cfg(target_os = "windows")]
pub fn model_install_log() -> Result<PathBuf, String> {
    Ok(project_directories()?
        .data_local_dir()
        .join("models")
        .join("Model Install.log"))
}

#[cfg(test)]
mod tests {
    use super::{history_audio_directory, history_file, meetings_directory, settings_file};

    #[test]
    fn settings_and_history_use_platform_directories() {
        let settings = settings_file().unwrap();
        let history = history_file().unwrap();

        assert_eq!(settings.file_name().unwrap(), "settings.json");
        assert_eq!(history.file_name().unwrap(), "Transcripts.md");
        assert!(settings.parent().is_some());
        assert!(history.parent().is_some());
    }

    #[test]
    fn meetings_and_audio_history_use_the_same_data_directory_as_history() {
        let history = history_file().unwrap();
        assert_eq!(
            meetings_directory().unwrap(),
            history.with_file_name("Meetings")
        );
        assert_eq!(
            history_audio_directory().unwrap(),
            history.with_file_name("Audio History")
        );
    }
}
