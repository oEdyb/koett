//! A burst of successful pastes should restore the copy from before the burst.
//! A manual copy, failed paste or partial drawing ends that chain.
use std::io::{Read, Write};
use std::process::Child;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct ClipboardRestore<S> {
    generation: u64,
    pending: Option<Pending<S>>,
}

struct Pending<S> {
    original: S,
    written: Option<u32>,
}

#[derive(Debug, PartialEq)]
enum Decision<S> {
    Superseded,
    ChangedExternally,
    NothingToRestore,
    Restore(S),
}

pub(super) const CLIPBOARD_CHANGED: &str = "Clipboard changed; the newer copy was preserved";

pub(super) fn should_recover(error: Option<&str>) -> bool {
    error.is_some_and(|message| message != CLIPBOARD_CHANGED)
}

// Keep the sequence even when capture fails, times out or finds protected data.
pub(super) struct PreparedSnapshot<S> {
    before: u32,
    pub(super) snapshot: Option<S>,
}

impl<S> ClipboardRestore<S> {
    fn prepare(
        &mut self,
        before: u32,
        capture: impl FnOnce() -> Option<(u32, Option<S>)>,
    ) -> PreparedSnapshot<S> {
        let pending = self.pending.take();
        if before == 0 {
            return PreparedSnapshot {
                before,
                snapshot: None,
            };
        }
        if let Some(old) = pending.filter(|old| old.written == Some(before)) {
            return PreparedSnapshot {
                before,
                snapshot: Some(old.original),
            };
        }
        match capture() {
            Some((after, snapshot)) if after != 0 => PreparedSnapshot {
                before: after,
                snapshot,
            },
            _ => PreparedSnapshot {
                before,
                snapshot: None,
            },
        }
    }

    fn register_captured(
        &mut self,
        current: u32,
        prepared: PreparedSnapshot<S>,
    ) -> Result<u64, String> {
        if prepared.before != 0 && current != prepared.before {
            return Err(CLIPBOARD_CHANGED.into());
        }
        self.generation = self.generation.wrapping_add(1);
        self.pending = prepared.snapshot.map(|original| Pending {
            original,
            written: None,
        });
        Ok(self.generation)
    }

    #[cfg(test)]
    fn register(&mut self, before: u32, capture: impl FnOnce() -> Option<S>) -> u64 {
        let prepared = self.prepare(before, || Some((before, capture())));
        self.register_captured(before, prepared).unwrap()
    }

    /// Keep the snapshot only for a successful paste. For drawings this is the
    /// sequence after the target rendered the final text, not the initial image.
    fn keep(&mut self, generation: u64, written: u32) -> bool {
        if generation != self.generation {
            return false;
        }
        if written == 0 {
            self.clear_pending();
            return false;
        }
        let Some(pending) = &mut self.pending else {
            return false;
        };
        pending.written = Some(written);
        true
    }

    fn clear_pending(&mut self) {
        self.pending = None;
    }

    fn decide_restore(&mut self, generation: u64, current: u32) -> Decision<S> {
        if generation != self.generation {
            return Decision::Superseded;
        }
        match self.pending.take() {
            None | Some(Pending { written: None, .. }) => Decision::NothingToRestore,
            Some(pending) if pending.written != Some(current) => Decision::ChangedExternally,
            Some(pending) => Decision::Restore(pending.original),
        }
    }
}

pub(super) const MAX_BYTES: usize = 32 * 1024 * 1024;
type Snapshot = Vec<(u32, Vec<u8>)>;
type CapturedSnapshot = (u32, Option<Snapshot>);
const MAGIC: &[u8; 4] = b"KCS2";
const MAX_FORMATS: usize = u16::MAX as usize;
const MAX_STREAM: usize = MAGIC.len() + 8 + MAX_FORMATS * 8 + MAX_BYTES;

fn encode_snapshot(
    sequence: u32,
    formats: Option<&Snapshot>,
    mut out: impl Write,
) -> std::io::Result<()> {
    out.write_all(MAGIC)?;
    out.write_all(&sequence.to_le_bytes())?;
    let formats = formats.map_or(&[][..], Vec::as_slice);
    out.write_all(&(formats.len() as u32).to_le_bytes())?;
    for (id, data) in formats {
        out.write_all(&id.to_le_bytes())?;
        out.write_all(&(data.len() as u32).to_le_bytes())?;
        out.write_all(data)?;
    }
    out.flush()
}

