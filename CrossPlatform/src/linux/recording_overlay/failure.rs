//! A failed meeting, on screen until it is closed or a retry succeeds. Its own
//! window, past the pill's lane, so the pill and its chips stay clear of it.
use super::stage::{LANE_GAP, LANE_HEIGHT, Light};
use super::*;
use super::{glyph, paint};
use crate::meeting::failure::{FailureEvent, FailureState, Kept, MeetingFailure};
use crate::meeting::{MeetingActivity, MeetingCall, MeetingRequest, MeetingView, failure, models};
use std::cell::Cell;

const PANEL: i32 = 420;
/// Room around the panel for its shadow.
const PAD: i32 = 28;
const GLYPH_W: i32 = 44;

pub(in crate::linux) struct FailurePanel {
    window: gtk::Window,
    surface: gtk::Box,
    face: gtk::Box,
    glyph: gtk::DrawingArea,
    title: gtk::Label,
    detail: gtk::Label,
    retry: gtk::Button,
    state: Rc<RefCell<FailureState>>,
    spin: Rc<RefCell<Option<gtk::TickCallbackId>>>,
    monitor: Option<gtk::gdk::Monitor>,
    placed: Rc<RefCell<Option<Place>>>,
    retry_at: Cell<Option<Instant>>,
}

#[derive(Clone, PartialEq)]
struct Place {
    monitor: gtk::gdk::Monitor,
    surface: (i32, i32),
    inset: (i32, i32),
    height: i32,
}

/// The panel's top-left on a `screen`, clear of the pill and its chip lane.
fn beside(screen: (i32, i32), pill: (i32, i32), height: i32) -> (i32, i32) {
    let lane = 2 * LANE_GAP + LANE_HEIGHT;
    let left = (pill.0 + (WIDTH - PANEL) / 2).clamp(0, (screen.0 - PANEL).max(0));
    let top = if !stage::lane_above(pill) {
        pill.1 + ROW + lane
    } else if pill.1 - lane >= height {
        pill.1 - lane - height
    } else {
        pill.1 + ROW + LANE_GAP
    };
    (left, top)
}

/// Where a surface around the panel goes, kept on screen, and the panel in it.
fn around(screen: (i32, i32), panel: (i32, i32), height: i32) -> ((i32, i32), (i32, i32)) {
    let fit =
        |at: i32, size: i32, screen: i32| (at - PAD).clamp(0, (screen - size - 2 * PAD).max(0));
    let surface = (
        fit(panel.0, PANEL, screen.0),
        fit(panel.1, height, screen.1),
    );
    (surface, (panel.0 - surface.0, panel.1 - surface.1))
}

fn label(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class("koett-pill-text");
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    // Wraps at the width the row leaves, instead of asking for one long line.
    label.set_max_width_chars(1);
    label.set_hexpand(true);
    label
}

