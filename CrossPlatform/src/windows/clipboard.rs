use super::clipboard_restore::{CLIPBOARD_CHANGED, MAX_BYTES, Restorer};
use super::pixels::Pixels;
use base64::Engine;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::time::Instant;
static NEXT: AtomicU64 = AtomicU64::new(1);
thread_local! { static LAB: RefCell<Option<(Bundle, Offer)>> = const { RefCell::new(None) }; }
thread_local! { static DELAYED: RefCell<Option<Delayed>> = const { RefCell::new(None) }; }
struct Delayed {
    offer: Offer,
    formats: Vec<(u32, Vec<u8>)>,
    reader: Vec<(u32, Instant)>,
}
use windows::Win32::{
    Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
    System::{
        DataExchange::*,
        Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_DIBV5, CF_UNICODETEXT},
    },
};
use windows::core::w;

pub(super) struct Bundle {
    text: String,
    png: Vec<u8>,
    dib: Vec<u8>,
    html: Vec<u8>,
}

impl Bundle {
    /// The drawing alone, offered lazily so Koett sees when the target reads it.
    pub fn image_first(
        &self,
        owner: HWND,
        restore: Option<&mut Restorer>,
    ) -> Result<Offer, String> {
        deferred(
            owner,
            vec![
                (image_formats()?.0, self.png.clone()),
                (CF_DIBV5.0.into(), self.dib.clone()),
            ],
            Condition::paste(restore),
            true,
        )
    }
    /// The text, replacing Koett's own drawing offer only while that is still current.
    pub fn text_after(&self, offer: Offer) -> Result<Offer, String> {
        deferred(
            offer.owner,
            vec![(CF_UNICODETEXT.0.into(), utf16(&self.text)?)],
            Condition::Offer(offer),
            offer.generation.is_some(),
        )
    }
    pub fn new(image: &Pixels, text: String) -> Result<Self, String> {
        validate_text(&text)?;
        let png = image.png()?;
        let dib = image.dibv5();
        let html = html(&png, &text);
        if png.len() + dib.len() + html.len() + text.len() * 2 > MAX_BYTES {
            return Err("Drawing clipboard exceeds its memory limit".into());
        }
        Ok(Self {
            text,
            png,
            dib,
            html,
        })
    }

    pub fn copy(&self, owner: HWND) -> Result<Offer, String> {
        self.publish(owner, Condition::Any)
    }
    pub fn copy_if_unchanged(&self, owner: HWND, sequence: u32) -> Result<Offer, String> {
        self.publish(owner, Condition::Sequence(sequence))
    }
    pub fn restore(&self, offer: Offer) -> Result<Offer, String> {
        self.publish(offer.owner, Condition::Offer(offer))
    }
    fn publish(&self, owner: HWND, condition: Condition<'_>) -> Result<Offer, String> {
        let formats = image_formats()?;
        publish(
            owner,
            &[
                (formats.0, &self.png),
                (CF_DIBV5.0.into(), &self.dib),
                (formats.1, &self.html),
                (CF_UNICODETEXT.0.into(), &utf16(&self.text)?),
            ],
            condition,
        )
    }
}

/// Remote clients may request a delayed image or text while syncing. Dispatch
/// sent messages (WM_RENDERFORMAT) during the gap without consuming queued input.
pub(super) fn wait_for_sync(delay: Duration) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_QS_SENDMESSAGE, PeekMessageW,
        QS_SENDMESSAGE,
    };
    if delay.is_zero() {
        return;
    }
    let deadline = Instant::now() + delay;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(
                None,
                left.as_millis() as u32 + 1,
                QS_SENDMESSAGE,
                MWMO_INPUTAVAILABLE,
            );
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_QS_SENDMESSAGE);
        }
    }
}

