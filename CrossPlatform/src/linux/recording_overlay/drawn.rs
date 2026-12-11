//! The pill drawn by `koett-window pill`, a process of its own.
//!
//! It only draws. Each tick it gets what to show as one JSON line when that changed,
//! and its presses come back the same way and go through the GTK pill's own buttons.
//! The GTK pill takes over the moment it fails, stalls or is missing, and hands back
//! only between two showings.
mod told;
use super::super::child::ChildGroup;
use super::super::meeting_confirm::Choice;
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use told::{Button, Look, Said, Told};

/// A pill told to show or hide has this long to do it.
const DONE_WITHIN: Duration = Duration::from_millis(1_500);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(300);
/// About a second of lines: a pill that stops reading is noticed that soon.
const PIPE: i32 = 4096;

struct Running {
    _child: ChildGroup,
    pipe: ChildStdin,
    said: Receiver<Said>,
    ready: bool,
    hovered: bool,
    told: Told,
    on_screen: bool,
    /// Told to show or hide at that time, and not done yet.
    owes: Option<(bool, Instant)>,
}

impl Running {
    fn start(program: &std::path::Path) -> std::io::Result<Self> {
        let mut command = Command::new(program);
        command
            .arg("pill")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = ChildGroup::spawn_parent_bound(&mut command)?;
        let missing = || std::io::Error::other("the pill has no pipes");
        let pipe = child.take_stdin().ok_or_else(missing)?;
        let output = child.take_stdout().ok_or_else(missing)?;
        let fd = pipe.as_raw_fd();
        // SAFETY: a live pipe this process owns.
        unsafe {
            libc::fcntl(fd, libc::F_SETPIPE_SZ, PIPE);
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        let (tell, said) = channel();
        std::thread::Builder::new()
            .name("koett-pill".into())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    match serde_json::from_str(&line) {
                        Ok(said) => {
                            if tell.send(said).is_err() {
                                break;
                            }
                        }
                        Err(error) => eprintln!("Pill said something unknown: {error}"),
                    }
                }
            })?;
        Ok(Self {
            _child: child,
            pipe,
            said,
            ready: false,
            hovered: false,
            told: Told::hidden(),
            on_screen: false,
            owes: None,
        })
    }

    /// Never waits: a full pipe or half a line means the pill is stuck.
    fn tell(&mut self, told: Told) -> Result<(), String> {
        if told == self.told {
            return Ok(());
        }
        let mut line = serde_json::to_vec(&told).map_err(|error| error.to_string())?;
        line.push(b'\n');
        match self.pipe.write(&line) {
            Ok(written) if written == line.len() => {
                self.told = told;
                Ok(())
            }
            Ok(_) => Err("it stopped reading".into()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// What it said since the last tick that concerns the engine.
    fn listen(&mut self) -> Result<Vec<Said>, String> {
        let mut rest = Vec::new();
        loop {
            match self.said.try_recv() {
                Ok(Said::Ready(ready)) => self.ready = ready,
                Ok(Said::Shown(shown)) => {
                    self.on_screen = shown;
                    self.owes.take_if(|(owed, _)| *owed == shown);
                }
                Ok(Said::Hover(hovered)) => self.hovered = hovered,
                Ok(Said::Failed(true)) => return Err("it cannot show".into()),
                Ok(Said::Press(id)) if !self.offers(&id) => {}
                Ok(said) => rest.push(said),
                Err(TryRecvError::Empty) => return Ok(rest),
                // What it said last still counts; the next tick finds it gone.
                Err(TryRecvError::Disconnected) if !rest.is_empty() => return Ok(rest),
                Err(TryRecvError::Disconnected) => return Err("it ended".into()),
            }
        }
    }

    /// A press counts only on a button that is still there.
    fn offers(&self, id: &str) -> bool {
        let mut buttons = self.told.lane.iter().chain(&self.told.inside);
        buttons.any(|button| button.id == id && !button.waiting)
    }
}

/// Killing waits for the process to go, which a stuck graphics driver can hold up.
fn end(running: Running) {
    std::thread::spawn(move || drop(running));
}

#[derive(Default)]
pub(super) struct Drawn {
    program: Option<PathBuf>,
    pub(super) glow: std::cell::Cell<bool>,
    running: RefCell<Option<Running>>,
    visible: std::cell::Cell<bool>,
    driving: std::cell::Cell<bool>,
    failures: std::cell::Cell<u32>,
    retry_at: std::cell::Cell<Option<Instant>>,
    copying: RefCell<Option<Receiver<Result<(), String>>>>,
    /// The last phrase heard, and whether the screen was private when it came.
    heard: RefCell<(String, bool)>,
}

impl Drawn {
    /// Only layer-shell desktops: elsewhere the GTK pill goes through the desktop itself.
    pub(super) fn new(layer_shell: bool) -> Self {
        let named = std::env::var_os("KOETT_WINDOW").map(PathBuf::from);
        let beside = || Some(std::env::current_exe().ok()?.with_file_name("koett-window"));
        let program = named
            .or_else(beside)
            .filter(|path| layer_shell && path.is_file());
        Self {
            program,
            ..Self::default()
        }
    }

    pub(super) fn driving(&self) -> bool {
        self.driving.get()
    }

    pub(super) fn hovered(&self) -> bool {
        self.driving()
            && self
                .running
                .borrow()
                .as_ref()
                .is_some_and(|run| run.hovered)
    }

    /// Ends it, and starts a new one on the next tick. The screens are read at its start.
    pub(super) fn restart(&self) {
        self.driving.set(false);
        self.retry_at.set(None);
        if let Some(running) = self.running.take() {
            end(running);
        }
    }

    /// The last phrase heard, kept off the pill while the screen is being shared.
    fn said(&self) -> String {
        let phrase = crate::transcription::heard();
        let mut heard = self.heard.borrow_mut();
        if heard.0 != phrase {
            let private = phrase.is_empty() || !screen_shared();
            *heard = (phrase, private);
        }
        if heard.1 {
            heard.0.clone()
        } else {
            String::new()
        }
    }

    fn fail(&self, error: &str) {
        eprintln!("Pill failed, using the plain one: {error}");
        self.restart();
        let wait = FIRST_RETRY * 2_u32.pow(self.failures.get().min(8));
        self.failures.set(self.failures.get() + 1);
        self.retry_at
            .set(Some(Instant::now() + wait.min(LAST_RETRY)));
    }

    fn start(&self) {
        let due = self.retry_at.get().is_none_or(|at| Instant::now() >= at);
        let Some(program) = self.program.as_ref().filter(|_| due) else {
            return;
        };
        if self.running.borrow().is_some() {
            return;
        }
        match Running::start(program) {
            Ok(running) => *self.running.borrow_mut() = Some(running),
            Err(error) => self.fail(&error.to_string()),
        }
    }

    fn listen(&self) -> Vec<Said> {
        let said = self.running.borrow_mut().as_mut().map(Running::listen);
        match said {
            Some(Ok(said)) => said,
            Some(Err(error)) => {
                self.fail(&error);
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    /// Shows this; false when the GTK pill has to.
    fn show(&self, told: Told) -> bool {
        self.start();
        let visible = told.phase != Look::Hidden;
        let was = self.visible.replace(visible);
        let (appears, disappears) = (!was && visible, was && !visible);
        let result = match self.running.borrow_mut().as_mut() {
            None => Ok(false),
            Some(run) => {
                if appears {
                    run.owes = run.ready.then(|| (true, Instant::now()));
                    self.driving.set(run.ready);
                } else if disappears {
                    let still_up = run.on_screen || run.owes.is_some();
                    run.owes = still_up.then(|| (false, Instant::now()));
                    self.driving.set(false);
                }
                let told = if self.driving() { told } else { Told::hidden() };
                let late = |(_, at): (bool, Instant)| at.elapsed() >= DONE_WITHIN;
                if run.owes.is_some_and(late) {
                    Err("it did not do as told".to_string())
                } else {
                    run.tell(told).map(|()| run.owes.is_none())
                }
            }
        };
        match result {
            Ok(seen) => {
                if seen && self.driving() {
                    self.failures.set(0);
                }
            }
            Err(error) => self.fail(&error),
        }
        self.driving()
    }
}

/// niri lists every screen cast; elsewhere there is no way to ask, so words show.
fn screen_shared() -> bool {
    if std::env::var_os("NIRI_SOCKET").is_none() {
        return false;
    }
    let output = std::process::Command::new("niri")
        .args(["msg", "--json", "casts"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let casts = serde_json::from_slice::<serde_json::Value>(&output.stdout);
            !matches!(casts, Ok(serde_json::Value::Array(list)) if list.is_empty())
        }
        _ => true,
    }
}

fn button(id: &'static str, label: &'static str) -> Button {
    Button {
        id,
        label,
        hover: false,
        waiting: false,
        strong: false,
    }
}

const CHOICES: [&str; 3] = ["finish", "no_transcript", "continue"];

/// The buttons over the pill, and the ones in it.
fn buttons(phase: Phase, noted: bool, armed: bool) -> (Vec<Button>, Vec<Button>) {
    let hover = |id, label| Button {
        hover: true,
        ..button(id, label)
    };
    match phase {
        Phase::Recording | Phase::Transcribing => (vec![hover("cancel", "Cancel")], vec![]),
        Phase::Meeting => (vec![hover("stop", "Stop")], vec![]),
        Phase::MeetingConfirm => {
            let choices = Choice::ROW.iter().zip(CHOICES);
            let row = choices.map(|(choice, id)| Button {
                waiting: *choice != Choice::Continue && !armed,
                strong: *choice == Choice::Finish,
                ..button(id, meeting::label(*choice))
            });
            (row.collect(), vec![])
        }
        Phase::Recovery => (
            vec![],
            vec![button("paste", "Paste"), button("copy", "Copy")],
        ),
        Phase::Media => (vec![], vec![button("copy", "Copy")]),
        Phase::Done if !noted => (vec![], vec![button("copy", "Copy")]),
        _ => (vec![], vec![]),
    }
}

fn look(phase: Phase, noted: bool, copy_failed: bool, text: &str) -> Look {
    match phase {
        Phase::Hidden => Look::Hidden,
        Phase::Recording | Phase::Meeting | Phase::MeetingConfirm => Look::Live,
        Phase::Transcribing => Look::Wait,
        Phase::MeetingSaving => Look::Still,
        Phase::Recovery => Look::Problem,
        Phase::Done if copy_failed && !noted => Look::Problem,
        Phase::Done if !noted => Look::Words,
        Phase::Media => Look::Words,
        // The short rows of `error_row`.
        Phase::Message if text.ends_with("failed") || text.contains("couldn't") => Look::Problem,
        Phase::Done | Phase::Message => Look::Note,
    }
}

impl RecordingOverlay {
    /// Takes the drawn pill's presses, before anything they answer can change.
    pub(super) fn hear_drawn(&self) {
        self.finish_copy();
        for said in self.drawn.listen() {
            match said {
                Said::Press(id) => self.press_drawn(&id),
                Said::Moved(true) => saved::forget(),
                _ => {}
            }
        }
        if self.drawn.driving() {
            self.state.borrow_mut().hovered = self.drawn.hovered();
        }
    }

    fn press_drawn(&self, id: &str) {
        match id {
            "cancel" => self.cancel.emit_clicked(),
            "stop" => self.stop.emit_clicked(),
            "paste" => self.paste.emit_clicked(),
            "copy" => self.copy_drawn(),
            _ => {
                let chosen = CHOICES.iter().position(|choice| *choice == id);
                if let Some(button) = chosen.and_then(|index| self.confirm.get(index)) {
                    button.emit_clicked();
                }
            }
        }
    }

    /// GTK may only copy after a press in its own window, so this goes the way a
    /// dictation reaches the clipboard.
    fn copy_drawn(&self) {
        use super::super::clipboard_owner::{Payload, offer};
        let latest = self.latest.borrow();
        let Some(text) = latest.as_ref() else {
            return;
        };
        let payload = match super::super::feedback::sketch_for(text) {
            Some(png) => Payload::bundle(&png, text),
            None => Payload::text(text),
        };
        // Taking the clipboard can wait two seconds for the desktop.
        let (tell, copied) = channel();
        std::thread::spawn(move || {
            let _ = tell.send(offer(payload));
        });
        self.drawn.copying.replace(Some(copied));
    }

    fn finish_copy(&self) {
        let mut copying = self.drawn.copying.borrow_mut();
        let Some(copied) = copying.as_ref().and_then(|copied| copied.try_recv().ok()) else {
            return;
        };
        *copying = None;
        self.acted.set(Some(match copied {
            Ok(()) => Acted::Copied,
            Err(error) => {
                eprintln!("Copy transcript: {error}");
                Acted::CopyFailed
            }
        }));
    }

    /// Shows this tick in the drawn pill; false when the GTK pill has to.
    pub(super) fn draw(
        &self,
        phase: Phase,
        text: &str,
        notice: Option<&str>,
        light: Light,
        now: Instant,
    ) -> bool {
        let noted = self.note.get().is_some();
        let armed = self.shown.get().is_some_and(|shown| shown.armed(now));
        let (lane, inside) = buttons(phase, noted, armed);
        let pill = self.state.borrow();
        let (level, them) = match (&pill.meeting, &pill.levels) {
            (Some(feed), _) if phase != Phase::Recording => {
                let (_, sides) = feed.sample(now);
                let height = |side: Option<f32>| side.map_or(0.0, timeline::level);
                (height(sides.you), Some(height(sides.other)))
            }
            (_, Some(levels)) => (timeline::level(levels.current().0), None),
            _ => (0.0, None),
        };
        let look = look(phase, noted, self.copy_failed.get(), text);
        let live = look == Look::Live;
        let said = if live {
            self.drawn.said()
        } else {
            String::new()
        };
        let (done, planned) = pill.progress;
        drop(pill);
        self.drawn.show(Told {
            phase: look,
            text: text.into(),
            said,
            // Rounded, so silence is not news.
            level: if live {
                (level * 100.0).round() / 100.0
            } else {
                0.0
            },
            them: them
                .filter(|_| live)
                .map(|side| (side * 100.0).round() / 100.0),
            progress: (planned > 0).then(|| f64::from(done.min(planned)) / f64::from(planned)),
            light: light.name(),
            glow: self.drawn.glow.get(),
            leaving: self.stage.root().has_css_class("koett-pill-fade"),
            notice: notice.map(Into::into),
            lane,
            inside,
        })
    }
}

#[cfg(test)]
#[path = "drawn/tests.rs"]
mod tests;