impl FailurePanel {
    pub(in crate::linux) fn new(
        overlay: &RecordingOverlay,
        actions: std::sync::mpsc::Sender<crate::linux::TrayAction>,
    ) -> Self {
        let window = gtk::Window::builder()
            .title("Koett meeting")
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .build();
        window.add_css_class("koett-pill");
        let state = Rc::new(RefCell::new(FailureState::None));
        let spinning: Rc<RefCell<Option<gtk::TickCallbackId>>> = Rc::default();
        let placed = Rc::new(RefCell::new(None));

        let glyph = gtk::DrawingArea::new();
        glyph.set_content_width(GLYPH_W);
        let title = label("koett-failure-title");
        let detail = label("koett-failure-detail");
        let words = gtk::Box::new(gtk::Orientation::Vertical, 3);
        words.set_valign(gtk::Align::Center);
        words.append(&title);
        words.append(&detail);
        let retry = chip("Retry");
        retry.add_css_class("koett-chip");
        retry.add_css_class("koett-chip-primary");
        let close = chip("✕");
        close.add_css_class("koett-chip");
        close.add_css_class("koett-chip-icon");
        close.set_tooltip_text(Some("Close"));
        crate::linux::menu::set_accessible_label(close.upcast_ref(), "Close");
        let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        face.add_css_class("koett-pill-face");
        face.add_css_class("koett-failure");
        face.set_size_request(PANEL, ROW);
        for child in [
            glyph.upcast_ref::<gtk::Widget>(),
            words.upcast_ref(),
            retry.upcast_ref(),
            close.upcast_ref(),
        ] {
            face.append(child);
        }
        let surface = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.append(&face);
        window.set_child(Some(&surface));

        glyph.set_draw_func({
            let state = state.clone();
            let window = window.clone();
            move |widget, context, _, height| {
                let palette = if window.has_css_class("koett-pill-dark") {
                    &paint::DARK
                } else {
                    &paint::LIGHT
                };
                let cy = f64::from(height) / 2.0;
                let drawn = if matches!(*state.borrow(), FailureState::Retrying(_)) {
                    let seconds = widget.frame_clock().map_or(0, |clock| clock.frame_time());
                    let spin = (seconds as f64 / 200_000.0) % std::f64::consts::TAU;
                    glyph::spinner(context, cy, spin, palette.meeting, palette)
                } else {
                    glyph::warning(context, cy, palette.amber)
                };
                if let Err(error) = drawn {
                    eprintln!("Meeting panel drawing failed: {error}");
                }
            }
        });
        retry.connect_clicked({
            let state = state.clone();
            move |_| {
                if let FailureState::Failed(failure) = &*state.borrow() {
                    let request = MeetingRequest::Recover {
                        id: failure.id,
                        backend: None,
                    };
                    let call = MeetingCall::desktop(request);
                    let _ = actions.send(crate::linux::TrayAction::Meeting(call));
                }
            }
        });
        close.connect_clicked({
            let state = state.clone();
            let window = window.clone();
            move |_| {
                let closing = state.take();
                if let Some(failure) = closing.current() {
                    failure::set_closed(failure.id, true);
                }
                state.replace(closing.next(FailureEvent::Closed));
                window.set_visible(false);
            }
        });
        // Turning the GNOME extension off closes the window; it comes back with it.
        window.connect_close_request({
            let placed = placed.clone();
            move |window| {
                window.set_visible(false);
                placed.take();
                gtk::glib::Propagation::Stop
            }
        });
        let ready = match &overlay.layer_shell {
            PillLayer::Layer(layer) => layer.configure(&window).map_err(|e| e.to_string()),
            PillLayer::X11 => crate::linux::x11_surface::float(&window).map(|_| ()),
            PillLayer::Gnome => Ok(()),
        };
        if let Err(error) = ready {
            eprintln!("Meeting panel unavailable: {error}");
        }
        Self {
            window,
            surface,
            face,
            glyph,
            title,
            detail,
            retry,
            state,
            spin: spinning,
            monitor: None,
            placed,
            retry_at: Cell::new(None),
        }
    }

    pub(in crate::linux) fn failed(&self, failure: MeetingFailure) {
        if !failure::is_closed(failure.id) {
            let state = self.state.take();
            self.state
                .replace(state.next(FailureEvent::Failed(failure)));
        }
    }

    pub(in crate::linux) fn viewed(&self, view: &MeetingView) {
        if let MeetingView::Processing { info, .. } = view {
            failure::set_closed(info.id, false);
        }
        let state = self.state.take();
        self.state.replace(state.next(FailureEvent::Viewed(view)));
    }

    /// Follows the state, the theme and the pill, once per UI tick.
    pub(in crate::linux) fn update(&mut self, overlay: &RecordingOverlay) {
        let Some(failure) = self.state.borrow().current().cloned() else {
            self.window.set_visible(false);
            self.spin(false);
            return;
        };
        let retrying = matches!(*self.state.borrow(), FailureState::Retrying(_));
        self.title.set_text(failure.title());
        let progress = retrying.then(models::progress);
        self.detail
            .set_text(progress.as_deref().unwrap_or(failure.reason));
        self.retry
            .set_visible(!retrying && failure.kept != Kept::Nothing);
        self.retry.set_sensitive(
            crate::linux::MEETING_ACTIVITY.load(Ordering::Acquire) == MeetingActivity::Idle as u8,
        );
        let (dark, _) =
            crate::linux::theme::appearance(&self.window.settings(), self.window.upcast_ref());
        let light = if retrying { Light::Calm } else { Light::Issue };
        for (class, on) in [
            ("koett-pill-dark", dark),
            ("koett-pill-light", !dark),
            (Light::Issue.class(), light == Light::Issue),
            (Light::Calm.class(), light == Light::Calm),
        ] {
            let widget: &gtk::Widget = if class.starts_with("koett-light") {
                self.surface.upcast_ref()
            } else {
                self.window.upcast_ref()
            };
            if on {
                widget.add_css_class(class);
            } else {
                widget.remove_css_class(class);
            }
        }
        if !self.place(overlay) {
            return;
        }
        self.window.set_visible(true);
        self.spin(retrying && self.glyph.settings().is_gtk_enable_animations());
        self.glyph.queue_draw();
        if let (Some(surface), Some(place)) = (self.window.surface(), &*self.placed.borrow()) {
            let face =
                gtk::cairo::RectangleInt::new(place.inset.0, place.inset.1, PANEL, place.height);
            surface.set_input_region(Some(&gtk::cairo::Region::create_rectangle(&face)));
        }
    }

    fn spin(&self, on: bool) {
        let mut tick = self.spin.borrow_mut();
        if !on {
            if let Some(tick) = tick.take() {
                tick.remove();
            }
        } else if tick.is_none() {
            *tick = Some(self.glyph.add_tick_callback(|glyph, _| {
                glyph.queue_draw();
                gtk::glib::ControlFlow::Continue
            }));
        }
    }