fn decode_snapshot(mut bytes: &[u8]) -> Option<CapturedSnapshot> {
    fn word(bytes: &mut &[u8]) -> Option<u32> {
        Some(u32::from_le_bytes(bytes.split_off(..4)?.try_into().ok()?))
    }
    bytes = bytes.strip_prefix(MAGIC)?;
    let sequence = word(&mut bytes)?;
    if sequence == 0 {
        return None;
    }
    let count = word(&mut bytes)? as usize;
    if count == 0 {
        return bytes.is_empty().then_some((sequence, None));
    }
    if count > MAX_FORMATS || bytes.len() < count * 9 {
        return None;
    }
    let mut remaining = MAX_BYTES;
    let mut seen = std::collections::HashSet::new();
    let mut formats = Vec::with_capacity(count);
    for _ in 0..count {
        let id = word(&mut bytes)?;
        let len = word(&mut bytes)? as usize;
        if !(1..=MAX_FORMATS as u32).contains(&id) || !seen.insert(id) || len == 0 {
            return None;
        }
        remaining = remaining.checked_sub(len)?;
        formats.push((id, bytes.split_off(..len)?.to_vec()));
    }
    bytes.is_empty().then_some((sequence, Some(formats)))
}

fn needs_helper(owner_pid: Option<u32>, own_pid: u32) -> bool {
    owner_pid.is_some_and(|pid| pid != own_pid)
}