pub(super) fn render(format: u32) {
    DELAYED.with(|slot| {
        let Ok(mut state) = slot.try_borrow_mut() else {
            return;
        };
        let Some(state) = state.as_mut() else {
            return;
        };
        if unsafe { GetClipboardOwner() }.ok() != Some(state.offer.owner) {
            return;
        }
        let Some((_, bytes)) = state.formats.iter().find(|(id, _)| *id == format) else {
            return;
        };
        let reader = unsafe { GetOpenClipboardWindow() }.ok().and_then(|hwnd| {
            let mut pid = 0;
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                    hwnd,
                    Some(&mut pid),
                );
            }
            (pid != 0 && pid != std::process::id()).then_some(pid)
        });
        if Memory::new(bytes)
            .and_then(|memory| memory.give(format))
            .is_ok()
        {
            state.offer.sequence = unsafe { GetClipboardSequenceNumber() };
            let pid = reader.unwrap_or(0);
            if std::env::var_os("KOETT_CLIPBOARD_TRACE").is_some() {
                eprintln!("drawing_clipboard_read format={format} pid={pid}");
            }
            if state.reader.len() < 8 && !state.reader.iter().any(|(seen, _)| *seen == pid) {
                state.reader.push((pid, Instant::now()));
            }
        }
    });
}
pub(super) fn rendered(offer: Offer, target_pid: u32) -> (Offer, Option<Instant>, bool) {
    DELAYED.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|state| state.offer.marker == offer.marker)
            .map_or((offer, None, false), |state| {
                let read = state
                    .reader
                    .iter()
                    .find(|(pid, _)| *pid == target_pid)
                    .map(|(_, at)| *at);
                (state.offer, read, read.is_some())
            })
    })
}
/// When anyone first read this offer, the target or not. Chromium reads anonymously, so a
/// target's read can show up only here.
pub(super) fn first_read(offer: Offer) -> Option<Instant> {
    DELAYED.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|state| state.offer.marker == offer.marker)
            .and_then(|state| state.reader.iter().map(|(_, at)| *at).min())
    })
}
pub(super) fn forget_delayed() {
    DELAYED.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = None;
        }
    });
}

#[derive(Clone, Copy)]
pub(super) struct Offer {
    pub(super) owner: HWND,
    pub(super) sequence: u32,
    pub(super) generation: Option<u64>,
    marker: [u8; 16],
}

impl Offer {
    // A remote client can trigger WM_RENDERFORMAT before SendInput. Only follow
    // a sequence change recorded for this exact offer by our render handler.
    pub(super) fn latest(self) -> Self {
        DELAYED.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|state| state.offer.marker == self.marker)
                .map_or(self, |state| state.offer)
        })
    }

    pub fn verify(self) -> Result<(), String> {
        unsafe { OpenClipboard(Some(self.owner)) }.map_err(|e| e.to_string())?;
        let open = Open;
        let offer = self.latest();
        let current = offer.current();
        drop(open);
        if current && unsafe { GetClipboardSequenceNumber() } == offer.sequence {
            Ok(())
        } else {
            Err(CLIPBOARD_CHANGED.into())
        }
    }
    pub fn replace_with_text(self, text: &str) -> Result<Offer, String> {
        publish(
            self.owner,
            &[(CF_UNICODETEXT.0.into(), &utf16(text)?)],
            Condition::Offer(self),
        )
    }
    pub fn unchanged(self) -> bool {
        unsafe {
            GetClipboardOwner().ok() == Some(self.owner)
                && GetClipboardSequenceNumber() == self.sequence
        }
    }
    pub(super) fn current(self) -> bool {
        unsafe {
            GetClipboardOwner().ok() == Some(self.owner)
                && GetClipboardSequenceNumber() == self.sequence
                && marker_matches(self.marker)
        }
    }
}

pub(super) fn render_all(owner: HWND) {
    if unsafe { OpenClipboard(Some(owner)) }.is_err() {
        return;
    }
    let open = Open;
    if unsafe { GetClipboardOwner() }.ok() == Some(owner) {
        let formats = DELAYED.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|state| state.formats.iter().map(|(id, _)| *id).collect::<Vec<_>>())
                .unwrap_or_default()
        });
        for format in formats {
            render(format);
        }
    }
    drop(open);
}

