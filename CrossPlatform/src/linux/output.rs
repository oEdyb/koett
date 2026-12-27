use crate::settings::PasteShortcut;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

pub static WINDOW_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Longest wait for the target to read a pasted contact sheet.
pub const IMAGE_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);
/// Longest wait for the target to start reading pasted text. Without that read,
/// nothing was pasted, whatever the key events did.
pub const TEXT_READ_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
/// Minimum time the drawing stays on the clipboard after its pipe write closes,
/// before Koett switches the clipboard offer to text.
pub const AFTER_IMAGE_READ: std::time::Duration = std::time::Duration::from_millis(150);
/// Minimum gap from the target finishing its drawing read to posting the text paste key.
/// Contact sheets are capped at 2000 px, T3 Code's re-encode threshold, so it only reads
/// the file header and makes a thumbnail; 250 ms leaves headroom without stalling delivery.
pub const DRAWING_SETTLE: std::time::Duration = std::time::Duration::from_millis(250);
/// Keep the previous bounded fallback when the target never requests PNG.
const UNKNOWN_IMAGE_READ_WAIT: std::time::Duration = std::time::Duration::from_millis(700);
/// Another app replaced Koett's offer with different content just before the key.
pub const CLIPBOARD_TAKEN: &str = "Another app copied something just before the paste";
const TEXT_MIMES: &[&str] = &["text/plain;charset=utf-8", "text/plain"];

// Only Koett's own, active exclusive layers authorize an underlying-window capture.
static KEYBOARD_LAYERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<usize, (bool, bool)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
pub(super) fn track_layer_keyboard(window: &gtk4::Window, requested: bool) {
    use gtk4::prelude::*;
    let token = window.as_ptr() as usize;
    let new = KEYBOARD_LAYERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(token, (requested, window.is_active()))
        .is_none();
    if new {
        window.connect_is_active_notify(move |window| {
            if let Some(value) = KEYBOARD_LAYERS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&token)
            {
                value.1 = window.is_active();
            }
        });
        window.connect_unrealize(move |_| {
            KEYBOARD_LAYERS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&token);
        });
    }
}
fn own_layer_active() -> bool {
    KEYBOARD_LAYERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|(requested, active)| *requested && *active)
}
fn workspace_target(value: &serde_json::Value) -> Option<u32> {
    value
        .as_array()?
        .iter()
        .find(|w| w["is_focused"] == true)?
        .get("active_window_id")?
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
}
fn bounded_json(
    mut child: std::process::Child,
    wait: std::time::Duration,
) -> Option<serde_json::Value> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut bytes = Vec::new();
                child
                    .stdout
                    .take()?
                    .take(64 * 1024)
                    .read_to_end(&mut bytes)
                    .ok()?;
                return serde_json::from_slice(&bytes).ok();
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(3))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
pub(crate) fn niri_json(request: &'static str) -> Option<serde_json::Value> {
    let child = Command::new("niri")
        .args(["msg", "-j", request])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let value = bounded_json(child, std::time::Duration::from_millis(200));
    if value.is_none() {
        let mut trace = DeliveryStep::new("focus_query", "niri", 0);
        trace.finish(false);
        trace.reason = "query_failed";
    }
    value
}
pub(super) fn keyboard_layout_group() -> Option<u32> {
    niri_json("keyboard-layouts")?["current_idx"]
        .as_u64()
        .and_then(|index| u32::try_from(index).ok())
}
fn underlying_window() -> Option<u32> {
    std::env::var_os("NIRI_SOCKET")?;
    workspace_target(&niri_json("workspaces")?)
}
/// The focused window outside Koett. Niri also gives its title; GNOME and KWin do not.
pub(crate) struct FocusedWindow {
    pub id: Option<u32>,
    pub app_id: String,
    pub title: Option<String>,
}
pub(crate) fn focused_window_info() -> Option<FocusedWindow> {
    if std::env::var_os("NIRI_SOCKET").is_none() {
        let focused = if super::gnome_focus::desktop() {
            super::gnome_focus::focused()
        } else {
            super::kwin_focus::focused()
        };
        return focused.map(|(id, app_id)| FocusedWindow {
            id: Some(id),
            app_id,
            title: None,
        });
    }
    let value = niri_json("focused-window")?;
    let app_id = value["app_id"].as_str().unwrap_or_default();
    if value["pid"].as_u64() == Some(u64::from(std::process::id())) || app_id == super::APP_ID {
        return None;
    }
    Some(FocusedWindow {
        id: value["id"].as_u64().and_then(|id| u32::try_from(id).ok()),
        app_id: app_id.to_owned(),
        title: value["title"].as_str().map(ToOwned::to_owned),
    })
}
pub fn focused_identity() -> Option<(u32, String)> {
    let window = focused_window_info()?;
    Some((window.id?, window.app_id))
}
pub(super) fn target_app_id(target: Option<u32>) -> Option<String> {
    let (focused, app) = focused_identity()?;
    (target == Some(focused)).then_some(app)
}
pub fn focused_window() -> Option<u32> {
    focused_identity().map(|(id, _)| id)
}
/// Pastes text; when `earliest_post` is in the future, waits the remainder right before the
/// final focus/clipboard check and paste key so `prepare_paste` and virtual keyboard setup
/// overlap with the drawing settle window instead of stacking on top of it.
pub fn deliver(
    text: &str,
    target: Option<u32>,
    shortcut: PasteShortcut,
    earliest_post: Option<std::time::Instant>,
) -> Result<(), String> {
    deliver_tracked(
        text,
        target,
        shortcut,
        earliest_post,
        super::clipboard_owner::Payload::tracked_text(text),
    )
}

