use crate::paths::{self, DEFAULT_MODEL_ID};
use bzip2::read::BzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
mod compat;
pub(crate) mod downloads;
mod manifest;
use manifest::{
    ModelManifest, default_model_manifest, digest_hex, manifest_artifact, manifest_sha256,
    quarantine_model_directory, validate_cached_model, validate_model_files,
    write_verification_stamp,
};
const MODEL_MANIFEST_JSON: &str =
    include_str!("../model-manifests/parakeet-tdt-ctc-110m-int8.json");
const ASR_ARTIFACT: &str = "asr";
const VAD_ARTIFACT: &str = "vad";
pub const VAD_FILE: &str = "silero_vad.onnx";
pub static SWITCH_CANCELLED: AtomicBool = AtomicBool::new(false);
static TRANSACTION_COUNTER: AtomicU64 = AtomicU64::new(0);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelProgress {
    Repairing,
    Downloading { received: u64, total: u64 },
    Installing,
    Ready,
}
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalModel {
    #[default]
    Compact,
    #[serde(rename = "cohere_transcribe_2")]
    CohereTranscribe2,
    #[serde(rename = "cohere_transcribe_2_nano", alias = "parakeet_v2")]
    CohereTranscribe2Nano,
    ParakeetV3,
    Nemotron,
}
impl LocalModel {
    pub const ALL: [Self; 5] = [
        Self::CohereTranscribe2,
        Self::CohereTranscribe2Nano,
        Self::ParakeetV3,
        Self::Compact,
        Self::Nemotron,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::CohereTranscribe2 => "cohere_transcribe_2",
            Self::CohereTranscribe2Nano => "cohere_transcribe_2_nano",
            Self::ParakeetV3 => "parakeet_v3",
            Self::Nemotron => "nemotron",
        }
    }

    pub fn is_cohere(self) -> bool {
        matches!(self, Self::CohereTranscribe2 | Self::CohereTranscribe2Nano)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Parakeet 110M · English",
            Self::CohereTranscribe2 => "Cohere Transcribe 2.0 · 2B · 14 languages",
            Self::CohereTranscribe2Nano => "Cohere Transcribe 2.0 Nano · 450M · Fast",
            Self::ParakeetV3 => "Parakeet v3 600M · Multilingual incl. Swedish",
            Self::Nemotron => "Nemotron 0.6B · 560 ms · Experimental",
        }
    }

    fn manifest(self) -> Result<ModelManifest, String> {
        match self {
            Self::Nemotron => serde_json::from_str(include_str!(
                "../model-manifests/nemotron-streaming-en-560ms-int8.json"
            ))
            .map_err(|error| error.to_string()),
            Self::ParakeetV3 => serde_json::from_str(include_str!(
                "../model-manifests/parakeet-tdt-600m-v3-int8.json"
            ))
            .map_err(|error| format!("invalid v3 manifest: {error}")),
            Self::Compact => default_model_manifest(),
            Self::CohereTranscribe2 => serde_json::from_str(include_str!(
                "../model-manifests/cohere-transcribe-2.0-q8.json"
            ))
            .map_err(|error| format!("invalid cohere 2.0 manifest: {error}")),
            Self::CohereTranscribe2Nano => serde_json::from_str(include_str!(
                "../model-manifests/cohere-transcribe-2.0-nano-q8.json"
            ))
            .map_err(|error| format!("invalid cohere 2.0 nano manifest: {error}")),
        }
    }

    pub fn directory(self) -> Result<PathBuf, String> {
        let default = paths::default_model_directory()?;
        match self {
            Self::Compact => Ok(default),
            Self::CohereTranscribe2
            | Self::CohereTranscribe2Nano
            | Self::ParakeetV3
            | Self::Nemotron => Ok(default
                .parent()
                .ok_or("model directory has no parent")?
                .join(self.manifest()?.model_id)),
        }
    }
}

pub fn validate_local_model(selection: LocalModel, directory: &Path) -> Result<(), String> {
    validate_local_model_until_cancelled(selection, directory, &AtomicBool::new(false))
}

