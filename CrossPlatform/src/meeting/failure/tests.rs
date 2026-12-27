use super::super::bundle::Bundle;
use super::super::bundle::records::{Job, JobError, Manifest};
use super::*;

#[test]
fn interrupt_causes_map_to_their_recovery_reasons() {
    assert_eq!(
        InterruptCause::Shutdown.recovery_reason(),
        RecoveryReason::Interrupted
    );
    assert_eq!(
        InterruptCause::IntentUncertain("sync failed".into()).recovery_reason(),
        RecoveryReason::Interrupted
    );
    assert_eq!(
        InterruptCause::CaptureFault("disk low".into()).recovery_reason(),
        RecoveryReason::CaptureFailed("disk low".into())
    );
}

fn failure(id: MeetingId) -> MeetingFailure {
    MeetingFailure {
        id,
        kept: Kept::Recording,
        reason: "Transcribing stopped unexpectedly.",
    }
}

fn processing(id: MeetingId) -> MeetingView {
    MeetingView::Processing {
        info: SessionInfo {
            id,
            started_at_ms: 0,
        },
        done: 0.0,
    }
}

#[test]
fn a_failure_stays_until_it_is_closed_or_a_retry_succeeds() {
    use FailureEvent::{Closed, Failed, Viewed};
    let id = MeetingId::new();
    let failed = || FailureState::None.next(Failed(failure(id)));
    let retrying = || failed().next(Viewed(&processing(id)));
    assert_eq!(failed(), FailureState::Failed(failure(id)));
    assert_eq!(failed().next(Viewed(&MeetingView::Idle)), failed());
    assert_eq!(
        failed().next(Viewed(&processing(MeetingId::new()))),
        failed(),
        "another meeting's transcript leaves it alone"
    );
    assert_eq!(retrying(), FailureState::Retrying(failure(id)));
    assert_eq!(
        retrying().next(Viewed(&MeetingView::Idle)),
        FailureState::None,
        "a retry that ends without failing again worked"
    );
    let again = retrying().next(Failed(failure(id)));
    assert_eq!(again.next(Viewed(&MeetingView::Idle)), failed());
    assert_eq!(failed().next(Closed), FailureState::None);
    assert_eq!(retrying().next(Closed), FailureState::None);
    assert_eq!(
        FailureState::None.next(Viewed(&processing(id))),
        FailureState::None
    );
}

/// A bundle that holds `you.journal`, sealed at `sealed` bytes if any.
fn bundle(root: &Path, bytes: usize, sealed: Option<u64>) -> Bundle {
    let manifest = Manifest {
        info: SessionInfo {
            id: MeetingId::new(),
            started_at_ms: 0,
        },
        mic: None,
        backend_pref: Backend::Parakeet,
        keep_audio: false,
        export_dir: None,
    };
    let bundle = Bundle::create(root, manifest).unwrap();
    std::fs::write(
        journal_path(bundle.directory(), Channel::You),
        vec![0; bytes],
    )
    .unwrap();
    if let Some(valid_bytes) = sealed {
        let you = TrackSeal {
            valid_bytes,
            captured_until: Offset(16_000),
        };
        let seal = Seal {
            cutoff: Offset(16_000),
            tracks: Tracks {
                you,
                other: TrackSeal::default(),
            },
            mark_issues: vec![],
            dictation_spans: vec![],
        };
        bundle.write_seal(&seal).unwrap();
    }
    bundle
}

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("koett-failure-{}", MeetingId::new())))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_recording_is_safe_only_at_its_sealed_size() {
    let root = Root::new();
    for (bytes, sealed, expected) in [
        (100, Some(100), Kept::Recording),
        (99, Some(100), Kept::Nothing),
        (100, None, Kept::Nothing),
    ] {
        let bundle = bundle(&root.0, bytes, sealed);
        assert_eq!(
            kept(bundle.directory(), &bundle.read_state()),
            expected,
            "{bytes} {sealed:?}"
        );
    }
    let halves = bundle(&root.0, 100, None);
    let track = |valid_bytes| TrackSeal {
        valid_bytes,
        captured_until: Offset(1),
    };
    let seal = Seal {
        cutoff: Offset(1),
        tracks: Tracks {
            you: track(100),
            other: track(100),
        },
        mark_issues: vec![],
        dictation_spans: vec![],
    };
    assert_eq!(sealed(halves.directory(), &seal), Kept::Part);
}

#[test]
fn a_failed_job_comes_back_after_a_restart_and_a_held_meeting_does_not() {
    let root = Root::new();
    let bundle = bundle(&root.0, 100, Some(100));
    let look = || on_disk(&root.0, &bundle.read_state());
    bundle
        .write_intent(&super::super::bundle::records::Intent {
            cutoff: Offset(16_000),
            goal: CloseGoal::Hold,
        })
        .unwrap();
    assert_eq!(look(), None, "kept without a transcript on purpose");
    bundle
        .write_job(&Job {
            attempts: 1,
            last_error: JobError::Decode("/home/x/model.onnx: os error 5".into()),
        })
        .unwrap();
    let failure = look().unwrap();
    assert_eq!(failure.kept, Kept::Recording);
    assert_eq!(failure.reason, "Koett couldn't open the speech model.");
}

#[test]
fn reasons_are_plain_words() {
    for (issue, words) in [
        (
            "could not write /a/b: No space left on device (os error 28)",
            "Your computer's disk is full.",
        ),
        (
            "could not download the Koett speech model: io: dns",
            "Koett couldn't download the speech model. Check your internet connection.",
        ),
        (
            "Traceback: /usr/lib/x.py E1",
            "Transcribing stopped unexpectedly.",
        ),
    ] {
        assert_eq!(plain(&RecoveryReason::DecodeFailed(issue.into())), words);
    }
}

#[test]
fn an_interrupted_recording_is_a_failure_and_quitting_is_not() {
    let id = MeetingId::new();
    let closed = |cause| {
        closed(
            id,
            &CloseGoal::Interrupted(cause),
            Ok(SealedBundle::Fixture),
        )
    };
    assert_eq!(closed(InterruptCause::Shutdown), None);
    assert!(matches!(
        closed(InterruptCause::CaptureFault("fault".into())),
        Some(Effect::Notify(MeetingUpdate::Failed(failure)))
            if failure.reason == "The recording stopped unexpectedly."
    ));
}
