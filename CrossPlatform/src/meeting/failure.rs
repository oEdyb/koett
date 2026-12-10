//! A meeting that did not end in a transcript, in words for its owner.
use std::path::{Path, PathBuf};

use super::bundle::records::{HistoryProjection, Seal};
use super::bundle::scan::{DiskState, scan_all};
use super::capture::journal::TrackReader;
use super::session::journal_path;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Transcript,
    Recording,
    Part,
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MeetingFailure {
    pub(crate) id: MeetingId,
    pub(crate) kept: Kept,
    pub(crate) reason: &'static str,
}

impl MeetingFailure {
    pub(crate) fn title(&self) -> &'static str {
        match self.kept {
            Kept::Transcript => "Your meeting transcript is saved",
            Kept::Recording => "Your meeting recording is safe",
            Kept::Part => "Part of your meeting recording is saved",
            Kept::Nothing => "No meeting audio was saved",
        }
    }
}

/// The failed meeting on screen, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum FailureState {
    #[default]
    None,
    Failed(MeetingFailure),
    Retrying(MeetingFailure),
}

pub(crate) enum FailureEvent<'a> {
    Failed(MeetingFailure),
    Viewed(&'a MeetingView),
    Closed,
}

impl FailureState {
    pub(crate) fn current(&self) -> Option<&MeetingFailure> {
        match self {
            Self::None => None,
            Self::Failed(failure) | Self::Retrying(failure) => Some(failure),
        }
    }

    /// A retry that fails again reports it before the view that ends it, so a
    /// view that ends one still retrying means it worked.
    pub(crate) fn next(self, event: FailureEvent) -> Self {
        match (self, event) {
            (_, FailureEvent::Closed) => Self::None,
            (_, FailureEvent::Failed(failure)) => Self::Failed(failure),
            (
                Self::Failed(failure) | Self::Retrying(failure),
                FailureEvent::Viewed(MeetingView::Processing { info, .. }),
            ) if failure.id == info.id => Self::Retrying(failure),
            (Self::Retrying(_), FailureEvent::Viewed(_)) => Self::None,
            (state, FailureEvent::Viewed(_)) => state,
        }
    }
}

/// What a finished job tells the desktop.
pub(super) fn outcome(
    id: MeetingId,
    result: Result<Published, (RecoverableBundle, RecoveryReason)>,
) -> Vec<Effect> {
    match result {
        Ok(published) => std::iter::once(MeetingUpdate::HistoryChanged)
            .chain(unsaved(id, published.projections).map(MeetingUpdate::Failed))
            .map(Effect::Notify)
            .collect(),
        Err((bundle, reason)) => vec![failed(id, &bundle, &reason)],
    }
}

/// What a closed meeting that is not transcribing tells the desktop.
pub(super) fn closed(
    id: MeetingId,
    goal: &CloseGoal,
    result: Result<SealedBundle, (RecoverableBundle, String)>,
) -> Option<Effect> {
    match (result, goal) {
        (Ok(_), CloseGoal::Finish | CloseGoal::Hold)
        | (_, CloseGoal::Interrupted(InterruptCause::Shutdown)) => None,
        (Ok(bundle), CloseGoal::Interrupted(cause)) => {
            Some(failed(id, &bundle.into(), &cause.recovery_reason()))
        }
        (Err((bundle, issue)), _) => {
            Some(failed(id, &bundle, &RecoveryReason::PublishFailed(issue)))
        }
    }
}

impl From<SealedBundle> for RecoverableBundle {
    fn from(sealed: SealedBundle) -> Self {
        match sealed {
            SealedBundle::Locked { bundle, .. } => Self::Locked(bundle),
            #[cfg(test)]
            SealedBundle::Fixture => Self::Fixture,
        }
    }
}

fn failed(id: MeetingId, bundle: &RecoverableBundle, reason: &RecoveryReason) -> Effect {
    let kept = match bundle {
        RecoverableBundle::Locked(bundle) => kept(bundle.directory(), &bundle.read_state()),
        #[cfg(test)]
        RecoverableBundle::Fixture => Kept::Nothing,
    };
    let reason = plain(reason);
    Effect::Notify(MeetingUpdate::Failed(MeetingFailure { id, kept, reason }))
}

fn unsaved(id: MeetingId, projections: Projections) -> Option<MeetingFailure> {
    projections.has_pending().then(|| MeetingFailure {
        id,
        kept: Kept::Transcript,
        reason: if projections.history == HistoryProjection::Pending {
            "Koett couldn't add it to History."
        } else {
            "Koett couldn't add it to your meeting notes folder."
        },
    })
}