pub(crate) fn validate_local_model_until_cancelled(
    selection: LocalModel,
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let manifest = selection.manifest()?;
    manifest::validate_manifest(&manifest)?;
    compat::validate_full(directory, &manifest, cancelled)
}

pub fn ensure_model(
    selection: LocalModel,
    cancelled: &AtomicBool,
    progress: impl FnMut(ModelProgress),
) -> Result<PathBuf, String> {
    if selection == LocalModel::Nemotron && !cfg!(any(target_os = "linux", target_os = "windows")) {
        return Err("Nemotron streaming is currently supported on Linux and Windows only".into());
    }
    ensure_selected_model(selection, cancelled, progress)
}

pub fn ensure_default_model(
    cancelled: &AtomicBool,
    mut progress: impl FnMut(ModelProgress),
) -> Result<PathBuf, String> {
    ensure_selected_model(LocalModel::Compact, cancelled, &mut progress)
}

fn ensure_selected_model(
    selection: LocalModel,
    cancelled: &AtomicBool,
    progress: impl FnMut(ModelProgress),
) -> Result<PathBuf, String> {
    let result = ensure_selected_model_inner(selection, cancelled, None, progress);
    #[cfg(target_os = "windows")]
    let result = report_model_result(selection, result, cancelled);
    result
}

#[cfg(target_os = "windows")]
pub(crate) fn report_model_result(
    selection: LocalModel,
    result: Result<PathBuf, String>,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
    let log = paths::model_install_log()
        .unwrap_or_else(|_| std::env::temp_dir().join("Koett Model Install.log"));
    diagnose_model_result(result, selection.id(), &log, cancelled)
}

fn ensure_selected_model_inner(
    selection: LocalModel,
    cancelled: &AtomicBool,
    reserved: Option<downloads::Download>,
    mut progress: impl FnMut(ModelProgress),
) -> Result<PathBuf, String> {
    let manifest = selection.manifest()?;
    manifest::validate_manifest(&manifest)?;
    let manifest_sha256 = match selection {
        LocalModel::Nemotron => digest_hex(&Sha256::digest(include_bytes!(
            "../model-manifests/nemotron-streaming-en-560ms-int8.json"
        ))),
        LocalModel::Compact => manifest_sha256(),
        LocalModel::ParakeetV3 => digest_hex(&Sha256::digest(include_bytes!(
            "../model-manifests/parakeet-tdt-600m-v3-int8.json"
        ))),
        LocalModel::CohereTranscribe2 => digest_hex(&Sha256::digest(include_bytes!(
            "../model-manifests/cohere-transcribe-2.0-q8.json"
        ))),
        LocalModel::CohereTranscribe2Nano => digest_hex(&Sha256::digest(include_bytes!(
            "../model-manifests/cohere-transcribe-2.0-nano-q8.json"
        ))),
    };
    let destination = selection.directory()?;
    check_cancelled(cancelled)?;
    if prepare_destination(
        &destination,
        &manifest,
        &manifest_sha256,
        cancelled,
        &mut progress,
    )? {
        progress(ModelProgress::Ready);
        return Ok(destination);
    }
    let _download = reserved.map_or_else(|| downloads::reserve(selection), Ok)?;
    let mut progress = downloads::tracked(selection, progress);
    let asr = manifest_artifact(&manifest, ASR_ARTIFACT)?;
    let vad = manifest_artifact(&manifest, VAD_ARTIFACT)?;
    let parent = destination
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", destination.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    let transaction = create_install_transaction(parent)?;
    let is_gguf = asr.source_url.ends_with(".gguf");
    let archive = transaction.join(if is_gguf {
        "model.gguf.part"
    } else {
        "model.tar.bz2.part"
    });
    let vad_download = transaction.join("silero_vad.onnx.part");
    let download_total = asr.bytes + vad.bytes;
    let result: Result<PathBuf, String> = (|| {
        download_file(
            "speech model",
            &asr.source_url,
            &archive,
            asr.bytes,
            &asr.sha256,
            0,
            download_total,
            cancelled,
            &mut progress,
        )?;
        download_file(
            "voice detector",
            &vad.source_url,
            &vad_download,
            vad.bytes,
            &vad.sha256,
            asr.bytes,
            download_total,
            cancelled,
            &mut progress,
        )?;
        downloads::check(cancelled)?;
        progress(ModelProgress::Installing);
        install_archive(
            &archive,
            &vad_download,
            &destination,
            &manifest,
            &manifest_sha256,
            cancelled,
            &mut progress,
        )?;
        progress(ModelProgress::Ready);
        Ok(destination.clone())
    })();
    let _ = fs::remove_dir_all(&transaction);
    result
}