pub(super) fn deliver_tracked(
    text: &str,
    target: Option<u32>,
    shortcut: PasteShortcut,
    earliest_post: Option<std::time::Instant>,
    (payload, read): (
        super::clipboard_owner::Payload,
        super::clipboard_owner::ImageRead,
    ),
) -> Result<(), String> {
    let mut trace = DeliveryStep::new("text", "fallback", text.len());
    // Koett serves the text itself, so it can see whether the target reads it.
    let read = match super::clipboard_owner::offer(payload) {
        Ok(()) => Some(read),
        Err(error) => {
            eprintln!("Clipboard owner unavailable, copying without paste evidence: {error}");
            copy_with_wl_copy(text)?;
            None
        }
    };
    trace.prepare_paste(target)?;
    let tracked = std::cell::Cell::new(match &read {
        Some(_) => trace.keep_owned(TEXT_MIMES, text.as_bytes())?,
        None => false,
    });
    let mut posted = None;
    trace.send_fallback_tracked(
        shortcut,
        earliest_post,
        |trace| {
            if earliest_post.is_some()
                && tracked.get()
                && !trace.keep_owned(TEXT_MIMES, text.as_bytes())?
            {
                tracked.set(false);
            }
            Ok(())
        },
        || {
            if tracked.get()
                && let Some(read) = &read
            {
                read.arm();
            }
            posted = Some(std::time::Instant::now());
        },
    )?;
    // Electron can take Ctrl+V and paste nothing: only a clipboard read after the key counts.
    let read = tracked.get().then_some(read.as_ref()).flatten();
    let read_started = match (read, posted) {
        (Some(read), Some(posted)) => read.wait_started(posted, TEXT_READ_WAIT),
        _ => false,
    };
    trace.read_checked(read.is_some(), read_started)
}