/// The clipboard's text, read back. Asking for our own delayed offer renders it.
pub(super) fn text(owner: HWND) -> Option<String> {
    unsafe { OpenClipboard(Some(owner)) }.ok()?;
    let _open = Open;
    unsafe {
        // Recovery must never synchronously render a different app's delayed text.
        if GetClipboardOwner().ok() != Some(owner) {
            return None;
        }
        let handle = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0.into()).ok()?.0);
        let size = GlobalSize(handle);
        let p = GlobalLock(handle).cast::<u16>();
        if p.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(p, size / 2);
        let end = units
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(units.len());
        let text = String::from_utf16(&units[..end]).ok();
        let _ = GlobalUnlock(handle);
        text
    }
}

// A failed paste may have produced no offer. Even then, recovery must never
// overwrite a copy made during capture, a busy clipboard or a history write.
pub(super) enum Recovery {
    Offer(Offer),
    Sequence(u32),
}

impl Recovery {
    pub(super) fn before_paste() -> Self {
        Self::Sequence(unsafe { GetClipboardSequenceNumber() })
    }
}

/// Puts a drawing result's image and text on the clipboard and checks it: Koett must
/// still own the offer it just made, and its text must read back. A text-only copy
/// would replace the image, so this never falls back to one.
pub(super) fn ensure_bundle(owner: HWND, bundle: &Bundle, expected: Recovery) -> bool {
    let normalize = |text: &str| text.replace("\r\n", "\n");
    match expected {
        Recovery::Offer(offer) => bundle.restore(offer),
        Recovery::Sequence(sequence) => bundle.copy_if_unchanged(owner, sequence),
    }
    .and_then(Offer::verify)
    .is_ok()
        && self::text(owner).is_some_and(|held| normalize(&held) == normalize(&bundle.text))
}

/// Whether `text` is on the clipboard, copying it if it isn't. Checked by reading it
/// back, so a copy that silently went nowhere doesn't count.
pub(super) fn ensure_text(owner: HWND, text: &str, expected: Recovery) -> bool {
    let normalize = |text: &str| text.replace("\r\n", "\n");
    let holds = || self::text(owner).is_some_and(|held| normalize(&held) == normalize(text));
    match expected {
        Recovery::Offer(offer) => offer.unchanged() && holds(),
        Recovery::Sequence(sequence) => {
            copy_text_if_unchanged(owner, text, sequence).is_ok() && holds()
        }
    }
}

pub(super) fn copy_text(owner: HWND, text: &str) -> Result<(), String> {
    publish(
        owner,
        &[(CF_UNICODETEXT.0.into(), &utf16(text)?)],
        Condition::Any,
    )
    .map(|_| ())
}
pub(super) fn copy_text_if_unchanged(owner: HWND, text: &str, sequence: u32) -> Result<(), String> {
    publish(
        owner,
        &[(CF_UNICODETEXT.0.into(), &utf16(text)?)],
        Condition::Sequence(sequence),
    )
    .map(|_| ())
}
pub(super) fn text_offer(
    owner: HWND,
    text: &str,
    restore: Option<&mut Restorer>,
) -> Result<Offer, String> {
    deferred(
        owner,
        vec![(CF_UNICODETEXT.0.into(), utf16(text)?)],
        Condition::paste(restore),
        true,
    )
}

fn validate_text(text: &str) -> Result<(), String> {
    if text.contains('\0') || text.len() > MAX_BYTES / 2 - 2 {
        return Err("Clipboard text contains a null character or exceeds its limit".into());
    }
    Ok(())
}

fn utf16(text: &str) -> Result<Vec<u8>, String> {
    validate_text(text)?;
    Ok(text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect())
}