// The reader owns only the pipe. Keep the process handle here so a blocked
// GetClipboardData cannot outlive the timeout with the clipboard open.
fn read_helper(child: &mut Child, deadline: Instant) -> Option<CapturedSnapshot> {
    let result = (|| {
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                let mut bytes = Vec::new();
                let snapshot = match stdout.take(MAX_STREAM as u64 + 1).read_to_end(&mut bytes) {
                    Ok(size) if size <= MAX_STREAM => decode_snapshot(&bytes),
                    _ => None,
                };
                let _ = tx.send(snapshot);
            })
            .ok()?;
        let snapshot = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()??;
        // EOF can precede process exit. Never wait indefinitely after a closed pipe.
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait().ok()? {
                return status.success().then_some(snapshot);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[derive(Debug, PartialEq)]
pub(super) enum TextDecision {
    Wait,
    Schedule,
    KeepTranscript,
    ChangedExternally,
}

const TEXT_TIMEOUT: Duration = Duration::from_millis(1500);

pub(super) fn confirmed_text_read(
    posted_at: Instant,
    target_read: Option<Instant>,
) -> Option<Instant> {
    target_read.filter(|at| *at >= posted_at && *at < posted_at + TEXT_TIMEOUT)
}

pub(super) fn text_decision(
    posted_at: Instant,
    target_read: Option<Instant>,
    now: Instant,
    current: bool,
) -> TextDecision {
    if !current {
        TextDecision::ChangedExternally
    } else if confirmed_text_read(posted_at, target_read).is_some_and(|at| at <= now) {
        TextDecision::Schedule
    } else if now >= posted_at + TEXT_TIMEOUT {
        TextDecision::KeepTranscript
    } else {
        TextDecision::Wait
    }
}

fn is_protected_format_name(name: &str) -> bool {
    [
        "ExcludeClipboardContentFromMonitorProcessing",
        "CanIncludeInClipboardHistory",
        "CanUploadToCloudClipboard",
        "Clipboard Viewer Ignore",
        "org.nspasteboard.ConcealedType",
    ]
    .iter()
    .any(|marker| name.eq_ignore_ascii_case(marker))
}

fn is_copyable_registered_format(name: &str) -> bool {
    !is_protected_format_name(name)
        && ![
            "Koett.DrawingOffer",
            "Ole Private Data",
            "DataObject",
            "FileContents",
            "FileGroupDescriptor",
            "FileGroupDescriptorW",
            "Embed Source",
            "Embedded Object",
            "Link Source",
        ]
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(skip))
}

fn snapshot_formats(ids: Vec<u32>, name_for: impl Fn(u32) -> Option<String>) -> Option<Vec<u32>> {
    let mut eligible = Vec::new();
    for id in ids {
        if id >= 0xc000 {
            let name = name_for(id)?;
            if !is_copyable_registered_format(&name) {
                if is_protected_format_name(&name) {
                    return None;
                }
                continue;
            }
        }
        eligible.push(id);
    }
    Some(eligible)
}

#[cfg(target_os = "windows")]
pub(super) use native::Restorer;
#[cfg(target_os = "windows")]
pub use native::{helper, helper_requested};

#[cfg(target_os = "windows")]
mod native {
    use super::{
        CapturedSnapshot, ClipboardRestore, Decision, MAX_BYTES, PreparedSnapshot, Snapshot,
        encode_snapshot, needs_helper, read_helper, snapshot_formats,
    };
    use crate::windows::clipboard::{Memory, Offer, Open};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use windows::Win32::{
        Foundation::{ERROR_SUCCESS, GetLastError, HGLOBAL, SetLastError},
        System::{
            DataExchange::{
                EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
                GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
            },
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                CF_DIB, CF_DIBV5, CF_DIF, CF_HDROP, CF_LOCALE, CF_OEMTEXT, CF_PENDATA, CF_RIFF,
                CF_SYLK, CF_TEXT, CF_TIFF, CF_UNICODETEXT, CF_WAVE,
            },
            Threading::CREATE_NO_WINDOW,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };

    const SNAPSHOT_TIMEOUT: Duration = Duration::from_millis(500);
    const HELPER: &str = "--koett-clipboard-snapshot";

    pub fn helper_requested() -> bool {
        std::env::args().nth(1).as_deref() == Some(HELPER)
    }

    pub fn helper() -> Result<(), String> {
        let before = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|value| *value != 0)
            .ok_or("Missing clipboard sequence")?;
        let open = open_snapshot(before).ok_or("Clipboard unavailable or changed")?;
        let (after, formats) = snapshot(open, Instant::now() + SNAPSHOT_TIMEOUT)
            .ok_or("Clipboard snapshot unavailable")?;
        // snapshot's Open guard has closed the clipboard before any pipe I/O.
        encode_snapshot(after, formats.as_ref(), std::io::stdout().lock())
            .map_err(|error| error.to_string())
    }

    fn capture(before: u32) -> Option<CapturedSnapshot> {
        let deadline = Instant::now() + SNAPSHOT_TIMEOUT;
        // Check the owner under the same lock as any in-process reads, so a
        // new delayed owner cannot take over between the check and the read.
        let open = open_snapshot(before)?;
        let owner_pid = unsafe { GetClipboardOwner() }.ok().map(|owner| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
            pid
        });
        if !needs_helper(owner_pid, std::process::id()) {
            return snapshot(open, deadline);
        }
        drop(open);
        let mut child = Command::new(std::env::current_exe().ok()?)
            .arg(HELPER)
            .arg(before.to_string())
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        read_helper(&mut child, deadline).filter(|(_, formats)| {
            formats
                .as_ref()
                .is_none_or(|list| list.iter().all(|(id, _)| can_copy(*id)))
        })
    }

    #[derive(Default)]
    pub(crate) struct Restorer {
        state: ClipboardRestore<Snapshot>,
        scheduled: Option<(Instant, Offer)>,
    }

    impl Restorer {
        pub(crate) fn prepare_snapshot(&mut self) -> PreparedSnapshot<Snapshot> {
            self.scheduled = None;
            let before = unsafe { GetClipboardSequenceNumber() };
            self.state.prepare(before, || capture(before))
        }

        pub(crate) fn begin(
            &mut self,
            _open: &Open,
            prepared: PreparedSnapshot<Snapshot>,
        ) -> Result<u64, String> {
            self.state
                .register_captured(unsafe { GetClipboardSequenceNumber() }, prepared)
        }

        pub(crate) fn cancel(&mut self) {
            self.state.clear_pending();
            self.scheduled = None;
        }

        pub(crate) fn cancel_if_current(&mut self, offer: Offer) {
            if offer.generation == Some(self.state.generation) {
                self.cancel();
            }
        }

        pub(crate) fn schedule(&mut self, offer: Offer, due: Instant) -> bool {
            if let Some(generation) = offer.generation
                && self.state.keep(generation, offer.sequence)
            {
                self.scheduled = Some((due, offer));
                return true;
            }
            false
        }

        /// Called from the existing window timer. A busy clipboard gets another
        /// chance on the next tick, without waiting on the UI thread.
        pub(crate) fn poll(&mut self, now: Instant) {
            let Some((due, offer)) = self.scheduled else {
                return;
            };
            if now < due {
                return;
            }
            if unsafe { OpenClipboard(Some(offer.owner)) }.is_err() {
                if now.duration_since(due) >= Duration::from_secs(1) {
                    self.cancel();
                }
                return;
            }
            let _open = Open;
            self.scheduled = None;
            let Some(generation) = offer.generation else {
                return;
            };
            let current = unsafe { GetClipboardSequenceNumber() };
            if let Decision::Restore(formats) = self.state.decide_restore(generation, current)
                && offer.current()
            {
                let Ok(prepared) = formats
                    .into_iter()
                    .map(|(id, bytes)| Memory::new(&bytes).map(|memory| (id, memory)))
                    .collect::<Result<Vec<_>, _>>()
                else {
                    return;
                };
                if unsafe { EmptyClipboard() }.is_err() {
                    return;
                }
                for (id, memory) in prepared {
                    if let Err(error) = memory.give(id) {
                        eprintln!("Koett: could not restore clipboard format {id}: {error}");
                    }
                }
            }
        }
    }

    // Only HGLOBAL formats can be copied byte for byte. Never treat GDI handles,
    // owner-display data, private handles or OLE marshaling data as raw memory.
    fn can_copy(id: u32) -> bool {
        id >= 0xc000
            || [
                CF_TEXT,
                CF_OEMTEXT,
                CF_UNICODETEXT,
                CF_LOCALE,
                CF_DIB,
                CF_DIBV5,
                CF_HDROP,
                CF_TIFF,
                CF_RIFF,
                CF_WAVE,
                CF_PENDATA,
                CF_SYLK,
                CF_DIF,
            ]
            .iter()
            .any(|format| u32::from(format.0) == id)
    }

    fn format_name(id: u32) -> Option<String> {
        let mut name = [0; 256];
        let len = unsafe { GetClipboardFormatNameW(id, &mut name) };
        (len > 0).then(|| String::from_utf16_lossy(&name[..len as usize]))
    }

    fn open_snapshot(before: u32) -> Option<Open> {
        unsafe { OpenClipboard(None) }.ok()?;
        let open = Open;
        (unsafe { GetClipboardSequenceNumber() } == before).then_some(open)
    }

    fn snapshot(_open: Open, deadline: Instant) -> Option<CapturedSnapshot> {
        let mut ids = Vec::new();
        let mut id = 0;
        loop {
            if Instant::now() >= deadline {
                return None;
            }
            unsafe { SetLastError(ERROR_SUCCESS) };
            id = unsafe { EnumClipboardFormats(id) };
            if id == 0 {
                if unsafe { GetLastError() } != ERROR_SUCCESS {
                    return None;
                }
                break;
            }
            if can_copy(id) {
                ids.push(id);
            }
        }

        let Some(eligible) = snapshot_formats(ids, |id| {
            if Instant::now() >= deadline {
                return None;
            }
            format_name(id)
        }) else {
            let after = unsafe { GetClipboardSequenceNumber() };
            return (after != 0 && Instant::now() < deadline).then_some((after, None));
        };

        let mut formats = Vec::new();
        let mut remaining = MAX_BYTES;
        let mut has_content = false;
        for id in eligible {
            if remaining == 0 {
                break;
            }
            if Instant::now() >= deadline {
                return None;
            }
            // Holding OpenClipboard blocks other apps from replacing the clipboard;
            // a sequence increment here comes from delayed rendering of this format.
            let handle = unsafe { GetClipboardData(id) };
            if Instant::now() >= deadline {
                return None;
            }
            let Ok(handle) = handle else {
                continue;
            };
            let global = HGLOBAL(handle.0);
            let size = unsafe { GlobalSize(global) };
            if size == 0 || size > remaining {
                continue;
            }
            let ptr = unsafe { GlobalLock(global) }.cast::<u8>();
            if ptr.is_null() {
                continue;
            }
            let data = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
            let _ = unsafe { GlobalUnlock(global) };
            remaining -= size;
            formats.push((id, data));
            has_content |= id != u32::from(CF_LOCALE.0);
        }
        // Sample the final sequence while still holding OpenClipboard so delayed
        // rendering increments are accepted without weakening newer-copy checks.
        let after = unsafe { GetClipboardSequenceNumber() };
        (after != 0 && Instant::now() < deadline).then_some((after, has_content.then_some(formats)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, *};

    #[test]
    fn only_a_foreign_or_unidentified_owner_requires_a_helper() {
        assert!(!needs_helper(None, 42));
        assert!(!needs_helper(Some(42), 42));
        assert!(needs_helper(Some(41), 42));
        assert!(needs_helper(Some(0), 42));
    }

    #[test]
    fn helper_frames_preserve_binary_formats_and_reject_every_truncation() {
        let formats = vec![(13, vec![65, 0, 0, 0]), (0xc001, vec![255, 0, 128])];
        let mut bytes = Vec::new();
        encode_snapshot(42, Some(&formats), &mut bytes).unwrap();
        assert_eq!(
            &bytes[..20],
            b"KCS2\x2a\0\0\0\x02\0\0\0\x0d\0\0\0\x04\0\0\0"
        );
        assert_eq!(decode_snapshot(&bytes), Some((42, Some(formats))));
        for end in 0..bytes.len() {
            assert_eq!(decode_snapshot(&bytes[..end]), None);
        }
        bytes.push(0);
        assert_eq!(decode_snapshot(&bytes), None);
        bytes.pop();
        bytes[0] ^= 1;
        assert_eq!(decode_snapshot(&bytes), None);

        let mut empty = Vec::new();
        encode_snapshot(77, None, &mut empty).unwrap();
        assert_eq!(decode_snapshot(&empty), Some((77, None)));
    }

    #[test]
    fn invalid_counts_ids_lengths_and_aggregate_size_are_rejected() {
        let mut bytes = Vec::new();
        encode_snapshot(
            19,
            Some(&vec![(13, vec![1]), (0xc001, vec![2])]),
            &mut bytes,
        )
        .unwrap();
        for (offset, value) in [
            (4, 0u32),
            (8, u32::MAX),
            (12, 0),
            (12, 0x10000),
            (16, 0),
            (16, u32::MAX),
            (21, 13),
        ] {
            let mut invalid = bytes.clone();
            invalid[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(decode_snapshot(&invalid), None);
        }
        bytes[25..29].copy_from_slice(&(MAX_BYTES as u32).to_le_bytes());
        bytes.resize(29 + MAX_BYTES, 0);
        assert!(bytes.len() <= MAX_STREAM);
        assert_eq!(decode_snapshot(&bytes), None);
    }

    #[test]
    fn delayed_rendering_sequence_bump_is_revalidated_against_final_helper_sequence() {
        let mut state = ClipboardRestore::default();
        // Delayed rendering bumped sequence 10 -> 12 under the helper's lock.
        let prepared = state.prepare(10, || Some((12, Some("rendered"))));
        let generation = state.register_captured(12, prepared).unwrap();
        assert!(state.keep(generation, 13));
        assert_eq!(state.decide_restore(generation, 13), Restore("rendered"));

        // A copy arriving AFTER the helper released the lock (12 -> 13) still aborts.
        let prepared = state.prepare(10, || Some((12, Some("rendered"))));
        assert_eq!(
            state.register_captured(13, prepared),
            Err(CLIPBOARD_CHANGED.into())
        );

        // Even an empty/skipped snapshot carries its final sequence forward.
        let prepared = state.prepare(20, || Some((21, None)));
        assert!(state.register_captured(21, prepared).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_and_reaps_the_helper_even_if_it_closed_stdout() {
        use std::process::{Command, Stdio};
        for script in ["read line", "exec 1>&-; read line"] {
            let mut child = Command::new("sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let start = Instant::now();
            assert_eq!(
                read_helper(&mut child, start + Duration::from_millis(50)),
                None
            );
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(!child.try_wait().unwrap().unwrap().success());
        }
    }

    #[cfg(unix)]
    #[test]
    fn helper_requires_successful_exit_and_bounded_output() {
        use std::process::{Command, Stdio};
        let formats = vec![(13, vec![65, 0, 0, 0])];
        for (script, success) in [("cat", true), ("cat; exit 1", false), ("exec yes", false)] {
            let mut child = Command::new("sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            encode_snapshot(55, Some(&formats), child.stdin.take().unwrap()).unwrap();
            let result = read_helper(&mut child, Instant::now() + Duration::from_secs(3));
            assert_eq!(result, success.then(|| (55, Some(formats.clone()))));
            assert!(child.try_wait().unwrap().is_some());
        }
    }

    #[test]
    fn protected_marker_after_plain_text_rejects_the_whole_snapshot() {
        for marker in [
            "ExcludeClipboardContentFromMonitorProcessing",
            "CanIncludeInClipboardHistory",
            "CanUploadToCloudClipboard",
            "Clipboard Viewer Ignore",
            "org.nspasteboard.ConcealedType",
        ] {
            for name in [marker.to_owned(), marker.to_ascii_uppercase()] {
                assert!(!super::is_copyable_registered_format(&name));
                assert_eq!(
                    snapshot_formats(vec![13, 0xc000], |_| Some(name.clone())),
                    None
                );
            }
        }
        assert_eq!(snapshot_formats(vec![13, 0xc000], |_| None), None);
        assert_eq!(
            snapshot_formats(vec![13, 0xc000, 0xc001], |id| {
                Some(
                    if id == 0xc000 {
                        "dataobject"
                    } else {
                        "HTML Format"
                    }
                    .into(),
                )
            }),
            Some(vec![13, 0xc001])
        );
    }

    #[test]
    fn changed_sequence_aborts_the_write_even_without_a_snapshot() {
        for original in [Some("old"), None] {
            for current in [0, 8] {
                let mut state = ClipboardRestore::default();
                let prepared = state.prepare(7, || Some((7, original)));
                let error = state.register_captured(current, prepared).unwrap_err();
                assert_eq!(error, CLIPBOARD_CHANGED);
                assert!(!should_recover(Some(&error)));
                assert!(state.pending.is_none());
            }
            let mut state = ClipboardRestore::default();
            let prepared = state.prepare(7, || Some((7, original)));
            let generation = state.register_captured(7, prepared).unwrap();
            assert_eq!(state.keep(generation, 9), original.is_some());
            assert_eq!(
                state.decide_restore(generation, 9),
                original.map_or(NothingToRestore, Restore)
            );
        }
    }

    #[test]
    fn even_a_reused_snapshot_is_revalidated_under_the_write_lock() {
        let mut state = ClipboardRestore::default();
        let unavailable = state.prepare(0, || panic!("sequence unavailable"));
        let generation = state.register_captured(0, unavailable).unwrap();
        assert!(!state.keep(generation, 1));
        let first = state.register(1, || Some("original"));
        assert!(state.keep(first, 2));
        let prepared = state.prepare(2, || panic!("must reuse the burst snapshot"));
        assert_eq!(
            state.register_captured(3, prepared).unwrap_err(),
            CLIPBOARD_CHANGED
        );
        assert!(!state.keep(first, 4));
    }

    #[test]
    fn only_a_successful_paste_can_restore_once() {
        let mut state = ClipboardRestore::default();
        let first = state.register(1, || Some("url"));
        assert_eq!(state.decide_restore(first, 1), NothingToRestore);
        let second = state.register(2, || Some("url"));
        assert!(state.keep(second, 3));
        assert_eq!(state.decide_restore(second, 3), Restore("url"));
        assert_eq!(state.decide_restore(second, 3), NothingToRestore);
    }

    #[test]
    fn a_burst_reuses_the_original_and_stale_callbacks_cannot_consume_it() {
        let mut state = ClipboardRestore::default();
        let a = state.register(12, || Some("original"));
        assert!(state.keep(a, 15));
        let b = state.register(15, || panic!("must not snapshot temporary data"));
        assert!(!state.keep(a, 20));
        assert!(state.keep(b, 23));
        assert_eq!(state.decide_restore(a, 23), Superseded);
        assert_eq!(state.decide_restore(b, 23), Restore("original"));
    }

    #[test]
    fn a_user_copy_between_or_after_pastes_wins() {
        let mut state = ClipboardRestore::default();
        let a = state.register(1, || Some("first"));
        assert!(state.keep(a, 2));
        let b = state.register(3, || Some("manual copy"));
        assert!(state.keep(b, 4));
        assert_eq!(state.decide_restore(b, 4), Restore("manual copy"));
        let c = state.register(5, || Some("another"));
        assert!(state.keep(c, 6));
        assert_eq!(state.decide_restore(c, 7), ChangedExternally);
        assert_eq!(state.decide_restore(c, 6), NothingToRestore);
    }

    #[test]
    fn failure_or_missing_data_cannot_resurrect_a_previous_snapshot() {
        let mut state = ClipboardRestore::default();
        let a = state.register(1, || Some("previous"));
        state.keep(a, 2);
        state.clear_pending();
        assert_eq!(state.decide_restore(a, 2), NothingToRestore);
        let b = state.register(2, || None);
        assert!(!state.keep(b, 3));
        assert_eq!(state.decide_restore(b, 3), NothingToRestore);
    }

    #[test]
    fn sequence_numbers_are_opaque_and_zero_is_unavailable() {
        let mut state = ClipboardRestore::default();
        let a = state.register(u32::MAX, || Some("previous"));
        assert!(state.keep(a, 1));
        assert_eq!(state.decide_restore(a, 1), Restore("previous"));
        let b = state.register(1, || Some("previous"));
        assert!(!state.keep(b, 0));
        assert_eq!(state.decide_restore(b, 0), NothingToRestore);
    }
}