fn copy_with_wl_copy(text: &str) -> Result<(), String> {
    let mut copy = Command::new("wl-copy")
        .args(["--type", "text/plain;charset=utf-8"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Copy failed: {e}"))?;
    copy.stdin
        .take()
        .ok_or("Clipboard input unavailable")?
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    if !copy.wait().map_err(|e| e.to_string())?.success() {
        return Err("Copy failed; recover from History".into());
    }
    Ok(())
}

/// Outcome of pasting a contact sheet on Wayland.
pub struct ImageDelivery {
    pub result: Result<(), String>,
    /// The keyboard backend confirmed sending the paste chord.
    pub posted: bool,
    pub read_started: bool,
    /// When the full PNG pipe write completed; `None` if untracked or timed out.
    pub completed_at: Option<std::time::Instant>,
}

/// Pastes the contact sheet with Ctrl+V; image paste never uses the terminal
/// text chord (terminal agents read the image themselves on Ctrl+V).
/// Also says whether the target started reading the drawing, even when the transfer then
/// timed out: such a target may still be attaching it.
pub fn deliver_image(png: &[u8], target: Option<u32>) -> ImageDelivery {
    let mut posted = false;
    let mut started = false;
    let mut completed_at = None;
    let result = deliver_image_tracked(png, target, &mut posted, &mut started, &mut completed_at);
    ImageDelivery {
        result,
        posted,
        read_started: started,
        completed_at,
    }
}

fn deliver_image_tracked(
    png: &[u8],
    target: Option<u32>,
    posted: &mut bool,
    started: &mut bool,
    completed_at: &mut Option<std::time::Instant>,
) -> Result<(), String> {
    let mut trace = DeliveryStep::new("image", "fallback", png.len());
    let (payload, read) = super::clipboard_owner::Payload::tracked_image(png);
    super::clipboard_owner::offer(payload)?;
    trace.prepare_paste(target)?;
    let chord = trace.image_chord(target)?;
    let tracked = trace.keep_owned(&["image/png"], png)?;
    let mut armed_at = None;
    let sent = trace.send_fallback_tracked(
        chord,
        None,
        |_| Ok(()),
        || {
            read.arm();
            armed_at = Some(std::time::Instant::now());
        },
    );
    // A key release may fail after the target has already requested the image.
    *started = read.started() || (!tracked && armed_at.is_some());
    sent?;
    let armed_at = armed_at.ok_or("Image paste was not posted")?;
    *posted = true;
    if !tracked {
        // Another app serves the drawing, so its read can't be seen. The target may be
        // attaching it, so the text still waits out the settle.
        *started = true;
        trace.outcome = "unconfirmed";
        trace.log("image_wait_end");
        return Err("The drawing's paste couldn't be confirmed".into());
    }
    trace.log("image_wait_begin");
    let complete = read.wait(armed_at, UNKNOWN_IMAGE_READ_WAIT, IMAGE_READ_TIMEOUT);
    *started = read.started();
    if !complete && *started {
        trace.finish(false);
        trace.reason = "image_transfer_timeout";
        trace.log("image_wait_end");
        return Err("Image transfer did not complete; use Paste or Copy".into());
    }
    if !complete {
        // A copy during the read wait wins too. A manager serving the same
        // image may have received a request we cannot observe.
        *started = !trace.keep_owned(&["image/png"], png)?;
        return trace.image_unread();
    }
    *completed_at = Some(std::time::Instant::now());
    trace.reason = "image_transfer_complete";
    trace.log("image_wait_end");
    Ok(())
}

pub(super) fn paste_keysyms(shortcut: PasteShortcut) -> &'static [u32] {
    match shortcut {
        PasteShortcut::CtrlV => &[xkeysym::key::Control_L, xkeysym::key::v],
        PasteShortcut::CtrlShiftV => &[
            xkeysym::key::Control_L,
            xkeysym::key::Shift_L,
            xkeysym::key::v,
        ],
    }
}

fn wtype_arguments(shortcut: PasteShortcut) -> &'static [&'static str] {
    match shortcut {
        PasteShortcut::CtrlV => &["-M", "ctrl", "-P", "v", "-p", "v", "-m", "ctrl"],
        PasteShortcut::CtrlShiftV => &[
            "-M", "ctrl", "-M", "shift", "-P", "v", "-p", "v", "-m", "shift", "-m", "ctrl",
        ],
    }
}

/// Explicit recovery Paste binds the current external window when the action executes.
pub const PASTE_NOW: u32 = u32::MAX;

// Queued requests retain even a missing target. Both drawing gates share one window.
pub(super) fn retry_target(
    queued: Option<Option<u32>>,
    drawing: bool,
    capture: impl FnOnce() -> Option<u32>,
) -> Option<u32> {
    match queued {
        Some(target) => target,
        None if drawing => capture(),
        None => return Some(PASTE_NOW),
    }
    .filter(|id| *id != PASTE_NOW)
}

