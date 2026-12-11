use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use bzip2::Compression;
use bzip2::write::BzEncoder;
use sha2::{Digest, Sha256};

use super::manifest::{ModelArtifact, ModelFile};
use super::{
    ASR_ARTIFACT, DEFAULT_MODEL_ID, ModelManifest, VAD_ARTIFACT, VAD_FILE,
    create_install_transaction, default_model_manifest, digest_hex, install_archive,
    quarantine_model_directory, validate_cached_model, validate_model_files,
    write_verified_download,
};

fn temporary_directory(label: &str) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("koett-{label}-{}-{nonce}", std::process::id()))
}

fn file(path: &str, contents: &[u8]) -> ModelFile {
    ModelFile {
        artifact: "test".to_string(),
        path: path.to_string(),
        bytes: contents.len() as u64,
        sha256: digest_hex(&Sha256::digest(contents)),
    }
}

fn write_valid_files(directory: &std::path::Path, files: &[(&str, &[u8])]) {
    fs::create_dir_all(directory).unwrap();
    for (path, contents) in files {
        let destination = directory.join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(destination, contents).unwrap();
    }
}

fn artifact_file(artifact: &str, path: &str, contents: &[u8]) -> ModelFile {
    let mut file = file(path, contents);
    file.artifact = artifact.to_string();
    file
}

fn test_artifact(id: &str) -> ModelArtifact {
    ModelArtifact {
        id: id.to_string(),
        source_url: format!("https://example.test/{id}"),
        immutable_revision: format!("sha256:{}", "a".repeat(64)),
        bytes: 1,
        sha256: "a".repeat(64),
        license: "MIT".to_string(),
        upstream_reference_url: format!("https://example.test/{id}/source"),
    }
}

fn test_manifest(files: Vec<ModelFile>) -> ModelManifest {
    ModelManifest {
        schema_version: 1,
        app_model_schema_version: 1,
        model_id: DEFAULT_MODEL_ID.to_string(),
        purpose: "test".to_string(),
        artifacts: vec![test_artifact(ASR_ARTIFACT), test_artifact(VAD_ARTIFACT)],
        files,
    }
}

fn write_test_archive(parent: &std::path::Path, files: &[(&str, &[u8])]) -> std::path::PathBuf {
    let source = parent.join("archive-source");
    let model_root = source.join(DEFAULT_MODEL_ID);
    write_valid_files(&model_root, files);
    let archive_path = parent.join("model.tar.bz2");
    let output = File::create(&archive_path).unwrap();
    let encoder = BzEncoder::new(output, Compression::best());
    let mut archive = tar::Builder::new(encoder);
    archive
        .append_dir_all(DEFAULT_MODEL_ID, &model_root)
        .unwrap();
    let encoder = archive.into_inner().unwrap();
    encoder.finish().unwrap();
    fs::remove_dir_all(source).unwrap();
    archive_path
}

#[test]
fn embedded_manifest_matches_the_pinned_default_model() {
    let manifest = default_model_manifest().unwrap();

    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.app_model_schema_version, 1);
    assert_eq!(manifest.model_id, DEFAULT_MODEL_ID);
    assert_eq!(manifest.artifacts.len(), 2);
    assert_eq!(manifest.files.len(), 5);
    assert!(
        manifest
            .files
            .iter()
            .any(|file| file.path == "test_wavs/0.wav")
    );
    assert!(
        manifest
            .files
            .iter()
            .any(|file| file.path == "test_wavs/1.wav")
    );
    assert!(manifest.artifacts.iter().all(|artifact| {
        artifact.immutable_revision.contains(&artifact.sha256)
            && artifact.bytes > 0
            && !artifact.license.is_empty()
            && artifact.source_url.starts_with("https://")
            && artifact.upstream_reference_url.starts_with("https://")
    }));
}