fn create_install_transaction(parent: &Path) -> Result<PathBuf, String> {
    for _ in 0..1_000_u16 {
        let index = TRANSACTION_COUNTER.fetch_add(1, Ordering::Relaxed);
        let transaction = parent.join(format!(
            ".{DEFAULT_MODEL_ID}.install-{}-{index}",
            std::process::id()
        ));
        match fs::create_dir(&transaction) {
            Ok(()) => return Ok(transaction),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "could not create model install folder {}: {error}",
                    transaction.display()
                ));
            }
        }
    }
    Err(format!(
        "could not create a unique model install folder in {}",
        parent.display()
    ))
}

fn prepare_destination(
    destination: &Path,
    manifest: &ModelManifest,
    manifest_sha256: &str,
    cancelled: &AtomicBool,
    progress: &mut impl FnMut(ModelProgress),
) -> Result<bool, String> {
    for _ in 0..10_u8 {
        match compat::validate(destination, manifest, manifest_sha256, cancelled) {
            Ok(()) => return Ok(true),
            Err(error) if cancelled.load(Ordering::Acquire) => return Err(error),
            Err(_) if !destination.exists() => return Ok(false),
            Err(error) => {
                progress(ModelProgress::Repairing);
                let quarantine = match quarantine_model_directory(destination) {
                    Ok(quarantine) => quarantine,
                    Err(_) if !destination.exists() => continue,
                    Err(quarantine_error) => {
                        return Err(format!(
                            "the model cache failed verification ({error}); {quarantine_error}"
                        ));
                    }
                };
                if validate_cached_model(&quarantine, &manifest.files, manifest_sha256, cancelled)
                    .is_ok()
                {
                    if !destination.exists() {
                        match fs::rename(&quarantine, destination) {
                            Ok(()) => continue,
                            Err(_) if destination.exists() => continue,
                            Err(restore_error) => {
                                return Err(format!(
                                    "a valid model cache moved during repair and could not be restored from {}: {restore_error}",
                                    quarantine.display()
                                ));
                            }
                        }
                    }
                    continue;
                }
                return Ok(false);
            }
        }
    }
    Err(format!(
        "the model cache changed too many times while Koett checked {}",
        destination.display()
    ))
}

