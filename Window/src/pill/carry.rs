//! Carrying the pill to another spot.
//!
//! Desktops disagree on what a press measures once its window has moved, so the pressed window
//! stays where it was, unseen, and a copy that takes no clicks follows the pointer.

use std::time::{Duration, Instant};

use rune::{
    Cx, DisplayTarget, Drag, El, ExclusiveZone, OverlayInput, OverlayOptions, OverlayPlacement,
    OverlaySpec, Phase as Press, Tx, el,
};
use serde_json::json;

use super::face::{Face, body};
use super::place::{SURFACE, Spot, forget};
use super::{Pill, say};

/// Moving this far turns a press into a carry.
const GRIP: f32 = 4.0;
/// After letting go, the pill shows in its new spot...
const LANDED: Duration = Duration::from_millis(90);
/// ...before the copy goes, so it never blinks.
const LINGER: Duration = Duration::from_millis(180);

pub struct Carry {
    from: Spot,
    hold: (f32, f32),
    spot: Spot,
    moved: bool,
    /// The copy is on the screen.
    copied: bool,
    dropped: Option<Instant>,
}

impl Carry {
    pub fn hides_the_pill(&self) -> bool {
        self.moved && self.copied && self.dropped.is_none_or(|at| at.elapsed() < LANDED)
    }

    pub fn moved(&self) -> bool {
        self.moved && self.dropped.is_none()
    }
}

/// The copy under the pointer.
pub struct Ghost {
    face: Option<Face>,
}

fn look(g: &Ghost, _: &mut Cx<Ghost>) -> El {
    let room = el().w_full().h_full().center();
    match &g.face {
        Some(face) => room.child(body::<Ghost>(face)),
        None => room,
    }
}

pub fn ghost() -> (OverlaySpec<Ghost>, Ghost) {
    let spec = OverlaySpec::new("koett-pill-copy", SURFACE, look)
        .options(OverlayOptions {
            input: OverlayInput::None,
            ..OverlayOptions::default()
        })
        .exclusive_zone(ExclusiveZone::Ignore);
    (spec, Ghost { face: None })
}

impl Pill {
    /// Shows the copy what the pill looks like now and where it is.
    pub fn follow(&self) {
        if let Some(copy) = &self.copy {
            let face = self.face.clone();
            copy.update(move |g, tx| {
                g.face = Some(face);
                tx.instant();
            });
        }
        self.glide();
    }

    /// Moves the copy, as it is: the desktop does that at once, where a drawing would wait its turn.
    fn glide(&self) {
        if let (Some(c), Some(copy)) = (&self.carry, &self.copy) {
            let pill = self.face.size();
            let (x, y) = (
                c.spot.at.0 - (SURFACE.0 - pill.0) / 2.0,
                c.spot.at.1 - (SURFACE.1 - pill.1) / 2.0,
            );
            copy.set_placement(Some(OverlayPlacement::Rect {
                x,
                y,
                width: SURFACE.0,
                height: SURFACE.1,
            }));
        }
    }

    /// Brings up the copy, still empty: it takes a moment the pointer should not wait for.
    fn lift(&self) {
        let (Some(c), Some(copy)) = (&self.carry, &self.copy) else {
            return;
        };
        let display = match &c.spot.screen.id {
            Some(id) => DisplayTarget::Id(id.clone()),
            None => DisplayTarget::UnderPointer,
        };
        if !c.moved {
            copy.update(|g, tx| {
                g.face = None;
                tx.instant();
            });
        }
        copy.set_display(display);
        self.glide();
        copy.show();
    }

    /// The pill goes unseen once the copy is there instead.
    fn swap(&self) {
        let (Some(own), Some(copy)) = (self.handle.clone(), &self.copy) else {
            return;
        };
        copy.after_presented(move |_, outcome, _| {
            if outcome.is_presented() {
                own.update(|s, tx| {
                    if let Some(c) = &mut s.carry {
                        c.copied = true;
                        tx.instant();
                    }
                });
            }
        });
    }

    pub fn drag(&mut self, d: &mut Drag, tx: &mut Tx) {
        match d.phase {
            Press::Down => {
                self.put_down();
                let here = self.spot.clone().or_else(|| {
                    self.screens
                        .first()
                        .map(|s| Spot::resting(s, self.face.size()))
                });
                self.carry = here.map(|from| Carry {
                    spot: from.clone(),
                    from,
                    hold: (d.x, d.y),
                    moved: false,
                    copied: false,
                    dropped: None,
                });
                self.lift();
            }
            Press::Move => {
                let size = self.face.size();
                let Some(c) = &mut self.carry else { return };
                let first = !c.moved;
                if first && d.dx.hypot(d.dy) <= GRIP {
                    return;
                }
                c.moved = true;
                let at = (c.from.at.0 + d.dx, c.from.at.1 + d.dy);
                let next =
                    c.from
                        .dropped(&self.screens, (at.0 + c.hold.0, at.1 + c.hold.1), at, size);
                let crossed = next.screen != c.spot.screen;
                c.spot = next;
                if crossed {
                    self.lift();
                }
                if first {
                    self.follow();
                    self.swap();
                } else {
                    self.glide();
                    tx.live_only();
                }
            }
            Press::Up => {
                let Some(c) = &mut self.carry else { return };
                if !c.moved {
                    self.put_down();
                    if !d.cancelled() {
                        self.toggle_words();
                    }
                    if d.clicks == 2 {
                        self.send_home();
                    }
                    return;
                }
                c.dropped = Some(Instant::now());
                if !d.cancelled() {
                    let spot = c.spot.clone();
                    if let Err(e) = spot.save(self.face.size()) {
                        eprintln!("Koett pill: {e}");
                    }
                    self.spot = Some(spot);
                    self.under = None;
                    say(json!({ "moved": true }));
                }
                self.settle();
                tx.wake_after(LANDED);
            }
        }
    }

    /// Back to the middle of the bottom edge.
    fn send_home(&mut self) {
        if let Err(e) = forget() {
            eprintln!("Koett pill: {e}");
        }
        self.spot = None;
        self.under = None;
        say(json!({ "moved": true }));
        self.settle();
    }

    /// After a carry: time until the next thing to do, and whether the pill changes now.
    pub fn land(&mut self) -> (Option<Duration>, bool) {
        let Some(since) = self
            .carry
            .as_ref()
            .and_then(|c| c.dropped)
            .map(|at| at.elapsed())
        else {
            return (None, false);
        };
        if since >= LINGER {
            self.put_down();
            return (None, true);
        }
        let next = if since < LANDED { LANDED } else { LINGER };
        (Some(next - since), since >= LANDED)
    }

    /// Ends a carry at once.
    pub fn put_down(&mut self) {
        if self.carry.take().is_some()
            && let Some(copy) = &self.copy
        {
            copy.hide();
        }
    }
}