#[test]
fn cache_verification_rejects_a_locally_modified_file() {
    let directory = temporary_directory("modified-model");
    let expected = file("model.onnx", b"right");
    write_valid_files(&directory, &[("model.onnx", b"right")]);
    fs::write(directory.join("model.onnx"), b"wrong").unwrap();

    let error = validate_model_files(&directory, &[expected], &AtomicBool::new(false)).unwrap_err();

    assert!(error.contains("SHA-256"));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cache_verification_rejects_a_truncated_file() {
    let directory = temporary_directory("truncated-model");
    let expected = file("model.onnx", b"complete");
    write_valid_files(&directory, &[("model.onnx", b"comp")]);

    let error = validate_model_files(&directory, &[expected], &AtomicBool::new(false)).unwrap_err();

    assert!(error.contains("byte count"));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cache_verification_rejects_correct_names_with_wrong_content() {
    let directory = temporary_directory("wrong-model");
    let expected = file("model.onnx", b"aaaa");
    write_valid_files(&directory, &[("model.onnx", b"bbbb")]);

    let error = validate_model_files(&directory, &[expected], &AtomicBool::new(false)).unwrap_err();

    assert!(error.contains("SHA-256"));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cache_verification_rejects_a_wrong_declared_byte_count() {
    let directory = temporary_directory("wrong-size-manifest");
    let mut expected = file("model.onnx", b"model");
    expected.bytes += 1;
    write_valid_files(&directory, &[("model.onnx", b"model")]);

    let error = validate_model_files(&directory, &[expected], &AtomicBool::new(false)).unwrap_err();

    assert!(error.contains("byte count"));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cache_verification_rejects_a_wrong_declared_hash() {
    let directory = temporary_directory("wrong-hash-manifest");
    let mut expected = file("model.onnx", b"model");
    expected.sha256 = "0".repeat(64);
    write_valid_files(&directory, &[("model.onnx", b"model")]);

    let error = validate_model_files(&directory, &[expected], &AtomicBool::new(false)).unwrap_err();

    assert!(error.contains("SHA-256"));
    fs::remove_dir_all(directory).unwrap();
}

struct InterruptedReader {
    delivered: bool,
}

impl Read for InterruptedReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.delivered {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "test interruption",
            ));
        }
        self.delivered = true;
        output[..4].copy_from_slice(b"part");
        Ok(4)
    }
}