fn html(png: &[u8], text: &str) -> Vec<u8> {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    let fragment = format!(
        "<div><img src=\"data:image/png;base64,{}\"><pre>{escaped}</pre></div>",
        base64::engine::general_purpose::STANDARD.encode(png)
    );
    let prefix = "<!doctype html><html><body><!--StartFragment-->";
    let suffix = "<!--EndFragment--></body></html>";
    let header = |start: usize, end: usize, from: usize, to: usize| {
        format!(
            "Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{from:010}\r\nEndFragment:{to:010}\r\n"
        )
    };
    let start = header(0, 0, 0, 0).len();
    let from = start + prefix.len();
    let to = from + fragment.len();
    let end = to + suffix.len();
    let mut bytes =
        format!("{}{prefix}{fragment}{suffix}", header(start, end, from, to)).into_bytes();
    bytes.push(0);
    bytes
}

fn image_formats() -> Result<(u32, u32), String> {
    let formats = unsafe {
        (
            RegisterClipboardFormatW(w!("PNG")),
            RegisterClipboardFormatW(w!("HTML Format")),
        )
    };
    if formats.0 == 0 || formats.1 == 0 {
        Err("Could not register drawing clipboard formats".into())
    } else {
        Ok(formats)
    }
}

pub(super) struct Memory(HGLOBAL);
impl Memory {
    pub(super) fn new(data: &[u8]) -> Result<Self, String> {
        if data.is_empty() || data.len() > MAX_BYTES {
            return Err("Clipboard allocation exceeds its limit".into());
        }
        let memory = Self(
            unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len()) }
                .map_err(|e| e.to_string())?,
        );
        let destination = unsafe { GlobalLock(memory.0) }.cast::<u8>();
        if destination.is_null() {
            return Err("Could not lock clipboard allocation".into());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), destination, data.len());
            let _ = GlobalUnlock(memory.0);
        }
        Ok(memory)
    }
    pub(super) fn give(mut self, format: u32) -> Result<(), String> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }.map_err(|e| e.to_string())?;
        self.0 = HGLOBAL::default();
        Ok(())
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { GlobalFree(Some(self.0)) };
        }
    }
}
pub(super) struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

enum Condition<'a> {
    Any,
    Paste(&'a mut Restorer),
    Sequence(u32),
    Offer(Offer),
}

impl<'a> Condition<'a> {
    fn paste(restore: Option<&'a mut Restorer>) -> Self {
        restore.map_or(Self::Any, Self::Paste)
    }
}

fn open_for_write(owner: HWND, mut expected: Condition<'_>) -> Result<(Open, Option<u64>), String> {
    let prepared = match &mut expected {
        Condition::Paste(restore) => Some(restore.prepare_snapshot()),
        _ => None,
    };
    let mut open = None;
    for _ in 0..10 {
        if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
            open = Some(Open);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let open = open.ok_or("Could not open the Windows clipboard")?;
    let generation = match (expected, prepared) {
        (Condition::Any, _) => None,
        (Condition::Paste(restore), Some(prepared)) => Some(restore.begin(&open, prepared)?),
        (Condition::Sequence(sequence), _)
            if unsafe { GetClipboardSequenceNumber() } == sequence =>
        {
            None
        }
        (Condition::Offer(offer), _) if offer.latest().current() => offer.generation,
        _ => return Err(CLIPBOARD_CHANGED.into()),
    };
    unsafe { EmptyClipboard() }.map_err(|e| e.to_string())?;
    Ok((open, generation))
}

fn history_markers(transient: bool) -> Result<Vec<(u32, Memory)>, String> {
    Ok(if transient {
        let exclude =
            unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
        let history = unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) };
        if exclude == 0 || history == 0 {
            return Err("Could not hide the paste from clipboard history".into());
        }
        vec![
            (exclude, Memory::new(&0u32.to_le_bytes())?),
            (history, Memory::new(&0u32.to_le_bytes())?),
        ]
    } else {
        Vec::new()
    })
}