#[allow(clippy::too_many_arguments)]
fn download_file(
    label: &str,
    url: &str,
    path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
    progress_offset: u64,
    progress_total: u64,
    cancelled: &AtomicBool,
    progress: &mut impl FnMut(ModelProgress),
) -> Result<(), String> {
    let mut caches = Vec::new();
    if label == "voice detector" {
        caches.push(paths::default_model_directory()?.join(VAD_FILE));
    }
    if let Some(base) = directories::BaseDirs::new()
        && let Some(name) = url.rsplit('/').next()
    {
        caches.push(base.cache_dir().join("koett/model-evaluations").join(name));
        caches.push(base.cache_dir().join("koett/cohere-models").join(name));
    }
    if restore_cached_release(caches, cancelled, |input| {
        write_verified_download(
            label,
            input,
            path,
            expected_bytes,
            expected_sha256,
            cancelled,
            |received| {
                progress(ModelProgress::Downloading {
                    received: progress_offset + received,
                    total: progress_total,
                })
            },
        )
    })? {
        return Ok(());
    }
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(5)
        .timeout_global(Some(Duration::from_secs(30 * 60)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(5)))
        .tls_config(
            TlsConfig::builder()
                .provider(tls_provider())
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|error| format!("could not download the Koett {label}: {error}"))?;
    write_verified_download(
        label,
        response.body_mut().as_reader(),
        path,
        expected_bytes,
        expected_sha256,
        cancelled,
        |received| {
            progress(ModelProgress::Downloading {
                received: progress_offset + received,
                total: progress_total,
            });
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn restore_cached_release(
    caches: Vec<PathBuf>,
    cancelled: &AtomicBool,
    mut restore: impl FnMut(File) -> Result<(), String>,
) -> Result<bool, String> {
    for cached in caches.into_iter().filter(|path| path.is_file()) {
        downloads::check(cancelled)?;
        match File::open(cached)
            .map_err(|error| format!("could not open cached release: {error}"))
            .and_then(&mut restore)
        {
            Ok(()) => return Ok(true),
            Err(error) => {
                downloads::check(cancelled)?;
                // These prefixes belong to write_verified_download's destination
                // operations. Another source cannot fix a full or unwritable disk.
                if ["could not create ", "could not write ", "could not finish "]
                    .iter()
                    .any(|prefix| error.starts_with(prefix))
                {
                    return Err(error);
                }
                eprintln!("Cached release unavailable; trying another source: {error}");
            }
        }
    }
    Ok(false)
}

fn write_verified_download(
    label: &str,
    mut input: impl Read,
    path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let result = (|| {
        let mut output = File::create(path)
            .map_err(|error| format!("could not create {}: {error}", path.display()))?;
        let mut hasher = Sha256::new();
        let mut received = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            downloads::check(cancelled)?;
            let count = input
                .read(&mut buffer)
                .map_err(|error| format!("could not read the model download: {error}"))?;
            if count == 0 {
                break;
            }
            received += count as u64;
            if received > expected_bytes {
                return Err(format!(
                    "the {label} download is larger than the pinned release"
                ));
            }
            output
                .write_all(&buffer[..count])
                .map_err(|error| format!("could not write {}: {error}", path.display()))?;
            hasher.update(&buffer[..count]);
            progress(received);
        }
        output
            .sync_all()
            .map_err(|error| format!("could not finish {}: {error}", path.display()))?;
        if received != expected_bytes {
            return Err(format!(
                "the {label} download is incomplete: got {received} of {expected_bytes} bytes"
            ));
        }
        if digest_hex(&hasher.finalize()) != expected_sha256 {
            return Err(format!("the {label} download failed its SHA-256 check"));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn tls_provider() -> TlsProvider {
    #[cfg(target_os = "windows")]
    {
        TlsProvider::NativeTls
    }
    #[cfg(not(target_os = "windows"))]
    {
        TlsProvider::Rustls
    }
}

fn unpack_failure(path: &Path, error: &std::io::Error) -> String {
    let mut cause: &dyn std::error::Error = error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    format!("could not unpack model file {}: {cause}", path.display())
}

#[cfg(any(target_os = "windows", test))]
fn diagnose_model_result(
    result: Result<PathBuf, String>,
    model: &str,
    log: &Path,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
    result.map_err(|error| {
        if cancelled.load(Ordering::Acquire) || error.contains("\nModel log: ") || error.contains("\nModel log unavailable: ") {
            return error;
        }
        let details = format!("Model: {model}\n{error}\nRetry this command, choose the model again, or reopen Koett.\n");
        let write = log.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::OpenOptions::new().create(true).append(true).open(log).and_then(|mut file| file.write_all(details.as_bytes())));
        match write {
            Ok(()) => format!("{error}\nRetry this command, choose the model again, or reopen Koett.\nModel log: {}\n", log.display()),
            Err(log_error) => format!("{error}\nRetry this command, choose the model again, or reopen Koett; \nModel log unavailable: {}: {log_error}", log.display()),
        }
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn failure_log(message: &str) -> Option<&str> {
    message
        .rsplit_once("\nModel log: ")?
        .1
        .lines()
        .next()
        .filter(|path| !path.is_empty())
}

fn install_archive(
    archive: &Path,
    vad_download: &Path,
    destination: &Path,
    manifest: &ModelManifest,
    manifest_sha256: &str,
    cancelled: &AtomicBool,
    progress: &mut impl FnMut(ModelProgress),
) -> Result<(), String> {
    let transaction = archive
        .parent()
        .ok_or_else(|| format!("{} has no transaction folder", archive.display()))?;
    let extracted = transaction.join(&manifest.model_id);
    let is_gguf = manifest
        .files
        .iter()
        .any(|file| file.artifact == ASR_ARTIFACT && file.path == "model.gguf");
    if is_gguf {
        fs::create_dir_all(&extracted).map_err(|error| {
            format!(
                "could not create model folder {}: {error}",
                extracted.display()
            )
        })?;
        fs::rename(archive, extracted.join("model.gguf")).map_err(|error| {
            format!(
                "could not place {} into the model transaction: {error}",
                archive.display()
            )
        })?;
    } else {
        let input = File::open(archive)
            .map_err(|error| format!("could not open {}: {error}", archive.display()))?;
        let decoder = BzDecoder::new(input);
        let mut archive = tar::Archive::new(decoder);
        let entries = archive
            .entries()
            .map_err(|error| format!("could not read the model archive: {error}"))?;
        for entry in entries {
            downloads::check(cancelled)?;
            let mut entry =
                entry.map_err(|error| format!("could not read a model archive entry: {error}"))?;
            let kind = entry.header().entry_type();
            if !kind.is_file() && !kind.is_dir() {
                return Err("the model archive contains an unsupported entry type".to_string());
            }
            let path = entry
                .path()
                .map_err(|error| format!("could not read model entry path: {error}"))?
                .into_owned();
            if !entry.unpack_in(transaction).map_err(|error| {
                unpack_failure(
                    &transaction.join(
                        path.components()
                            .filter(|part| !matches!(part, std::path::Component::CurDir))
                            .collect::<PathBuf>(),
                    ),
                    &error,
                )
            })? {
                return Err("the model archive contains an unsafe path".to_string());
            }
        }
    }

    validate_model_files(
        &extracted,
        manifest
            .files
            .iter()
            .filter(|file| file.artifact == ASR_ARTIFACT),
        cancelled,
    )
    .map_err(|error| format!("the extracted speech model failed verification: {error}"))?;
    fs::rename(vad_download, extracted.join(VAD_FILE)).map_err(|error| {
        format!(
            "could not add {} to the model transaction: {error}",
            vad_download.display()
        )
    })?;
    let verified_files = validate_model_files(&extracted, &manifest.files, cancelled)
        .map_err(|error| format!("the complete model transaction failed verification: {error}"))?;
    write_verification_stamp(&extracted, &verified_files, manifest_sha256)?;

    if prepare_destination(destination, manifest, manifest_sha256, cancelled, progress)? {
        return Ok(());
    }
    match fs::rename(&extracted, destination) {
        Ok(()) => Ok(()),
        Err(rename_error) => {
            match compat::validate(destination, manifest, manifest_sha256, cancelled) {
                Ok(()) => Ok(()),
                Err(winner_error) => Err(format!(
                    "could not promote the complete model transaction to {}: {rename_error}; the competing cache is not valid: {winner_error}",
                    destination.display()
                )),
            }
        }
    }
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err(downloads::STOPPED.to_string())
    } else {
        Ok(())
    }
}

pub fn quarantine_default_model_after_load_failure(
    directory: &Path,
) -> Result<Option<PathBuf>, String> {
    let manifest = default_model_manifest()?;
    let cancelled = AtomicBool::new(false);
    match validate_model_files(directory, &manifest.files, &cancelled) {
        Ok(_) => Ok(None),
        Err(error) if directory.exists() => quarantine_model_directory(directory)
            .map(Some)
            .map_err(|quarantine_error| {
                format!("the model cache failed verification ({error}); {quarantine_error}")
            }),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests;