/// The newest failed meeting on disk that its owner has not closed.
pub(super) fn unresolved(root: &Path) -> Option<MeetingFailure> {
    let closed = read_closed();
    scan_all(root)
        .ok()?
        .iter()
        .filter(|state| !closed.contains(&state.id().to_string()))
        .find_map(|state| on_disk(root, state))
}

fn on_disk(root: &Path, state: &DiskState) -> Option<MeetingFailure> {
    let id = state.id();
    match state {
        DiskState::Recoverable { reason, .. } if *reason != RecoveryReason::HeldByUser => {
            Some(MeetingFailure {
                id,
                kept: kept(&root.join(id.to_string()), state),
                reason: plain(reason),
            })
        }
        DiskState::Complete { projections, .. } => unsaved(id, *projections),
        _ => None,
    }
}

fn kept(directory: &Path, state: &DiskState) -> Kept {
    match state {
        DiskState::Complete { .. } => Kept::Transcript,
        DiskState::Recoverable {
            seal: Some(seal), ..
        } => sealed(directory, seal),
        DiskState::Recoverable { seal: None, .. }
            if [Channel::You, Channel::Other]
                .into_iter()
                .any(|track| heard(&journal_path(directory, track))) =>
        {
            Kept::Part
        }
        _ => Kept::Nothing,
    }
}

/// An unsealed track that caught audio; a journal alone can be empty.
fn heard(journal: &Path) -> bool {
    TrackReader::open(journal, Offset(u64::MAX))
        .and_then(TrackReader::seal)
        .is_ok_and(|track| track.captured_until > Offset(0))
}

/// Every track that caught audio must still be on disk at its sealed size.
fn sealed(directory: &Path, seal: &Seal) -> Kept {
    let captured: Vec<bool> = [
        (Channel::You, seal.tracks.you),
        (Channel::Other, seal.tracks.other),
    ]
    .into_iter()
    .filter(|(_, track)| track.captured_until > Offset(0))
    .map(|(channel, track)| {
        std::fs::metadata(journal_path(directory, channel))
            .is_ok_and(|file| file.is_file() && file.len() >= track.valid_bytes)
    })
    .collect();
    match captured.iter().filter(|present| **present).count() {
        0 => Kept::Nothing,
        present if present == captured.len() => Kept::Recording,
        _ => Kept::Part,
    }
}

/// Why, without the paths, file names and codes an error carries.
fn plain(reason: &RecoveryReason) -> &'static str {
    let (issue, otherwise) = match reason {
        RecoveryReason::CaptureFailed(issue) => (issue, "The recording stopped unexpectedly."),
        RecoveryReason::DecodeFailed(issue) => (issue, "Transcribing stopped unexpectedly."),
        RecoveryReason::PublishFailed(issue) => (issue, "Koett couldn't finish saving."),
        RecoveryReason::Interrupted | RecoveryReason::HeldByUser | RecoveryReason::FallbackUsed => {
            return "Koett stopped before it finished.";
        }
    };
    let issue = issue.to_lowercase();
    [
        ("no space left", "Your computer's disk is full."),
        ("low disk space", "Your computer's disk is full."),
        (
            "could not download",
            "Koett couldn't download the speech model. Check your internet connection.",
        ),
        (
            "download",
            "Koett couldn't download the speech model. Try again.",
        ),
        ("model", "Koett couldn't open the speech model."),
        (
            "audio sources are unavailable",
            "The microphone and system audio stopped arriving.",
        ),
        (
            "no longer retained",
            "Koett no longer has the meeting's audio.",
        ),
    ]
    .into_iter()
    .find_map(|(marker, words)| issue.contains(marker).then_some(words))
    .unwrap_or(otherwise)
}

fn closed_file() -> Option<PathBuf> {
    let settings = crate::paths::settings_file().ok()?;
    Some(settings.with_file_name("closed-meeting-failures.json"))
}

fn read_closed() -> Vec<String> {
    closed_file()
        .and_then(|path| serde_json::from_slice(&std::fs::read(path).ok()?).ok())
        .unwrap_or_default()
}

pub(crate) fn is_closed(id: MeetingId) -> bool {
    read_closed().contains(&id.to_string())
}

/// Closing hides a failure until a retry of that meeting begins.
pub(crate) fn set_closed(id: MeetingId, closed: bool) {
    let mut ids = read_closed();
    let name = id.to_string();
    if ids.contains(&name) == closed {
        return;
    }
    ids.retain(|known| *known != name);
    if closed {
        ids.push(name);
    }
    let saved = (|| -> Result<(), Box<dyn std::error::Error>> {
        let path = closed_file().ok_or("no settings folder")?;
        path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        Ok(std::fs::write(path, serde_json::to_vec(&ids)?)?)
    })();
    if let Err(error) = saved {
        eprintln!("Could not remember the closed meeting: {error}");
    }
}

#[cfg(test)]
mod tests;