/// `transient` keeps clipboard managers and Windows clipboard history away from an offer that
/// lasts only until its paste, through the formats Microsoft documents for that.
fn deferred(
    owner: HWND,
    formats: Vec<(u32, Vec<u8>)>,
    expected: Condition<'_>,
    transient: bool,
) -> Result<Offer, String> {
    let marker_format = unsafe { RegisterClipboardFormatW(w!("Koett.DrawingOffer")) };
    if marker_format == 0 {
        return Err("Could not register clipboard ownership marker".into());
    }
    let mut marker = [0; 16];
    marker[..4].copy_from_slice(&std::process::id().to_le_bytes());
    marker[4..12].copy_from_slice(&NEXT.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    let prepared = Memory::new(&marker)?;
    let cloud = unsafe { RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")) };
    if cloud == 0 {
        return Err("Could not disable cloud clipboard upload".into());
    }
    let cloud_data = Memory::new(&0u32.to_le_bytes())?;
    let hidden = history_markers(transient)?;
    let (open, generation) = open_for_write(owner, expected)?;
    prepared.give(marker_format)?;
    cloud_data.give(cloud)?;
    for (format, data) in hidden {
        data.give(format)?;
    }
    for (format, _) in &formats {
        unsafe {
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            let _ = SetClipboardData(*format, None);
        }
        let error = unsafe { windows::Win32::Foundation::GetLastError() };
        if error.0 != 0 {
            return Err(format!("Could not offer clipboard data: {}", error.0));
        }
    }
    drop(open);
    let offer = Offer {
        owner,
        sequence: unsafe { GetClipboardSequenceNumber() },
        generation,
        marker,
    };
    DELAYED.with(|slot| {
        *slot.borrow_mut() = Some(Delayed {
            offer,
            formats,
            reader: Vec::new(),
        });
    });
    Ok(offer)
}

fn publish(
    owner: HWND,
    formats: &[(u32, &[u8])],
    expected: Condition<'_>,
) -> Result<Offer, String> {
    let mut marker = [0u8; 16];
    marker[..4].copy_from_slice(&std::process::id().to_le_bytes());
    marker[4..12].copy_from_slice(&NEXT.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    let marker_format = unsafe { RegisterClipboardFormatW(w!("Koett.DrawingOffer")) };
    if marker_format == 0 {
        return Err("Could not register clipboard ownership marker".into());
    }
    let mut prepared = formats
        .iter()
        .map(|(id, data)| Memory::new(data).map(|m| (*id, m)))
        .collect::<Result<Vec<_>, _>>()?;
    prepared.push((marker_format, Memory::new(&marker)?));
    let cloud = unsafe { RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")) };
    if cloud == 0 {
        return Err("Could not disable cloud clipboard upload".into());
    }
    prepared.push((cloud, Memory::new(&0u32.to_le_bytes())?));
    let (open, generation) = open_for_write(owner, expected)?;
    for (id, data) in prepared {
        data.give(id)?;
    }
    // Closing publishes the offer and lets Windows add synthesized formats.
    // Its sequence inside the transaction is not the published sequence.
    drop(open);
    Ok(Offer {
        owner,
        sequence: unsafe { GetClipboardSequenceNumber() },
        generation,
        marker,
    })
}

fn marker_matches(expected: [u8; 16]) -> bool {
    unsafe {
        let format = RegisterClipboardFormatW(w!("Koett.DrawingOffer"));
        let Ok(handle) = GetClipboardData(format) else {
            return false;
        };
        let handle = HGLOBAL(handle.0);
        if GlobalSize(handle) < expected.len() {
            return false;
        }
        let p = GlobalLock(handle).cast::<u8>();
        if p.is_null() {
            return false;
        }
        let same = std::slice::from_raw_parts(p, expected.len()) == expected;
        let _ = GlobalUnlock(handle);
        same
    }
}

pub(super) fn lab_bundle(owner: HWND, action: usize) -> Result<(), String> {
    LAB.with(|lab| {
        let mut state = lab.borrow_mut();
        if action == 1 {
            let (_, offer) = state.as_mut().ok_or("No drawing clipboard offer")?;
            *offer = offer.replace_with_text("M4 staged text")?;
        } else if action == 2 {
            let (bundle, offer) = state.as_mut().ok_or("No drawing clipboard bundle")?;
            *offer = bundle.copy(owner)?;
        } else if action == 0 {
            let image = Pixels::new(
                2,
                2,
                vec![
                    0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255,
                ],
            )?;
            let bundle = Bundle::new(&image, "M4 drawing fixture ÅÄÖ <tag> & text".into())?;
            let offer = bundle.copy(owner)?;
            *state = Some((bundle, offer));
        } else {
            return Err("Unknown drawing clipboard check".into());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn assert_cloud_upload_disabled() {
        unsafe {
            let id = RegisterClipboardFormatW(w!("CanUploadToCloudClipboard"));
            let handle = HGLOBAL(GetClipboardData(id).unwrap().0);
            let data = GlobalLock(handle).cast::<u32>();
            assert!(!data.is_null());
            assert_eq!(*data, 0);
            let _ = GlobalUnlock(handle);
            let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
            assert!(IsClipboardFormatAvailable(history).is_err());
        }
    }
    fn assert_hidden_from_history() {
        // Clipboard managers and Win+V history skip the drawing's short-lived offer.
        let exclude =
            unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
        assert!(unsafe { IsClipboardFormatAvailable(exclude) }.is_ok());
        let history = unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) };
        let handle = HGLOBAL(unsafe { GetClipboardData(history) }.unwrap().0);
        let data = unsafe { GlobalLock(handle) }.cast::<u32>();
        assert!(!data.is_null());
        assert_eq!(unsafe { *data }, 0);
        let _ = unsafe { GlobalUnlock(handle) };
    }

    // Shares the clipboard test's window so the cases cannot race one another.
    fn check_restore(owner: HWND, bundle: &Bundle) {
        let mut restore = Restorer::default();
        let now = Instant::now();
        let due = now + Duration::from_millis(500);
        assert!(
            restore.prepare_snapshot().snapshot.is_none(),
            "Koett copies disable cloud upload"
        );
        let seed = |text: &str| {
            unsafe { OpenClipboard(Some(owner)) }.unwrap();
            let _open = Open;
            unsafe { EmptyClipboard() }.unwrap();
            let (png, html) = image_formats().unwrap();
            Memory::new(&bundle.png).unwrap().give(png).unwrap();
            Memory::new(&bundle.html).unwrap().give(html).unwrap();
            Memory::new(&utf16(text).unwrap())
                .unwrap()
                .give(CF_UNICODETEXT.0.into())
                .unwrap();
        };
        let read_text = |offer: Offer| {
            unsafe { OpenClipboard(Some(owner)) }.unwrap();
            let _open = Open;
            render(CF_UNICODETEXT.0.into());
            offer.latest()
        };
        seed(&bundle.text);
        let first = text_offer(owner, "first", Some(&mut restore)).unwrap();
        assert!(restore.schedule(read_text(first), due));
        {
            unsafe { OpenClipboard(Some(owner)) }.unwrap();
            let _open = Open;
            assert_hidden_from_history();
        }
        restore.poll(now);
        assert_eq!(text(owner).as_deref(), Some("first"));
        let second = text_offer(owner, "second", Some(&mut restore)).unwrap();
        assert!(restore.schedule(read_text(second), due));
        restore.poll(due);
        assert_eq!(text(owner).as_deref(), Some(bundle.text.as_str()));
        for format in [image_formats().unwrap().0, image_formats().unwrap().1] {
            assert!(unsafe { IsClipboardFormatAvailable(format) }.is_ok());
        }
        let marker = unsafe { RegisterClipboardFormatW(w!("Koett.DrawingOffer")) };
        assert!(unsafe { IsClipboardFormatAvailable(marker) }.is_err());

        let offer = text_offer(owner, "temporary", Some(&mut restore)).unwrap();
        assert!(restore.schedule(read_text(offer), due));
        copy_text(owner, "new copy").unwrap();
        restore.poll(due);
        assert_eq!(text(owner).as_deref(), Some("new copy"));

        seed("new copy");
        let image = bundle.image_first(owner, Some(&mut restore)).unwrap();
        let staged = bundle.text_after(image).unwrap();
        {
            unsafe { OpenClipboard(Some(owner)) }.unwrap();
            let _open = Open;
            assert_hidden_from_history();
            render(CF_UNICODETEXT.0.into());
        }
        let rendered = rendered(staged, std::process::id()).0;
        assert!(restore.schedule(rendered, due));
        restore.poll(due);
        assert_eq!(text(owner).as_deref(), Some("new copy"));
        forget_delayed();

        // A remote read during the pre-paste delay must not prevent recovery
        // if sending the chord then fails.
        let image = bundle.image_first(owner, Some(&mut restore)).unwrap();
        {
            unsafe { OpenClipboard(Some(owner)) }.unwrap();
            let _open = Open;
            render(image_formats().unwrap().0);
        }
        image.verify().unwrap();
        restore.cancel();
        assert!(ensure_bundle(owner, bundle, Recovery::Offer(image)));
        forget_delayed();

        let failed = text_offer(owner, "failed paste", Some(&mut restore)).unwrap();
        restore.cancel();
        render_all(owner);
        assert!(!restore.schedule(failed.latest(), due));
        restore.poll(due);
        assert_eq!(text(owner).as_deref(), Some("failed paste"));
    }

    #[test]
    fn rendered_receipts_require_the_target_process() {
        let offer = Offer {
            owner: HWND::default(),
            sequence: 0,
            generation: None,
            marker: [1; 16],
        };
        let first = Instant::now();
        DELAYED.with(|slot| {
            *slot.borrow_mut() = Some(Delayed {
                offer,
                formats: vec![],
                reader: vec![(42, first)],
            });
        });
        let (_, read, requested) = rendered(offer, 7);
        assert_eq!(read, None);
        assert!(!requested);
        DELAYED.with(|slot| {
            slot.borrow_mut().as_mut().unwrap().reader.push((0, first));
        });
        let (_, read, requested) = rendered(offer, 7);
        assert_eq!(read, None);
        assert!(!requested);
        let target = first + Duration::from_millis(800);
        DELAYED.with(|slot| {
            slot.borrow_mut().as_mut().unwrap().reader.push((7, target));
        });
        let (_, read, requested) = rendered(offer, 7);
        assert_eq!(read, Some(target));
        assert!(requested);
        DELAYED.with(|slot| {
            slot.borrow_mut().as_mut().unwrap().reader.push((7, target));
        });
        assert_eq!(rendered(offer, 7).1, Some(target));
        forget_delayed();
    }
    #[test]
    fn native_bundle_round_trip_and_newer_copy_preservation() {
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let owner = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("Clipboard test"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let image = Pixels::new(1, 1, vec![0, 0, 255, 255]).unwrap();
        let bundle = Bundle::new(&image, "one ÅÄÖ <tag>".into()).unwrap();
        let offer = bundle.copy(owner).unwrap();
        unsafe { OpenClipboard(Some(owner)) }.unwrap();
        {
            let _open = Open;
            assert_cloud_upload_disabled();
            assert!(
                offer.current(),
                "published sequence={} current={} owner={:?} expected={:?} marker={}",
                offer.sequence,
                unsafe { GetClipboardSequenceNumber() },
                unsafe { GetClipboardOwner() },
                owner,
                marker_matches(offer.marker)
            );
            for format in [
                image_formats().unwrap().0,
                image_formats().unwrap().1,
                CF_DIBV5.0.into(),
                CF_UNICODETEXT.0.into(),
            ] {
                assert!(!unsafe { GetClipboardData(format) }.unwrap().is_invalid());
            }
        }
        check_restore(owner, &bundle);
        // The drawing goes first, then the text replaces it while Koett's offer is current.
        let image = bundle.image_first(owner, None).unwrap();
        assert!(unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.0.into()) }.is_err());
        unsafe { OpenClipboard(Some(owner)) }.unwrap();
        {
            let _open = Open;
            render(image_formats().unwrap().0);
            assert!(
                !unsafe { GetClipboardData(image_formats().unwrap().0) }
                    .unwrap()
                    .is_invalid()
            );
        }
        unsafe { OpenClipboard(Some(owner)) }.unwrap();
        {
            let _open = Open;
            assert_hidden_from_history();
        }
        let (image, image_read, requested) = rendered(image, std::process::id());
        assert!(image_read.is_none() && !requested);
        let text = bundle.text_after(image).unwrap();
        assert!(unsafe { IsClipboardFormatAvailable(image_formats().unwrap().0) }.is_err());
        unsafe { OpenClipboard(Some(owner)) }.unwrap();
        {
            let _open = Open;
            assert_cloud_upload_disabled();
            render(CF_UNICODETEXT.0.into());
            assert!(
                !unsafe { GetClipboardData(CF_UNICODETEXT.0.into()) }
                    .unwrap()
                    .is_invalid()
            );
        }
        let (text, read, _) = rendered(text, std::process::id());
        assert!(read.is_none());
        let combined = bundle.restore(text).unwrap();
        combined.verify().unwrap();
        for format in [
            image_formats().unwrap().0,
            image_formats().unwrap().1,
            CF_DIBV5.0.into(),
            CF_UNICODETEXT.0.into(),
        ] {
            assert!(unsafe { IsClipboardFormatAvailable(format) }.is_ok());
        }
        let image = bundle.image_first(owner, None).unwrap();
        let sequence = unsafe { GetClipboardSequenceNumber() };
        copy_text(owner, "new user copy").unwrap();
        assert!(bundle.restore(image).is_err());
        assert!(bundle.text_after(image).is_err());
        assert!(!ensure_bundle(owner, &bundle, Recovery::Offer(image)));
        assert!(!ensure_bundle(owner, &bundle, Recovery::Sequence(sequence)));
        assert!(!ensure_text(
            owner,
            "stale recovery",
            Recovery::Sequence(sequence)
        ));
        assert!(bundle.copy_if_unchanged(owner, sequence).is_err());
        assert!(copy_text_if_unchanged(owner, "stale recovery copy", sequence).is_err());
        assert!(
            offer
                .replace_with_text("must not replace user copy")
                .is_err()
        );
        unsafe { OpenClipboard(Some(owner)) }.unwrap();
        {
            let _open = Open;
            let handle = unsafe { GetClipboardData(CF_UNICODETEXT.0.into()) }.unwrap();
            let global = HGLOBAL(handle.0);
            let data = unsafe { GlobalLock(global) }.cast::<u16>();
            assert!(!data.is_null());
            let expected = "new user copy"
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>();
            assert_eq!(
                unsafe { std::slice::from_raw_parts(data, expected.len()) },
                expected
            );
            let _ = unsafe { GlobalUnlock(global) };
        }
        unsafe { DestroyWindow(owner) }.unwrap();
        unsafe { CoUninitialize() };
    }

    #[test]
    fn html_offsets_are_utf8_bytes_and_text_is_not_markup() {
        let bytes = html(&[1, 2, 3], "ÅÄÖ <tag> & \"text\"");
        let value = String::from_utf8(bytes.clone()).unwrap();
        let offset = |key: &str| {
            value
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .unwrap()
                .parse::<usize>()
                .unwrap()
        };
        let (a, b) = (offset("StartFragment:"), offset("EndFragment:"));
        let fragment = std::str::from_utf8(&bytes[a..b]).unwrap();
        assert!(fragment.contains("ÅÄÖ &lt;tag&gt; &amp; &quot;text&quot;"));
        assert!(fragment.contains("data:image/png;base64,AQID"));
        assert_eq!(offset("EndHTML:"), bytes.len() - 1);
        assert_eq!(&bytes[offset("StartHTML:")..][..15], b"<!doctype html>");
    }
    #[test]
    fn clipboard_text_is_exact_utf16_and_invalid_text_is_not_truncated() {
        assert_eq!(utf16("Å\n").unwrap(), [197, 0, 10, 0, 0, 0]);
        assert!(utf16("before\0after").is_err());
        assert!(Memory::new(&[]).is_err());
    }
}