#[test]
fn interrupted_download_removes_the_partial_file() {
    let directory = temporary_directory("interrupted-download");
    fs::create_dir_all(&directory).unwrap();
    let partial = directory.join("model.part");
    let result = write_verified_download(
        "test model",
        InterruptedReader { delivered: false },
        &partial,
        8,
        &digest_hex(&Sha256::digest(b"complete")),
        &AtomicBool::new(false),
        |_| {},
    );

    assert!(result.unwrap_err().contains("could not read"));
    assert!(!partial.exists());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cancelled_download_removes_the_partial_file() {
    let directory = temporary_directory("cancelled-download");
    fs::create_dir_all(&directory).unwrap();
    let partial = directory.join("model.part");
    let cancelled = AtomicBool::new(true);

    let error = write_verified_download(
        "test model",
        Cursor::new(b"complete"),
        &partial,
        8,
        &digest_hex(&Sha256::digest(b"complete")),
        &cancelled,
        |_| {},
    )
    .unwrap_err();

    assert_eq!(error, "model setup cancelled");
    assert!(!partial.exists());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn extracted_files_are_verified_before_cache_promotion() {
    let parent = temporary_directory("archive-verification");
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let transaction = create_install_transaction(&parent).unwrap();
    let archive = write_test_archive(
        &transaction,
        &[("model.int8.onnx", b"wrong"), ("tokens.txt", b"tokens")],
    );
    let vad = transaction.join("vad.part");
    fs::write(&vad, b"vad").unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"right"),
        artifact_file(ASR_ARTIFACT, "tokens.txt", b"tokens"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"vad"),
    ]);
    let mut progress = |_| {};

    let error = install_archive(
        &archive,
        &vad,
        &destination,
        &manifest,
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut progress,
    )
    .unwrap_err();

    assert!(error.contains("SHA-256"));
    assert!(!destination.exists());
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn verified_extracted_files_are_promoted_together() {
    let parent = temporary_directory("archive-promotion");
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let transaction = create_install_transaction(&parent).unwrap();
    let archive = write_test_archive(
        &transaction,
        &[
            ("model.int8.onnx", b"model"),
            ("tokens.txt", b"tokens"),
            ("test_wavs/0.wav", b"long sample"),
            ("test_wavs/1.wav", b"short sample"),
        ],
    );
    let vad = transaction.join("vad.part");
    fs::write(&vad, b"vad").unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"model"),
        artifact_file(ASR_ARTIFACT, "tokens.txt", b"tokens"),
        artifact_file(ASR_ARTIFACT, "test_wavs/0.wav", b"long sample"),
        artifact_file(ASR_ARTIFACT, "test_wavs/1.wav", b"short sample"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"vad"),
    ]);
    let mut progress = |_| {};

    install_archive(
        &archive,
        &vad,
        &destination,
        &manifest,
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut progress,
    )
    .unwrap();

    validate_model_files(&destination, &manifest.files, &AtomicBool::new(false)).unwrap();
    assert!(destination.join(".koett-model-verification.json").is_file());
    assert!(!transaction.join(DEFAULT_MODEL_ID).exists());
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn invalid_vad_never_creates_a_live_model_directory() {
    let parent = temporary_directory("vad-verification");
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let transaction = create_install_transaction(&parent).unwrap();
    let archive = write_test_archive(
        &transaction,
        &[("model.int8.onnx", b"model"), ("tokens.txt", b"tokens")],
    );
    let vad = transaction.join("vad.part");
    fs::write(&vad, b"wrong").unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"model"),
        artifact_file(ASR_ARTIFACT, "tokens.txt", b"tokens"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"right"),
    ]);
    let mut progress = |_| {};

    let error = install_archive(
        &archive,
        &vad,
        &destination,
        &manifest,
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut progress,
    )
    .unwrap_err();

    assert!(error.contains("complete model transaction"));
    assert!(!destination.exists());
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn a_valid_concurrent_winner_is_kept() {
    let parent = temporary_directory("concurrent-winner");
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let transaction = create_install_transaction(&parent).unwrap();
    let files = [
        ("model.int8.onnx", b"model".as_slice()),
        ("tokens.txt", b"tokens".as_slice()),
        (VAD_FILE, b"vad".as_slice()),
    ];
    write_valid_files(&destination, &files);
    let archive = write_test_archive(&transaction, &files[..2]);
    let vad = transaction.join("vad.part");
    fs::write(&vad, b"vad").unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"model"),
        artifact_file(ASR_ARTIFACT, "tokens.txt", b"tokens"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"vad"),
    ]);
    let mut progress = |_| {};

    install_archive(
        &archive,
        &vad,
        &destination,
        &manifest,
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut progress,
    )
    .unwrap();

    validate_model_files(&destination, &manifest.files, &AtomicBool::new(false)).unwrap();
    assert!(transaction.join(DEFAULT_MODEL_ID).exists());
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn concurrent_installs_use_different_transaction_directories() {
    let parent = temporary_directory("unique-transactions");
    fs::create_dir_all(&parent).unwrap();

    let first = create_install_transaction(&parent).unwrap();
    let second = create_install_transaction(&parent).unwrap();

    assert_ne!(first, second);
    assert!(first.is_dir());
    assert!(second.is_dir());
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn concurrent_complete_installs_accept_one_valid_winner() {
    let parent = temporary_directory("concurrent-installs");
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let first_transaction = create_install_transaction(&parent).unwrap();
    let second_transaction = create_install_transaction(&parent).unwrap();
    let model_files = [
        ("model.int8.onnx", b"model".as_slice()),
        ("tokens.txt", b"tokens".as_slice()),
    ];
    let first_archive = write_test_archive(&first_transaction, &model_files);
    let second_archive = write_test_archive(&second_transaction, &model_files);
    let first_vad = first_transaction.join("vad.part");
    let second_vad = second_transaction.join("vad.part");
    fs::write(&first_vad, b"vad").unwrap();
    fs::write(&second_vad, b"vad").unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"model"),
        artifact_file(ASR_ARTIFACT, "tokens.txt", b"tokens"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"vad"),
    ]);
    let cancelled = AtomicBool::new(false);

    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            install_archive(
                &first_archive,
                &first_vad,
                &destination,
                &manifest,
                &"a".repeat(64),
                &cancelled,
                &mut |_| {},
            )
        });
        let second = scope.spawn(|| {
            install_archive(
                &second_archive,
                &second_vad,
                &destination,
                &manifest,
                &"a".repeat(64),
                &cancelled,
                &mut |_| {},
            )
        });
        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();
    });

    validate_model_files(&destination, &manifest.files, &cancelled).unwrap();
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn corrupt_cache_is_quarantined_and_a_valid_cache_can_replace_it() {
    let directory = temporary_directory("recover-model");
    let expected = file("model.onnx", b"valid");
    write_valid_files(&directory, &[("model.onnx", b"wrong")]);
    assert!(
        validate_model_files(
            &directory,
            std::slice::from_ref(&expected),
            &AtomicBool::new(false)
        )
        .is_err()
    );

    let quarantine = quarantine_model_directory(&directory).unwrap();
    assert!(!directory.exists());
    assert_eq!(fs::read(quarantine.join("model.onnx")).unwrap(), b"wrong");

    write_valid_files(&directory, &[("model.onnx", b"valid")]);
    validate_model_files(&directory, &[expected], &AtomicBool::new(false)).unwrap();

    fs::remove_dir_all(directory).unwrap();
    fs::remove_dir_all(quarantine).unwrap();
}