    /// The pill's monitor: where it was dragged, else where it shows, else the
    /// last or first one.
    fn home(&self, overlay: &RecordingOverlay) -> Option<gtk::gdk::Monitor> {
        let monitors = position::monitors(&self.window);
        let saved = position::load().and_then(|saved| {
            let named = |monitor: &&gtk::gdk::Monitor| {
                monitor.connector().as_deref() == saved.connector.as_deref()
            };
            monitors.iter().find(named).or(monitors.first()).cloned()
        });
        let shown = || {
            overlay
                .window
                .is_visible()
                .then(|| position::current_monitor(&overlay.window))
                .flatten()
        };
        let last = || self.monitor.clone().filter(|monitor| monitor.is_valid());
        saved
            .or_else(shown)
            .or_else(last)
            .or_else(|| monitors.into_iter().next())
    }

    /// Puts the window beside the pill; false while a desktop refuses it.
    fn place(&mut self, overlay: &RecordingOverlay) -> bool {
        self.monitor = self.home(overlay);
        let Some(monitor) = self.monitor.clone() else {
            return false;
        };
        let (_, height, _, _) = self.face.measure(gtk::Orientation::Vertical, PANEL);
        let area = monitor.geometry();
        let screen = (area.width(), area.height());
        let pill = position::current_pill(&monitor, (WIDTH, ROW));
        let (surface, inset) = around(screen, beside(screen, pill, height), height);
        let place = Place {
            monitor,
            surface,
            inset,
            height,
        };
        let moved = self.placed.borrow().as_ref() != Some(&place);
        // X11 forgets an override-redirect window's place while it is hidden.
        if !moved && self.window.is_visible() {
            return true;
        }
        let now = Instant::now();
        if self.retry_at.get().is_some_and(|at| now < at) {
            return false;
        }
        self.surface.set_margin_start(inset.0);
        self.surface.set_margin_end(2 * PAD - inset.0);
        self.surface.set_margin_top(inset.1);
        self.surface.set_margin_bottom(2 * PAD - inset.1);
        self.window
            .set_default_size(PANEL + 2 * PAD, height + 2 * PAD);
        let origin = (area.x() + surface.0, area.y() + surface.1);
        let monitor = &place.monitor;
        let result = match &overlay.layer_shell {
            PillLayer::Layer(layer) => layer
                .position(&self.window, monitor, surface.0, surface.1)
                .map_err(|error| error.to_string()),
            PillLayer::Gnome => {
                crate::linux::gnome_pill::configure(&self.window, Some(monitor), Some(origin))
                    .map_err(|error| error.to_string())
            }
            PillLayer::X11 => {
                self.window.set_visible(true);
                let scale = monitor.scale_factor();
                let at = (origin.0 * scale, origin.1 * scale);
                crate::linux::x11_surface::xid(&self.window)
                    .and_then(|xid| crate::linux::x11_surface::move_window(xid, at.0, at.1, None))
            }
        };
        if let Err(error) = result {
            eprintln!("Meeting panel placement failed: {error}");
            self.retry_at.set(Some(now + GNOME_RETRY));
            return false;
        }
        self.retry_at.set(None);
        self.placed.replace(Some(place));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (1920, 1080);

    #[test]
    fn the_panel_clears_the_pill_and_its_lane_everywhere() {
        for height in [64, 120] {
            for pill in [(810, 1008), (0, 0), (1620, 0), (1620, 60), (0, 500)] {
                let (left, top) = beside(SCREEN, pill, height);
                assert!(left >= 0 && left + PANEL <= SCREEN.0, "{pill:?}");
                assert!(top >= 0 && top + height <= SCREEN.1, "{pill:?}");
                let lane = LANE_GAP + LANE_HEIGHT;
                let (from, to) = if stage::lane_above(pill) {
                    (pill.1 - lane, pill.1 + ROW)
                } else {
                    (pill.1, pill.1 + ROW + lane)
                };
                assert!(top + height <= from || top >= to, "{pill:?}");
            }
        }
    }

    #[test]
    fn the_surface_stays_on_screen_around_the_panel() {
        for panel in [(0, 0), (1500, 1016), (750, 900)] {
            let (surface, inset) = around(SCREEN, panel, 64);
            assert_eq!((surface.0 + inset.0, surface.1 + inset.1), panel);
            assert!(surface.0 >= 0 && surface.0 + PANEL + 2 * PAD <= SCREEN.0);
            assert!(surface.1 >= 0 && surface.1 + 64 + 2 * PAD <= SCREEN.1);
            assert!((0..=2 * PAD).contains(&inset.0) && (0..=2 * PAD).contains(&inset.1));
        }
    }
}
