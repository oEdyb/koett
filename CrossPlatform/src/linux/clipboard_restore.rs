//! One restore per complete Wayland paste. Rapid pastes inherit the first
//! snapshot. A partial paste, an explicit copy or a newer selection wins.
use super::{
    WaylandOutput,
    clipboard_owner::{self, Payload, SECRET_HINT},
};
use std::{
    io::{self, PipeReader, Read},
    os::fd::{AsFd, AsRawFd},
    sync::Arc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    protocol::{wl_callback, wl_registry, wl_seat},
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as device, zwlr_data_control_manager_v1 as manager,
    zwlr_data_control_offer_v1 as offer,
};

const RESTORE_DELAY: Duration = Duration::from_millis(500);
const READ_TIMEOUT: Duration = Duration::from_secs(1);
const LIST_TIMEOUT: Duration = Duration::from_millis(150);
const MAX_MIME_BYTES: usize = 64 * 1024;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const PRIORITY: &[&str] = &[
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "image/png",
    "text/uri-list",
];
type Snapshot = Vec<(String, Arc<[u8]>)>;

#[derive(Debug, PartialEq, Eq)]
enum SnapshotOutcome<S> {
    Captured(S),
    Skipped,
    SelectionChanged,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PrepareOutcome {
    Ready { has_snapshot: bool },
    SelectionChanged,
}

pub(super) fn enabled() -> bool {
    if let Some(value) = std::env::var_os("KOETT_RESTORE_CLIPBOARD") {
        return value != "0";
    }
    crate::settings::Settings::load()
        .map(|settings| settings.restore_clipboard_after_paste)
        .unwrap_or(true)
}

#[derive(Debug, PartialEq, Eq)]
enum RestoreDecision<S> {
    Superseded,
    ChangedExternally,
    NothingToRestore,
    Restore(S),
}

struct RestoreState<S, M> {
    generation: u64,
    original: Option<S>,
    inserted: Option<M>,
}

impl<S, M> Default for RestoreState<S, M> {
    fn default() -> Self {
        Self {
            generation: 0,
            original: None,
            inserted: None,
        }
    }
}

impl<S, M> RestoreState<S, M> {
    fn prepare(
        &mut self,
        still_holds: impl FnOnce(&M) -> bool,
        snapshot: impl FnOnce() -> SnapshotOutcome<S>,
    ) -> PrepareOutcome {
        if !self.inserted.take().as_ref().is_some_and(still_holds) {
            self.original = match snapshot() {
                SnapshotOutcome::Captured(original) => Some(original),
                SnapshotOutcome::Skipped => None,
                SnapshotOutcome::SelectionChanged => {
                    self.keep();
                    return PrepareOutcome::SelectionChanged;
                }
            };
        }
        self.generation = self.generation.wrapping_add(1);
        PrepareOutcome::Ready {
            has_snapshot: self.original.is_some(),
        }
    }

    fn commit(&mut self, mark: M) -> u64 {
        self.inserted = Some(mark);
        self.generation
    }

    fn clear_pending(&mut self) {
        self.original = None;
        self.inserted = None;
    }

    fn keep(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.clear_pending();
    }

    fn decide_restore(
        &mut self,
        generation: u64,
        still_holds: impl FnOnce(&M) -> bool,
    ) -> RestoreDecision<S> {
        if self.generation != generation {
            return RestoreDecision::Superseded;
        }
        match (self.original.take(), self.inserted.take()) {
            (Some(original), Some(mark)) if still_holds(&mark) => {
                RestoreDecision::Restore(original)
            }
            (Some(_), Some(_)) => RestoreDecision::ChangedExternally,
            _ => RestoreDecision::NothingToRestore,
        }
    }
}

// Bind version 1 so the device only reports the regular clipboard. Its
// DataOffer and MIME events precede Selection. Never switch to a second offer.
#[derive(Default)]
struct Selection {
    manager: Option<manager::ZwlrDataControlManagerV1>,
    seat: Option<wl_seat::WlSeat>,
    device: Option<device::ZwlrDataControlDeviceV1>,
    offer: Option<offer::ZwlrDataControlOfferV1>,
    mimes: Vec<String>,
    mime_bytes: usize,
    selected: bool,
    invalid: bool,
    synced: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Selection {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
        {
            match interface.as_str() {
                "zwlr_data_control_manager_v1" if state.manager.is_none() => {
                    state.manager = Some(registry.bind(name, 1, qh, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, 1, qh, ()));
                }
                _ => {}
            }
        }
    }
}

wayland_client::delegate_noop!(Selection: ignore wl_seat::WlSeat);
wayland_client::delegate_noop!(Selection: manager::ZwlrDataControlManagerV1);

impl Dispatch<wl_callback::WlCallback, ()> for Selection {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.synced = true;
    }
}