fn captured_target(
    focused: Option<u32>,
    own_window: bool,
    own_layer: bool,
    underlying: Option<u32>,
) -> Option<u32> {
    if own_window {
        None
    } else {
        focused.or_else(|| own_layer.then_some(underlying).flatten())
    }
}
pub fn capture_target() -> Option<u32> {
    let own = WINDOW_ACTIVE.load(Ordering::Acquire);
    let focused = if own { None } else { focused_window() };
    let layer = own_layer_active();
    let underlying = if !own && focused.is_none() && layer {
        underlying_window()
    } else {
        None
    };
    let target = captured_target(focused, own, layer, underlying);
    let mut trace = DeliveryStep::new("capture", "focus", 0);
    trace.expected = target;
    trace.observed = focused;
    trace.finish(target.is_some());
    trace.reason = if own {
        "koett_active"
    } else if focused.is_none() && target.is_some() {
        "overlay_target"
    } else if target.is_some() {
        "target_captured"
    } else {
        "focus_unavailable"
    };
    // Only a known Koett keyboard layer can authorize the workspace fallback.
    target
}

const PASTE_WAIT: std::time::Duration = std::time::Duration::from_millis(2000);
const PASTE_SETTLE: std::time::Duration = std::time::Duration::from_millis(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sample {
    focused: Option<u32>,
    own_window: bool,
    modifiers: Option<u8>,
}
fn post_refusal(expected: Option<u32>, sample: Sample) -> Option<&'static str> {
    if sample.own_window || expected.is_none() || sample.focused != expected {
        Some("focus_changed_before_post")
    } else if sample.modifiers.is_some_and(|mask| mask != 0) {
        Some("modifiers_held_before_post")
    } else {
        None
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Wait(&'static str),
    Refuse(&'static str),
    Post,
}
struct PasteGate {
    expected: Option<u32>,
    explicit: bool,
    stable: Option<std::time::Duration>,
}
impl PasteGate {
    fn new(target: Option<u32>) -> Self {
        Self {
            expected: target.filter(|id| *id != PASTE_NOW),
            explicit: target == Some(PASTE_NOW),
            stable: None,
        }
    }
    fn observe(&mut self, sample: Sample, elapsed: std::time::Duration) -> Decision {
        if self.expected.is_none() && !self.explicit {
            return Decision::Refuse("target_missing");
        }
        let waiting = if sample.own_window {
            Some("koett_active")
        } else if sample.focused.is_none() {
            Some("focus_unavailable")
        } else {
            None
        };
        if let Some(reason) = waiting {
            self.stable = None;
            return Decision::Wait(reason);
        }
        if self.expected.is_none() {
            self.expected = sample.focused;
        }
        if sample.focused != self.expected {
            self.stable = None;
            return Decision::Refuse("focus_changed");
        }
        if sample.modifiers.is_some_and(|mask| mask != 0) {
            self.stable = None;
            return Decision::Wait("modifiers_held");
        }
        match self.stable {
            Some(since) if elapsed.saturating_sub(since) >= PASTE_SETTLE => Decision::Post,
            Some(_) => Decision::Wait("settling"),
            None => {
                self.stable = Some(elapsed);
                Decision::Wait("settling")
            }
        }
    }
}

fn modifier_mask(keys: &mut super::sketch::keys::Keyboards) -> Option<u8> {
    let value = keys.modifiers();
    let mask = u8::from(value.shift)
        | u8::from(value.control) << 1
        | u8::from(value.alt) << 2
        | u8::from(value.meta) << 3;
    if mask != 0 {
        Some(mask)
    } else if keys.is_empty() || keys.unreadable() != 0 {
        None
    } else {
        Some(0)
    }
}

fn gnome_paste_sample(snapshot: Option<super::gnome_focus::Snapshot>, own_window: bool) -> Sample {
    Sample {
        focused: snapshot.as_ref().map(|value| value.0),
        own_window,
        // An old/unavailable extension cannot certify released modifiers.
        modifiers: Some(snapshot.and_then(|value| value.2).unwrap_or(u8::MAX)),
    }
}

fn paste_sample(keyboards: Option<&mut super::sketch::keys::Keyboards>) -> Sample {
    let own_window = WINDOW_ACTIVE.load(Ordering::Acquire) || own_layer_active();
    if super::gnome_focus::desktop() && std::env::var_os("NIRI_SOCKET").is_none() {
        return gnome_paste_sample(super::gnome_focus::sample(), own_window);
    }
    Sample {
        focused: focused_window(),
        own_window,
        modifiers: keyboards.and_then(modifier_mask),
    }
}

/// Payload-free diagnostics: a post is logged once immediately before a paste key.
pub(super) struct DeliveryStep {
    id: u64,
    kind: &'static str,
    backend: &'static str,
    bytes: usize,
    outcome: &'static str,
    reason: &'static str,
    expected: Option<u32>,
    observed: Option<u32>,
    modifiers: Option<u8>,
    exit_code: Option<i32>,
    native_key: Option<u32>,
    native_mask: Option<u32>,
}
impl DeliveryStep {
    pub fn new(kind: &'static str, backend: &'static str, bytes: usize) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let value = Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            kind,
            backend,
            bytes,
            outcome: "pending",
            reason: "clipboard_pending",
            expected: None,
            observed: None,
            modifiers: None,
            exit_code: None,
            native_key: None,
            native_mask: None,
        };
        value.log("begin");
        value
    }
    fn log(&self, event: &str) {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let line = format!(
            "delivery_step pid={} id={} kind={} backend={} attempt=1 bytes={} event={} outcome={} reason={} expected={:?} observed={:?} modifiers={:?} exit_code={:?} native_key={:?} native_mask={:?} timestamp_ms={timestamp}",
            std::process::id(),
            self.id,
            self.kind,
            self.backend,
            self.bytes,
            event,
            self.outcome,
            self.reason,
            self.expected,
            self.observed,
            self.modifiers,
            self.exit_code,
            self.native_key,
            self.native_mask
        );
        eprintln!("{line}");
        persist_delivery_metadata(&line);
    }
    pub fn prepare_paste(&mut self, target: Option<u32>) -> Result<(), String> {
        let mut gate = PasteGate::new(target);
        // Read modifier state only, never key events; close devices after this bounded gate.
        let mut keyboards = super::sketch::keys::Keyboards::open().ok();
        let started = std::time::Instant::now();
        loop {
            let sample = paste_sample(keyboards.as_mut());
            self.expected = gate.expected;
            self.observed = sample.focused;
            self.modifiers = sample.modifiers;
            match gate.observe(sample, started.elapsed()) {
                Decision::Post => {
                    self.expected = gate.expected;
                    self.reason = "guard_passed";
                    self.log("guard_ready");
                    return Ok(());
                }
                Decision::Refuse(reason) => {
                    self.reason = reason;
                    self.outcome = "refused";
                    self.log("guard_refused");
                    return Err("Not pasted · saved. Use Paste or Copy".into());
                }
                Decision::Wait(reason) => {
                    self.reason = reason;
                    if started.elapsed() >= PASTE_WAIT {
                        self.outcome = "refused";
                        self.log("guard_timeout");
                        return Err("Not pasted · saved. Use Paste or Copy".into());
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    pub fn image_chord(&mut self, target: Option<u32>) -> Result<PasteShortcut, String> {
        super::image_paste::for_target(target).inspect_err(|_| {
            self.reason = "image_chord_focus";
            self.outcome = "refused";
        })
    }
    pub fn post(&mut self) -> Result<(), String> {
        let mut keyboards = super::sketch::keys::Keyboards::open().ok();
        let sample = paste_sample(keyboards.as_mut());
        self.observed = sample.focused;
        self.modifiers = sample.modifiers;
        if let Some(reason) = post_refusal(self.expected, sample) {
            self.reason = reason;
            self.outcome = "refused";
            self.log("guard_refused");
            return Err("Not pasted · saved. Use Paste or Copy".into());
        }
        self.log("paste_post");
        Ok(())
    }
    fn send_fallback_tracked(
        &mut self,
        shortcut: PasteShortcut,
        earliest_post: Option<std::time::Instant>,
        mut check_before_post: impl FnMut(&mut Self) -> Result<(), String>,
        before_post: impl FnOnce(),
    ) -> Result<(), String> {
        let wait_until = |earliest: Option<std::time::Instant>| {
            if let Some(at) = earliest {
                let remaining = at.saturating_duration_since(std::time::Instant::now());
                if !remaining.is_zero() {
                    std::thread::sleep(remaining);
                }
            }
        };
        if std::env::var_os("NIRI_SOCKET").is_some() {
            self.reason = "native_keyboard_setup";
            let result = super::native_keyboard::paste(shortcut, |key, mask| {
                self.native_key = Some(key);
                self.native_mask = Some(mask);
                wait_until(earliest_post);
                check_before_post(self)?;
                self.post()?;
                before_post();
                Ok(())
            });
            if self.outcome != "refused" {
                self.finish(result.is_ok());
                self.reason = if result.is_ok() {
                    "key_posted_native"
                } else {
                    "native_keyboard_error"
                };
            }
            return result;
        }
        wait_until(earliest_post);
        check_before_post(self)?;
        self.post()?;
        before_post();
        match Command::new("wtype")
            .args(wtype_arguments(shortcut))
            .status()
        {
            Ok(status) => {
                self.exit_code = status.code();
                self.finish(status.success());
                if status.success() {
                    self.reason = "key_posted";
                    Ok(())
                } else {
                    self.reason = "wtype_exit";
                    Err("Not pasted · saved. Virtual keyboard failed".into())
                }
            }
            Err(error) => {
                self.finish(false);
                self.reason = "wtype_spawn";
                Err(format!(
                    "Not pasted · saved. Could not run virtual keyboard: {error}"
                ))
            }
        }
    }
    /// Right before the key: whether the paste would insert what Koett offered. Returns
    /// whether Koett still serves it, so the target's read can be seen. When another app
    /// took the clipboard, the key still goes if it serves the same bytes (a manager such
    /// as wl-clip-persist), but a different copy is newer and wins: no key.
    pub fn keep_owned(&mut self, mimes: &[&str], bytes: &[u8]) -> Result<bool, String> {
        if super::clipboard_owner::owned() {
            return Ok(true);
        }
        if mimes
            .iter()
            .any(|mime| super::clipboard_owner::clipboard_holds(mime, bytes))
        {
            self.reason = "clipboard_mirrored";
            self.log("clipboard_mirrored");
            return Ok(false);
        }
        self.outcome = "refused";
        self.reason = "clipboard_taken";
        self.log("clipboard_taken");
        Err(CLIPBOARD_TAKEN.into())
    }
    /// Records whether the target read the clipboard after the key, and turns a
    /// paste without that evidence into an error.
    /// No read at all after the drawing's key: the target didn't take it (a terminal or a
    /// plain text field), so the drawing doesn't count as pasted.
    pub fn image_unread(&mut self) -> Result<(), String> {
        self.outcome = "unconfirmed";
        self.reason = "no_image_read";
        self.log("image_wait_end");
        Err("The app didn't take the drawing".into())
    }
    pub fn read_checked(&mut self, tracked: bool, read: bool) -> Result<(), String> {
        self.reason = match (tracked, read) {
            (_, true) => "target_read",
            (true, false) => "no_clipboard_read",
            (false, false) => "paste_unconfirmed",
        };
        if !read {
            self.outcome = "unconfirmed";
        }
        self.log("read_check");
        if read {
            Ok(())
        } else {
            Err("The app didn't take the paste".into())
        }
    }
    pub fn finish(&mut self, ok: bool) {
        self.outcome = if ok { "ok" } else { "failed" };
        if !ok {
            self.reason = "backend_error";
        }
    }
}
impl Drop for DeliveryStep {
    fn drop(&mut self) {
        if self.outcome == "pending" {
            self.outcome = "aborted";
        }
        self.log("end");
    }
}

fn persist_delivery_metadata(line: &str) {
    #[cfg(test)]
    if std::env::var_os("AGENT_LAB_RUNTIME").is_none() {
        return;
    }
    if let Some(base) = directories::BaseDirs::new() {
        let folder = base
            .state_dir()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| base.home_dir().join(".local/state"))
            .join("koett");
        let _ = write_delivery_metadata(&folder, line);
    }
}
fn write_delivery_metadata(folder: &std::path::Path, line: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK
        .lock()
        .map_err(|_| std::io::Error::other("delivery log lock"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let path = folder.join("delivery.log");
    if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.len() > 256 * 1024) {
        std::fs::rename(&path, folder.join("delivery.previous.log"))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    writeln!(file, "{line}")
}

#[cfg(test)]
#[path = "output/target_tests.rs"]
mod target_tests;
