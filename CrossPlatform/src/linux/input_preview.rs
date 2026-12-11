use crate::audio::preview::{self, Capture};
use gtk4::{self as gtk, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, PartialEq)]
struct Request {
    generation: u64,
    microphone: Option<String>,
}

#[derive(Clone)]
struct Reading {
    generation: u64,
    level: f64,
    message: String,
}

#[derive(Default)]
struct State {
    request: Option<Request>,
    reading: Option<Reading>,
    closed: bool,
    generation: u64,
}

impl State {
    fn select(&mut self, microphone: Option<String>) {
        self.generation += 1;
        let generation = self.generation;
        self.request = Some(Request {
            generation,
            microphone,
        });
        self.reading = None;
    }

    fn publish(&mut self, request: &Request, level: f64, message: &str) {
        if !self.closed && self.request.as_ref() == Some(request) {
            self.reading = Some(Reading {
                generation: request.generation,
                level,
                message: message.into(),
            });
        }
    }

    fn close(&mut self) {
        self.closed = true;
        self.request = None;
        self.reading = None;
    }
}

type Shared = Arc<Mutex<State>>;

/// A live level under the microphone choice. It listens only while on screen.
pub(super) fn attach(input: &gtk::ComboBoxText, layout: &gtk::Box) {
    let meter = gtk::LevelBar::for_interval(0.0, 1.0);
    meter.set_size_request(200, -1);
    let line = super::app::widgets::row(layout, "Level", &meter);
    let message = super::app::widgets::label("", "koett-prose");
    message.set_visible(false);
    layout.append(&message);
    let live: Rc<RefCell<Option<Shared>>> = Rc::default();
    input.connect_changed({
        let live = live.clone();
        move |input| {
            if let Some(state) = live.borrow().as_ref() {
                state
                    .lock()
                    .expect("preview state poisoned")
                    .select(chosen(input));
            }
        }
    });
    line.connect_map({
        let (input, meter, message, live) =
            (input.clone(), meter.clone(), message.clone(), live.clone());
        move |_| {
            let state = listen(&input, &meter, &message);
            live.replace(Some(state));
        }
    });
    line.connect_unmap(move |_| {
        if let Some(state) = live.take() {
            state.lock().expect("preview state poisoned").close();
        }
        meter.set_value(0.0);
    });
}

fn chosen(input: &gtk::ComboBoxText) -> Option<String> {
    input
        .active_id()
        .filter(|id| !id.is_empty())
        .map(|id| id.to_string())
}

fn listen(input: &gtk::ComboBoxText, meter: &gtk::LevelBar, message: &gtk::Label) -> Shared {
    let state = Shared::default();
    let say = {
        let message = message.clone();
        move |text: &str| {
            message.set_text(text);
            message.set_visible(!text.is_empty());
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("koett-input-preview".into())
        .spawn({
            let state = state.clone();
            move || run(state)
        })
    {
        say(&format!("Cannot start microphone preview: {error}"));
        return state;
    }
    gtk::glib::timeout_add_local(Duration::from_millis(50), {
        let (state, input, meter) = (state.clone(), input.clone(), meter.clone());
        move || {
            let mut state = state.lock().expect("preview state poisoned");
            if state.closed {
                return gtk::glib::ControlFlow::Break;
            }
            // A window left open behind others must not hold the microphone.
            let front = input
                .root()
                .and_downcast::<gtk::Window>()
                .is_some_and(|window| window.is_active());
            if !front {
                state.request = None;
                state.reading = None;
                meter.set_value(0.0);
                return gtk::glib::ControlFlow::Continue;
            }
            if state.request.is_none() {
                state.select(chosen(&input));
            }
            if preview::recording() {
                meter.set_value(0.0);
                say("Paused while recording");
            } else if let Some(reading) = &state.reading
                && state
                    .request
                    .as_ref()
                    .is_some_and(|request| request.generation == reading.generation)
            {
                meter.set_value(reading.level);
                say(&reading.message);
            }
            gtk::glib::ControlFlow::Continue
        }
    });
    state
}

fn run(state: Arc<Mutex<State>>) {
    let mut current = None;
    let mut capture = None;
    let mut failed = false;
    let mut feedback = super::feedback::CaptureFeedback::default();
    let mut started = std::time::Instant::now();
    loop {
        let request = {
            let state = state.lock().expect("preview state poisoned");
            if state.closed {
                break;
            }
            state.request.clone()
        };
        if current != request {
            capture.take();
            current = request;
            failed = false;
            feedback = super::feedback::CaptureFeedback::default();
            started = std::time::Instant::now();
        }
        let Some(request) = &current else {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        let (level, message) = if preview::recording() {
            capture.take();
            failed = false;
            feedback = super::feedback::CaptureFeedback::default();
            started = std::time::Instant::now();
            (0.0, "Paused while recording".to_string())
        } else if failed {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        } else {
            if capture.is_none() {
                match Capture::start(request.microphone.as_deref(), || {
                    let state = state.lock().expect("preview state poisoned");
                    !state.closed && state.request.as_ref() == Some(request)
                }) {
                    Ok(opened) => capture = opened,
                    Err(error) => {
                        state
                            .lock()
                            .expect("preview state poisoned")
                            .publish(request, 0.0, &error);
                        failed = true;
                        continue;
                    }
                }
            }
            match capture.as_ref().map(Capture::levels) {
                Some(Ok((rms, peak))) => {
                    let warning = feedback.update(started.elapsed(), rms, peak);
                    (
                        f64::from((rms * 10.0).clamp(0.0, 1.0)),
                        warning.map_or(String::new(), |warning| warning.text().into()),
                    )
                }
                Some(Err(error)) => {
                    capture.take();
                    failed = true;
                    (0.0, error)
                }
                None => (0.0, "Opening microphone…".into()),
            }
        };
        state
            .lock()
            .expect("preview state poisoned")
            .publish(request, level, &message);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_close_reject_late_levels_and_errors() {
        let mut state = State::default();
        state.select(Some("first".into()));
        let first = state.request.clone().unwrap();
        state.publish(&first, 0.7, "");
        assert_eq!(state.reading.as_ref().unwrap().level, 0.7);
        state.select(Some("second".into()));
        state.publish(&first, 0.9, "old error");
        assert!(state.reading.is_none());
        let second = state.request.clone().unwrap();
        state.publish(&second, 0.0, "new error");
        assert_eq!(state.reading.as_ref().unwrap().message, "new error");
        state.close();
        state.publish(&second, 1.0, "late error");
        assert!(state.reading.is_none());
        assert!(state.request.is_none());
    }
}