impl Dispatch<device::ZwlrDataControlDeviceV1, ()> for Selection {
    fn event(
        state: &mut Self,
        _: &device::ZwlrDataControlDeviceV1,
        event: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            device::Event::DataOffer { id } => {
                if state.selected || state.offer.is_some() || state.invalid {
                    state.invalid = true;
                    id.destroy();
                } else {
                    state.offer = Some(id);
                }
            }
            device::Event::Selection { id } => {
                // An initial null selection is an empty clipboard. A second
                // selection (even a clear) supersedes the first one.
                if state.selected || state.invalid || id != state.offer {
                    state.invalid = true;
                } else {
                    state.selected = true;
                }
            }
            device::Event::Finished => state.invalid = true,
            _ => {}
        }
    }

    wayland_client::event_created_child!(Selection, device::ZwlrDataControlDeviceV1, [
        device::EVT_DATA_OFFER_OPCODE => (offer::ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<offer::ZwlrDataControlOfferV1, ()> for Selection {
    fn event(
        state: &mut Self,
        offer: &offer::ZwlrDataControlOfferV1,
        event: offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let offer::Event::Offer { mime_type } = event {
            // Reject an excessive list in full. Truncating it could hide a secret marker.
            if state.invalid
                || state.selected
                || state.offer.as_ref() != Some(offer)
                || mime_type.len() >= MAX_MIME_BYTES - state.mime_bytes
            {
                state.invalid = true;
            } else {
                state.mime_bytes += mime_type.len() + 1;
                state.mimes.push(mime_type);
            }
        }
    }
}

struct Reader {
    connection: Connection,
    queue: EventQueue<Selection>,
    state: Selection,
    deadline: Instant,
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(offer) = self.state.offer.take() {
            offer.destroy();
        }
        if let Some(device) = self.state.device.take() {
            device.destroy();
        }
        if let Some(manager) = self.state.manager.take() {
            manager.destroy();
        }
        let _ = self.connection.flush();
    }
}

impl Reader {
    fn new(connection: Connection, deadline: Instant) -> Self {
        Self {
            queue: connection.new_event_queue(),
            connection,
            state: Selection::default(),
            deadline,
        }
    }

    fn connect(deadline: Instant) -> Option<Self> {
        let mut reader = Self::new(Connection::connect_to_env().ok()?, deadline);
        let qh = reader.queue.handle();
        reader.connection.display().get_registry(&qh, ());
        reader.roundtrip()?;
        let state = &mut reader.state;
        state.device = Some(
            state
                .manager
                .as_ref()?
                .get_data_device(state.seat.as_ref()?, &qh, ()),
        );
        Some(reader)
    }

    fn select(&mut self) -> Option<()> {
        self.roundtrip()?;
        (self.state.selected && self.state.offer.is_some()).then_some(())
    }

    fn capture(&mut self) -> Option<Snapshot> {
        self.select()?;
        let mimes = std::mem::take(&mut self.state.mimes);
        let formats = collect_formats(&mimes, self.deadline, MAX_BYTES, |mime, cap| {
            self.receive(mime, cap)
        })?;
        // Catch selection changes queued concurrently with the final pipe EOF.
        self.roundtrip()?;
        Some(formats)
    }

    fn snapshot_outcome(&self, formats: Option<Snapshot>) -> SnapshotOutcome<Snapshot> {
        if self.state.selected && self.state.invalid {
            SnapshotOutcome::SelectionChanged
        } else {
            formats.map_or(SnapshotOutcome::Skipped, SnapshotOutcome::Captured)
        }
    }

    fn roundtrip(&mut self) -> Option<()> {
        self.state.synced = false;
        self.connection.display().sync(&self.queue.handle(), ());
        self.wait(None)
    }

    // A blocking roundtrip or read_to_end could hang the paste. Service the
    // compositor first even when the pipe is continuously readable or at EOF.
    fn wait(&mut self, pipe: Option<&PipeReader>) -> Option<()> {
        loop {
            self.queue.dispatch_pending(&mut self.state).ok()?;
            if self.state.invalid || Instant::now() >= self.deadline {
                return None;
            }
            if pipe.is_none() && self.state.synced {
                return Some(());
            }
            self.queue.flush().ok()?;
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            let mut fds = [
                libc::pollfd {
                    fd: guard.connection_fd().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: pipe.map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let remaining = self.deadline.checked_duration_since(Instant::now())?;
            let timeout = remaining.as_millis().max(1) as i32;
            // SAFETY: the guard and optional reader keep both descriptors
            // alive. poll ignores the negative descriptor during a sync.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
            if ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if ready <= 0 || fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
            {
                return None;
            }
            if fds[0].revents & libc::POLLIN != 0 {
                guard.read().ok()?;
            } else if fds[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                return Some(());
            } else {
                return None;
            }
        }
    }

    fn receive(&mut self, mime: &str, cap: usize) -> Option<FormatRead> {
        let (reader, writer) = io::pipe().ok()?;
        self.state
            .offer
            .as_ref()?
            .receive(mime.to_owned(), writer.as_fd());
        drop(writer);
        self.read_pipe(reader, cap)
    }

    fn read_pipe(&mut self, mut pipe: PipeReader, cap: usize) -> Option<FormatRead> {
        let mut bytes = Vec::new();
        let mut chunk = [0; 16 * 1024];
        loop {
            self.wait(Some(&pipe))?;
            // This is the only reader, so readiness cannot be consumed by
            // another thread. Keep the sender's write end blocking.
            let limit = chunk.len().min(cap - bytes.len() + 1);
            let count = pipe.read(&mut chunk[..limit]).ok()?;
            if count == 0 {
                return Some(FormatRead::Data(bytes));
            }
            if count > cap - bytes.len() {
                return Some(FormatRead::Skip);
            }
            bytes.extend_from_slice(&chunk[..count]);
        }
    }
}

// Skipping one unsupported or oversized format is safe. Losing the
// selection or timing out invalidates the entire snapshot (None).
enum FormatRead {
    Data(Vec<u8>),
    Skip,
}

fn snapshot() -> SnapshotOutcome<Snapshot> {
    let Some(mut reader) = Reader::connect(Instant::now() + READ_TIMEOUT) else {
        return SnapshotOutcome::Skipped;
    };
    let formats = reader.capture();
    reader.snapshot_outcome(formats)
}

fn collect_formats(
    list: &[String],
    deadline: Instant,
    mut remaining: usize,
    mut read: impl FnMut(&str, usize) -> Option<FormatRead>,
) -> Option<Snapshot> {
    if list.iter().any(|name| {
        let name = name.trim();
        name.eq_ignore_ascii_case(SECRET_HINT)
            || name.eq_ignore_ascii_case("org.nspasteboard.ConcealedType")
    }) {
        return None;
    }
    let mut order: Vec<_> = list
        .iter()
        .map(String::as_str)
        .enumerate()
        .filter(|(_, mime)| {
            !mime.is_empty()
                && !mime.starts_with("application/x-koett-offer-")
                && !mime.contains('\0')
        })
        .collect();
    order.sort_by_key(|(_, name)| {
        PRIORITY
            .iter()
            .position(|m| m == name)
            .unwrap_or(usize::MAX)
    });
    let mut saved = Vec::new();
    for (index, mime) in order {
        if Instant::now() >= deadline {
            return None;
        }
        if remaining == 0 {
            break;
        }
        if let FormatRead::Data(bytes) = read(mime, remaining)?
            && bytes.len() <= remaining
        {
            remaining -= bytes.len();
            saved.push((index, (mime.to_owned(), Arc::from(bytes))));
        }
    }
    saved.sort_unstable_by_key(|(index, _)| *index);
    (!saved.is_empty()).then(|| saved.into_iter().map(|(_, format)| format).collect())
}

#[derive(Clone)]
pub(super) enum Mark {
    Native(Arc<[u8]>),
    // Portal transfers don't go through the data-control owner. A unique
    // empty format identifies our selection without reading clipboard text.
    Portal(String),
}

impl Mark {
    pub fn for_offer(payload: &mut Payload, portal: bool) -> Option<Self> {
        if portal {
            let marker = format!("application/x-koett-offer-{}", uuid::Uuid::new_v4());
            payload.0.push((marker.clone().into(), Arc::from([])));
            Some(Self::Portal(marker))
        } else {
            payload
                .shared_bytes("text/plain")
                .cloned()
                .map(Self::Native)
        }
    }

    fn held(&self) -> bool {
        match self {
            Self::Native(bytes) => clipboard_owner::holds(bytes),
            Self::Portal(marker) => {
                Reader::connect(Instant::now() + LIST_TIMEOUT).is_some_and(|mut reader| {
                    reader.select().is_some() && reader.state.mimes.contains(marker)
                })
            }
        }
    }
}

/// Owned by the Wayland event loop. Checking the timer there serializes the
/// decision and offer with every paste, including both halves of a sketch.
#[derive(Default)]
pub(super) struct ClipboardRestore {
    state: RestoreState<Snapshot, Mark>,
    timer: Option<(Instant, u64)>,
}

impl ClipboardRestore {
    pub fn prepare(&mut self) -> PrepareOutcome {
        self.timer = None;
        if !enabled() {
            self.state.keep();
            return PrepareOutcome::Ready {
                has_snapshot: false,
            };
        }
        self.state.prepare(Mark::held, snapshot)
    }

    pub fn keep(&mut self) {
        self.timer = None;
        self.state.keep();
    }

    pub fn finish(&mut self, success: bool, mark: Option<Mark>) -> bool {
        let Some(mark) = mark.filter(|_| success && self.state.original.is_some()) else {
            self.state.clear_pending();
            return false;
        };
        let generation = self.state.commit(mark);
        self.timer = Some((Instant::now() + RESTORE_DELAY, generation));
        true
    }

    pub async fn tick(&mut self, output: Option<&WaylandOutput>) {
        let Some((_, generation)) = self.timer.filter(|(due, _)| Instant::now() >= *due) else {
            return;
        };
        self.timer = None;
        let mark = self.state.inserted.clone();
        let RestoreDecision::Restore(formats) = self.state.decide_restore(generation, Mark::held)
        else {
            return;
        };
        let payload = Payload::restored(formats);
        let result = match mark {
            Some(Mark::Native(bytes)) => clipboard_owner::restore_if_held(&bytes, payload),
            Some(Mark::Portal(_)) => {
                let Some(output) = output else { return };
                output.offer(payload).await
            }
            _ => return,
        };
        if let Err(error) = result {
            eprintln!("Koett: clipboard restore failed: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RestoreDecision::*, SnapshotOutcome::Captured, *};
    use std::{io::Write, os::unix::net::UnixStream};
    use wayland_client::Proxy;

    #[test]
    fn back_to_back_pastes_restore_once_without_reading_the_transient_text() {
        let mut state = RestoreState::default();
        state.prepare(|_| false, || Captured("first copy"));
        let first = state.commit(1);
        state.prepare(|mark| *mark == 1, || panic!("must reuse the first copy"));
        let second = state.commit(2);
        assert_eq!(
            state.decide_restore(first, |_| panic!("stale timer")),
            Superseded
        );
        assert_eq!(
            state.decide_restore(second, |mark| *mark == 2),
            Restore("first copy")
        );
        assert_eq!(state.decide_restore(second, |_| true), NothingToRestore);
    }

    #[test]
    fn a_new_copy_before_or_after_the_next_paste_wins() {
        let mut state = RestoreState::default();
        state.prepare(|_| false, || Captured("old"));
        state.commit(1);
        state.prepare(|_| false, || Captured("new"));
        let generation = state.commit(2);
        assert_eq!(state.decide_restore(generation, |_| true), Restore("new"));
        state.prepare(|_| false, || Captured("old"));
        let generation = state.commit(3);
        assert_eq!(
            state.decide_restore(generation, |_| false),
            ChangedExternally
        );
        assert_eq!(state.decide_restore(generation, |_| true), NothingToRestore);
    }

    #[test]
    fn manual_copy_or_failed_paste_cancels_the_timer() {
        let mut state = RestoreState::default();
        state.prepare(|_| false, || Captured("original"));
        let first = state.commit(1);
        state.keep();
        assert_eq!(state.decide_restore(first, |_| true), Superseded);
        state.prepare(|_| false, || Captured("another"));
        let second = state.commit(2);
        state.clear_pending();
        assert_eq!(state.decide_restore(second, |_| true), NothingToRestore);
    }

    #[test]
    fn only_a_complete_paste_schedules_a_half_second_restore() {
        let mut restore = ClipboardRestore::default();
        for success in [false, true] {
            restore.state.prepare(
                |_| false,
                || Captured(vec![("image/png".into(), Arc::from([1]))]),
            );
            let (mut payload, _) = Payload::tracked_transient_text("dictation");
            let mark = Mark::for_offer(&mut payload, false);
            let start = Instant::now();
            assert_eq!(restore.finish(success, mark), success);
            assert_eq!(restore.state.original.is_some(), success);
            assert_eq!(restore.state.inserted.is_some(), success);
            assert_eq!(restore.timer.is_some(), success);
            if let Some((due, _)) = restore.timer {
                assert!(due >= start + Duration::from_millis(500));
                assert!(due <= Instant::now() + Duration::from_millis(500));
            }
        }
        restore.keep();
        assert!(restore.timer.is_none());
        assert!(restore.state.original.is_none());
    }

    #[test]
    fn sensitive_or_expired_offers_never_request_content() {
        let deadline = Instant::now() + READ_TIMEOUT;
        for secret in [
            SECRET_HINT,
            "org.nspasteboard.ConcealedType",
            "X-KDE-PasswordManagerHint",
            "ORG.NSPASTEBOARD.CONCEALEDTYPE",
        ] {
            let list = ["text/plain", "image/png", secret].map(String::from);
            assert!(collect_formats(&list, deadline, MAX_BYTES, |_, _| panic!("secret")).is_none());
        }
        assert!(
            collect_formats(
                &["text/plain".into()],
                Instant::now(),
                MAX_BYTES,
                |_, _| panic!("late")
            )
            .is_none()
        );
    }

    #[test]
    fn priority_affects_reads_but_restored_binary_formats_keep_offer_order() {
        let list = "app/custom\nimage/png\ntext/uri-list\ntext/plain\nUTF8_STRING\ntext/plain;charset=utf-8\napplication/x-koett-offer-7\n";
        let mut seen = Vec::new();
        let mut formats: Vec<_> = list.lines().map(String::from).collect();
        formats.extend([String::new(), "bad\0mime".into()]);
        let data = collect_formats(
            &formats,
            Instant::now() + READ_TIMEOUT,
            MAX_BYTES,
            |name, _| {
                seen.push(name.to_owned());
                Some(FormatRead::Data(vec![0, 255, seen.len() as u8]))
            },
        )
        .unwrap();
        assert_eq!(
            seen,
            [
                "text/plain;charset=utf-8",
                "text/plain",
                "UTF8_STRING",
                "image/png",
                "text/uri-list",
                "app/custom"
            ]
        );
        let restored = Payload::restored(data);
        assert_eq!(
            restored
                .0
                .iter()
                .map(|(name, _)| name.as_ref())
                .collect::<Vec<_>>(),
            list.lines().take(6).collect::<Vec<_>>()
        );
        assert_eq!(
            restored.bytes_for("app/custom"),
            Some([0, 255, 6].as_slice())
        );
        assert_eq!(
            restored.bytes_for("image/png"),
            Some([0, 255, 4].as_slice())
        );
    }

    #[test]
    fn oversized_and_failed_reads_do_not_spend_the_remaining_budget() {
        let mut budgets = Vec::new();
        let saved = collect_formats(
            &["text/plain", "image/png", "missing", "small", "extra"].map(String::from),
            Instant::now() + READ_TIMEOUT,
            5,
            |mime, budget| {
                budgets.push(budget);
                match mime {
                    "text/plain" => Some(FormatRead::Data(vec![1; 3])),
                    "image/png" => Some(FormatRead::Data(vec![2; 3])),
                    "missing" => Some(FormatRead::Skip),
                    "small" => Some(FormatRead::Data(vec![3; 2])),
                    _ => panic!("budget exhausted"),
                }
            },
        )
        .unwrap();
        assert_eq!(budgets, [5, 2, 2, 2]);
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].0, "small");
    }

    fn test_reader(timeout: Duration) -> (Reader, UnixStream) {
        let (client, server) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(client).unwrap();
        (Reader::new(connection, Instant::now() + timeout), server)
    }

    #[test]
    fn bounded_reader_drains_large_pipes_and_rejects_truncation_or_a_stall() {
        let (mut reader, _server) = test_reader(READ_TIMEOUT);
        let (pipe, mut writer) = io::pipe().unwrap();
        let worker = std::thread::spawn(move || writer.write_all(&[7; 131072]).unwrap());
        let Some(FormatRead::Data(data)) = reader.read_pipe(pipe, 131072) else {
            panic!("large format lost");
        };
        worker.join().unwrap();
        assert_eq!(data, vec![7; 131072]);

        let (pipe, mut writer) = io::pipe().unwrap();
        writer.write_all(b"12345").unwrap();
        assert!(matches!(reader.read_pipe(pipe, 4), Some(FormatRead::Skip)));

        let (pipe, _writer) = io::pipe().unwrap();
        let start = Instant::now();
        reader.deadline = start + Duration::from_millis(40);
        assert!(reader.read_pipe(pipe, 8).is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn an_initial_empty_selection_allows_pasting_without_a_snapshot() {
        let (mut reader, _server) = test_reader(READ_TIMEOUT);
        let qh = reader.queue.handle();
        let registry = reader.connection.display().get_registry(&qh, ());
        let manager: manager::ZwlrDataControlManagerV1 = registry.bind(1, 1, &qh, ());
        let seat: wl_seat::WlSeat = registry.bind(2, 1, &qh, ());
        let device = manager.get_data_device(&seat, &qh, ());
        Selection::event(
            &mut reader.state,
            &device,
            device::Event::Selection { id: None },
            &(),
            &reader.connection,
            &qh,
        );
        let snapshot = reader.snapshot_outcome(None);
        assert_eq!(snapshot, SnapshotOutcome::Skipped);
        let mut restore = ClipboardRestore::default();
        assert_eq!(
            restore.state.prepare(|_| false, || snapshot),
            PrepareOutcome::Ready {
                has_snapshot: false
            }
        );
    }

    #[test]
    fn replacement_clear_or_finished_interrupts_a_stalled_pipe_and_discards_prior_formats() {
        // Feed real device events to the private Wayland socket. Each message
        // starts with an object id and a packed byte count / opcode.
        const FIRST: u32 = 0xff00_0000;
        const NEXT: u32 = FIRST + 1;
        let offer = (12 << 16) | u32::from(device::EVT_DATA_OFFER_OPCODE);
        let selection = (12 << 16) | u32::from(device::EVT_SELECTION_OPCODE);
        let finished = (8 << 16) | u32::from(device::EVT_FINISHED_OPCODE);
        for change in ["replace", "clear", "finished"] {
            let (mut reader, mut server) = test_reader(READ_TIMEOUT);
            let qh = reader.queue.handle();
            let registry = reader.connection.display().get_registry(&qh, ());
            let manager: manager::ZwlrDataControlManagerV1 = registry.bind(1, 1, &qh, ());
            let seat: wl_seat::WlSeat = registry.bind(2, 1, &qh, ());
            let device = manager.get_data_device(&seat, &qh, ());
            let id = device.id().protocol_id();
            let mut send = |words: &[u32]| {
                for word in words {
                    server.write_all(&word.to_ne_bytes()).unwrap();
                }
            };
            send(&[id, offer, FIRST, id, selection, FIRST]);
            let (pipe, writer) = io::pipe().unwrap();
            drop(writer);
            reader.wait(Some(&pipe)).unwrap();
            assert!(reader.state.selected);

            let start = Instant::now();
            let result = collect_formats(
                &["text/plain", "image/png", "extra"].map(String::from),
                reader.deadline,
                MAX_BYTES,
                |mime, cap| match mime {
                    "text/plain" => Some(FormatRead::Data(b"old".to_vec())),
                    "image/png" => {
                        match change {
                            "replace" => send(&[id, offer, NEXT, id, selection, NEXT]),
                            "clear" => send(&[id, selection, 0]),
                            _ => send(&[id, finished]),
                        }
                        // The server never consumes the receive request, so
                        // the pipe's writer stays open in the socket buffer.
                        reader.receive(mime, cap)
                    }
                    _ => panic!("read continued after losing the selection"),
                },
            );
            assert!(reader.state.invalid);
            assert!(result.is_none());
            assert!(start.elapsed() < READ_TIMEOUT / 2);
            let snapshot = reader.snapshot_outcome(result);
            assert_eq!(snapshot, SnapshotOutcome::SelectionChanged);
            let mut state = RestoreState::default();
            state.prepare(
                |_| false,
                || Captured(vec![("text/plain".into(), Arc::from([1]))]),
            );
            let pending = state.commit(1);
            assert_eq!(
                state.prepare(|_| false, || snapshot),
                PrepareOutcome::SelectionChanged
            );
            assert!(state.original.is_none() && state.inserted.is_none());
            assert_eq!(state.decide_restore(pending, |_| true), Superseded);
        }
    }

    #[test]
    fn compositor_setup_and_final_sync_obey_the_deadline() {
        let (mut reader, _silent_server) = test_reader(Duration::from_millis(40));
        let start = Instant::now();
        assert!(reader.roundtrip().is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