#[test]
fn verification_stamp_rechecks_a_normally_modified_file() {
    let directory = temporary_directory("verification-stamp");
    let expected = file("model.onnx", b"right");
    write_valid_files(&directory, &[("model.onnx", b"right")]);
    validate_cached_model(
        &directory,
        std::slice::from_ref(&expected),
        &"a".repeat(64),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(directory.join(".koett-model-verification.json").is_file());
    validate_cached_model(
        &directory,
        std::slice::from_ref(&expected),
        &"a".repeat(64),
        &AtomicBool::new(false),
    )
    .unwrap();

    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(directory.join("model.onnx"), b"wrong").unwrap();
    let error = validate_cached_model(
        &directory,
        &[expected],
        &"a".repeat(64),
        &AtomicBool::new(false),
    )
    .unwrap_err();

    assert!(error.contains("SHA-256"));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
#[ignore = "requires KOETT_MODEL_DIR and measures the local model cache"]
fn cache_validation_latency_probe() {
    let directory = std::path::PathBuf::from(std::env::var_os("KOETT_MODEL_DIR").unwrap());
    let manifest = default_model_manifest().unwrap();
    let manifest_sha256 = digest_hex(&Sha256::digest(super::MODEL_MANIFEST_JSON.as_bytes()));
    let cancelled = AtomicBool::new(false);

    let full_started = std::time::Instant::now();
    let verified_files = validate_model_files(&directory, &manifest.files, &cancelled).unwrap();
    let full = full_started.elapsed();
    super::write_verification_stamp(&directory, &verified_files, &manifest_sha256).unwrap();
    let stamped_started = std::time::Instant::now();
    validate_cached_model(&directory, &manifest.files, &manifest_sha256, &cancelled).unwrap();
    let stamped = stamped_started.elapsed();

    eprintln!(
        "model_cache_full_verify_ms={:.3} model_cache_stamp_verify_ms={:.3}",
        full.as_secs_f64() * 1_000.0,
        stamped.as_secs_f64() * 1_000.0
    );
}

#[test]
fn verified_download_accepts_the_expected_bytes_and_hash() {
    let directory = temporary_directory("valid-download");
    fs::create_dir_all(&directory).unwrap();
    let partial = directory.join("model.part");
    let contents = b"complete";
    let mut progress = Vec::new();

    write_verified_download(
        "test model",
        Cursor::new(contents),
        &partial,
        contents.len() as u64,
        &digest_hex(&Sha256::digest(contents)),
        &AtomicBool::new(false),
        |received| progress.push(received),
    )
    .unwrap();

    assert_eq!(fs::read(&partial).unwrap(), contents);
    assert_eq!(progress.last(), Some(&(contents.len() as u64)));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn pinned_model_name_matches_the_archive_root() {
    assert_eq!(
        DEFAULT_MODEL_ID,
        "sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8"
    );
}

#[test]
fn cohere_catalog_pins_distinct_official_artifacts() {
    let compact = super::LocalModel::Compact.manifest().unwrap();
    let nano = super::LocalModel::CohereTranscribe2Nano.manifest().unwrap();
    let full = super::LocalModel::CohereTranscribe2.manifest().unwrap();
    assert_ne!(compact.model_id, nano.model_id);
    assert_ne!(nano.model_id, full.model_id);
    let nano_archive = super::manifest_artifact(&nano, ASR_ARTIFACT).unwrap();
    assert_eq!(nano_archive.bytes, 527_797_280);
    assert!(
        nano_archive
            .immutable_revision
            .contains(&nano_archive.sha256)
    );
    assert!(
        nano_archive
            .source_url
            .starts_with("https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/")
    );
    assert!(nano.files.iter().any(|file| file.path == "model.gguf"));
    assert!(nano.files.iter().any(|file| file.path == VAD_FILE));
    let full_archive = super::manifest_artifact(&full, ASR_ARTIFACT).unwrap();
    assert_eq!(full_archive.bytes, 2_352_361_856);
    assert!(
        full_archive
            .immutable_revision
            .contains(&full_archive.sha256)
    );
    assert_eq!(
        serde_json::from_str::<super::LocalModel>("\"parakeet_v2\"").unwrap(),
        super::LocalModel::CohereTranscribe2Nano
    );
    assert_eq!(super::LocalModel::default(), super::LocalModel::Compact);
}

#[test]
fn cohere_verification_rejects_incomplete_cache_without_loading() {
    let directory = temporary_directory("invalid-cohere");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("model.gguf"), b"invalid").unwrap();
    let manifest = super::LocalModel::CohereTranscribe2Nano.manifest().unwrap();
    assert!(validate_model_files(&directory, &manifest.files, &AtomicBool::new(false)).is_err());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn corrupt_cache_falls_through_and_cancellation_stops_recovery() {
    let directory = temporary_directory("cache-fallback");
    fs::create_dir_all(&directory).unwrap();
    let corrupt = directory.join("corrupt");
    let valid = directory.join("valid");
    fs::write(&corrupt, b"corrupt").unwrap();
    fs::write(&valid, b"valid").unwrap();
    let cancelled = AtomicBool::new(false);
    let mut attempts = 0;
    let recovered =
        super::restore_cached_release(vec![corrupt.clone(), valid], &cancelled, |mut file| {
            attempts += 1;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            if bytes == b"valid" {
                Ok(())
            } else {
                Err("invalid digest".into())
            }
        })
        .unwrap();
    assert!(recovered);
    assert_eq!(attempts, 2);
    assert!(
        !super::restore_cached_release(vec![corrupt.clone()], &cancelled, |_| Err(
            "invalid digest".into()
        ))
        .unwrap()
    );
    cancelled.store(true, std::sync::atomic::Ordering::Release);
    assert!(
        super::restore_cached_release(vec![corrupt], &cancelled, |_| panic!(
            "cancelled cache must not be read"
        ))
        .is_err()
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn v3_catalog_is_distinct_valid_and_serializable_without_changing_default() {
    for model in super::LocalModel::ALL {
        let manifest = model.manifest().unwrap();
        super::manifest::validate_manifest(&manifest).unwrap();
        assert_eq!(serde_json::to_value(model).unwrap(), model.id());
    }
    let v3 = super::LocalModel::ParakeetV3.manifest().unwrap();
    assert!(v3.model_id.ends_with("v3-int8"));
    assert_eq!(
        super::manifest_artifact(&v3, ASR_ARTIFACT).unwrap().bytes,
        487211443
    );
    assert!(super::LocalModel::ParakeetV3.label().contains("Swedish"));
    assert_eq!(super::LocalModel::default(), super::LocalModel::Compact);
    let directory = temporary_directory("invalid-v3");
    fs::create_dir_all(&directory).unwrap();
    assert!(super::validate_model_files(&directory, &v3.files, &AtomicBool::new(false)).is_err());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cache_destination_failure_preserves_error_without_trying_another_source() {
    let directory = temporary_directory("cache-destination-failure");
    fs::create_dir_all(&directory).unwrap();
    let cache = directory.join("cached");
    fs::write(&cache, b"cached model").unwrap();
    for operation in ["create", "write", "finish"] {
        let expected = format!("could not {operation} model.part: No space left on device");
        let mut attempts = 0;
        let error = super::restore_cached_release(
            vec![cache.clone(), cache.clone()],
            &AtomicBool::new(false),
            |_| {
                attempts += 1;
                Err(expected.clone())
            },
        )
        .unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(attempts, 1);
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn unpack_diagnostics_include_path_nested_os_error_and_persistent_log() {
    use std::fmt;
    #[derive(Debug)]
    struct Context(std::io::Error);
    impl fmt::Display for Context {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("archive entry failed")
        }
    }
    impl std::error::Error for Context {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }
    let error = std::io::Error::other(Context(std::io::Error::from_raw_os_error(5)));
    let parent = temporary_directory("model-diagnostics");
    fs::create_dir_all(&parent).unwrap();
    let path = parent.join("model.onnx");
    let message = super::unpack_failure(&path, &error);
    assert!(message.contains(&path.display().to_string()));
    assert!(message.contains("os error 5"));
    let reported = super::diagnose_model_result(
        Err(message),
        "compact",
        &parent.join("Model Install.log"),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(reported.contains("reopen Koett"));
    assert!(reported.contains("Model Install.log"));
    assert!(
        fs::read_to_string(parent.join("Model Install.log"))
            .unwrap()
            .contains("os error 5")
    );
    fs::remove_dir_all(parent).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn archive_install_supports_a_long_windows_profile_path() {
    let parent = temporary_directory("long-profile")
        .join("a".repeat(80))
        .join("b".repeat(80));
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let transaction = create_install_transaction(&parent).unwrap();
    let archive = write_test_archive(&transaction, &[("model.int8.onnx", b"model")]);
    let vad = transaction.join("vad.part");
    fs::write(&vad, b"vad").unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"model"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"vad"),
    ]);
    install_archive(
        &archive,
        &vad,
        &destination,
        &manifest,
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert!(destination.join("model.int8.onnx").is_file());
    fs::remove_dir_all(parent.parent().unwrap().parent().unwrap()).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn locked_model_file_reports_os_error_and_retry_succeeds() {
    use std::os::windows::fs::OpenOptionsExt;
    let parent = temporary_directory("locked-model");
    fs::create_dir_all(&parent).unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let transaction = create_install_transaction(&parent).unwrap();
    let archive = write_test_archive(&transaction, &[("model.int8.onnx", b"model")]);
    let vad = transaction.join("vad.part");
    fs::write(&vad, b"vad").unwrap();
    let folder = transaction.join(DEFAULT_MODEL_ID);
    fs::create_dir_all(&folder).unwrap();
    let locked = folder.join("model.int8.onnx");
    fs::write(&locked, b"partial").unwrap();
    let guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    let manifest = test_manifest(vec![
        artifact_file(ASR_ARTIFACT, "model.int8.onnx", b"model"),
        artifact_file(VAD_ARTIFACT, VAD_FILE, b"vad"),
    ]);
    let attempt = || {
        install_archive(
            &archive,
            &vad,
            &destination,
            &manifest,
            &"a".repeat(64),
            &AtomicBool::new(false),
            &mut |_| {},
        )
    };
    let error = attempt().unwrap_err();
    assert!(error.contains("model.int8.onnx"), "{error}");
    assert!(error.contains("os error 32"), "{error}");
    assert!(!destination.exists());
    drop(guard);
    attempt().unwrap();
    assert_eq!(
        fs::read(destination.join("model.int8.onnx")).unwrap(),
        b"model"
    );
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn archive_symlinks_are_rejected_without_promotion() {
    let parent = temporary_directory("archive-link");
    fs::create_dir_all(&parent).unwrap();
    let archive = parent.join("model.tar.bz2");
    let mut builder = tar::Builder::new(BzEncoder::new(
        File::create(&archive).unwrap(),
        Compression::fast(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    builder
        .append_link(&mut header, "model/link", "../../outside")
        .unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let error = install_archive(
        &archive,
        &parent.join("vad"),
        &destination,
        &test_manifest(vec![]),
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error.contains("unsupported entry type"));
    assert!(!destination.exists());
    fs::remove_dir_all(parent).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn windows_invalid_archive_filename_reports_entry_and_os_error() {
    let parent = temporary_directory("invalid-windows-name");
    fs::create_dir_all(&parent).unwrap();
    let transaction = create_install_transaction(&parent).unwrap();
    let archive = transaction.join("model.tar.bz2");
    let mut builder = tar::Builder::new(BzEncoder::new(
        File::create(&archive).unwrap(),
        Compression::fast(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o644);
    builder
        .append_data(
            &mut header,
            format!("{DEFAULT_MODEL_ID}/bad?.onnx"),
            b"x".as_slice(),
        )
        .unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    let destination = parent.join(DEFAULT_MODEL_ID);
    let error = install_archive(
        &archive,
        &parent.join("vad"),
        &destination,
        &test_manifest(vec![]),
        &"a".repeat(64),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error.contains("bad?.onnx"), "{error}");
    assert!(error.contains("os error 123"), "{error}");
    assert!(!destination.exists());
    fs::remove_dir_all(parent).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn cancel_and_quit_preserve_previous_model_failure_log() {
    let parent = temporary_directory("cancelled-diagnostics");
    fs::create_dir_all(&parent).unwrap();
    let log = parent.join("Model Install.log");
    fs::write(&log, "original OS32 diagnostic").unwrap();
    for reason in ["model setup cancelled", "quit during model setup"] {
        let error = super::diagnose_model_result(
            Err(reason.into()),
            "compact",
            &log,
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert_eq!(error, reason);
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            "original OS32 diagnostic"
        );
        assert!(super::failure_log(&error).is_none());
    }
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn model_log_write_failure_keeps_the_original_error_readable() {
    let parent = temporary_directory("log-unavailable");
    fs::create_dir_all(&parent).unwrap();
    let blocked = parent.join("blocked");
    fs::write(&blocked, b"not a directory").unwrap();
    let error = super::diagnose_model_result(
        Err("original OS5 failure".into()),
        "compact",
        &blocked.join("log"),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(error.contains("original OS5 failure"));
    assert!(error.contains("\nModel log unavailable: "));
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn fallback_diagnostics_append_without_wrapping_the_same_failure_twice() {
    let parent = temporary_directory("fallback-log");
    let log = parent.join("Model Install.log");
    let active = AtomicBool::new(false);
    let first =
        super::diagnose_model_result(Err("first OS32".into()), "v2", &log, &active).unwrap_err();
    let before = fs::read(&log).unwrap();
    assert_eq!(
        super::diagnose_model_result(Err(first.clone()), "v2", &log, &active).unwrap_err(),
        first
    );
    assert_eq!(fs::read(&log).unwrap(), before);
    super::diagnose_model_result(Err("fallback OS112".into()), "compact", &log, &active)
        .unwrap_err();
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("first OS32") && text.contains("fallback OS112"));
    fs::remove_dir_all(parent).unwrap();
}
