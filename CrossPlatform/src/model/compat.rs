use super::manifest::{ModelManifest, digest_hex, validate_cached_model, validate_model_files};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

fn legacy_json(manifest: &ModelManifest) -> Option<&'static str> {
    match manifest.model_id.as_str() {
        "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8" => Some(include_str!(
            "../../model-manifests/parakeet-tdt-600m-v3-int8-legacy.json"
        )),
        "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8" => Some(include_str!(
            "../../model-manifests/parakeet-tdt-600m-v2-int8-legacy.json"
        )),
        _ => None,
    }
}

pub(super) fn legacy(manifest: &ModelManifest) -> Option<ModelManifest> {
    serde_json::from_str(legacy_json(manifest)?).ok()
}

pub(super) fn validate(
    directory: &Path,
    manifest: &ModelManifest,
    hash: &str,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    match validate_cached_model(directory, &manifest.files, hash, cancelled) {
        Ok(()) => Ok(()),
        Err(error) if !cancelled.load(Ordering::Acquire) => {
            let Some(json) = legacy_json(manifest) else {
                return Err(error);
            };
            let legacy: ModelManifest = serde_json::from_str(json).map_err(|e| e.to_string())?;
            validate_cached_model(
                directory,
                &legacy.files,
                &digest_hex(&Sha256::digest(json.as_bytes())),
                cancelled,
            )
        }
        Err(error) => Err(error),
    }
}

pub(super) fn validate_full(
    directory: &Path,
    manifest: &ModelManifest,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    match validate_model_files(directory, &manifest.files, cancelled) {
        Ok(_) => Ok(()),
        Err(error) if !cancelled.load(Ordering::Acquire) => match legacy(manifest) {
            Some(legacy) => validate_model_files(directory, &legacy.files, cancelled).map(|_| ()),
            None => Err(error),
        },
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaced_releases_keep_the_old_file_sets_as_separate_alternatives() {
        for (json, size) in [
            (
                include_str!("../../model-manifests/parakeet-tdt-600m-v3-int8.json"),
                487211443,
            ),
            (
                include_str!("../../model-manifests/parakeet-tdt-600m-v2-int8.json"),
                482440461,
            ),
        ] {
            let manifest: ModelManifest = serde_json::from_str(json).unwrap();
            let old = legacy(&manifest).unwrap();
            assert_eq!(manifest.artifacts[0].bytes, size);
            assert_ne!(manifest.artifacts[0].sha256, old.artifacts[0].sha256);
            assert_eq!(manifest.files.len(), old.files.len());
            assert!(
                manifest
                    .files
                    .iter()
                    .zip(old.files)
                    .any(|(new, old)| new.sha256 != old.sha256)
            );
        }
    }
}
