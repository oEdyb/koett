//! Where the pill sits: the saved spot on a screen, or the middle of the bottom edge.

use rune::{Align, Display, DisplayId, OverlayPlacement, ScreenEdge};
use serde::{Deserialize, Serialize};

use crate::files;

/// The window around the pill, with room for its light and the buttons over or under it.
pub const SURFACE: (f32, f32) = (440.0, 144.0);
/// Height of the row of buttons over or under the pill.
pub const LANE: f32 = 48.0;
/// How far the pill rests over the bottom of the screen.
const REST: f32 = 24.0;
const FILE: &str = "pill-position.json";
const WHOLE: f32 = 10_000.0;

/// The saved spot, in ten-thousandths of the room there is on that screen.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    connector: Option<String>,
    x: u32,
    y: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub id: Option<DisplayId>,
    name: Option<String>,
    pub origin: (f32, f32),
    pub size: (f32, f32),
}

pub fn screens(all: &[Display]) -> Vec<Screen> {
    all.iter()
        .map(|d| {
            let k = d.scale as f32;
            Screen {
                id: d.id.clone(),
                name: d.name.clone(),
                origin: (d.position.0 as f32 / k, d.position.1 as f32 / k),
                size: (d.size.0 as f32 / k, d.size.1 as f32 / k),
            }
        })
        .collect()
}

/// The pill's top left corner on one screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub screen: Screen,
    pub at: (f32, f32),
}

/// Forgets the saved spot.
pub fn forget() -> Result<(), String> {
    files::edit(FILE, |all| all.clear()).map(|_| ())
}

impl Spot {
    /// The middle of the bottom edge.
    pub fn resting(screen: &Screen, pill: (f32, f32)) -> Spot {
        Spot {
            screen: screen.clone(),
            at: (
                (screen.size.0 - pill.0) / 2.0,
                screen.size.1 - REST - pill.1,
            ),
        }
    }

    pub fn saved(screens: &[Screen], pill: (f32, f32)) -> Option<Spot> {
        let saved: Saved = serde_json::from_value(files::load(FILE).ok()?.into()).ok()?;
        let screen = screens
            .iter()
            .find(|s| s.name == saved.connector)
            .or_else(|| screens.first())?
            .clone();
        let along = |part: u32, room: f32| (room.max(0.0) * (part as f32 / WHOLE).min(1.0)).round();
        let at = (
            along(saved.x, screen.size.0 - pill.0),
            along(saved.y, screen.size.1 - pill.1),
        );
        Some(Spot { screen, at })
    }

    pub fn save(&self, pill: (f32, f32)) -> Result<(), String> {
        let part = |v: f32, room: f32| {
            if room <= 0.0 {
                0
            } else {
                (v * WHOLE / room).round() as u32
            }
        };
        let saved = Saved {
            connector: self.screen.name.clone(),
            x: part(self.at.0, self.screen.size.0 - pill.0),
            y: part(self.at.1, self.screen.size.1 - pill.1),
        };
        files::edit(FILE, |all| {
            all.insert("connector".into(), saved.connector.into());
            all.insert("x".into(), saved.x.into());
            all.insert("y".into(), saved.y.into());
        })
        .map(|_| ())
    }

    /// Where a pill let go at `at` on this screen lands; past an edge is the next screen.
    pub fn dropped(
        &self,
        screens: &[Screen],
        pointer: (f32, f32),
        at: (f32, f32),
        pill: (f32, f32),
    ) -> Spot {
        let global = (
            pointer.0 + self.screen.origin.0,
            pointer.1 + self.screen.origin.1,
        );
        let under = |s: &&Screen| {
            let (x, y) = (global.0 - s.origin.0, global.1 - s.origin.1);
            x >= 0.0 && y >= 0.0 && x < s.size.0 && y < s.size.1
        };
        let screen = screens.iter().find(under).unwrap_or(&self.screen).clone();
        let keep = |v: f32, room: f32| v.round().clamp(0.0, room.max(0.0));
        let at = (
            keep(
                at.0 + self.screen.origin.0 - screen.origin.0,
                screen.size.0 - pill.0,
            ),
            keep(
                at.1 + self.screen.origin.1 - screen.origin.1,
                screen.size.1 - pill.1,
            ),
        );
        Spot { screen, at }
    }
}

/// Where the window goes, and where the pill is inside it. The window stays on the screen.
pub fn frame(spot: Option<&Spot>, pill: (f32, f32)) -> (OverlayPlacement, (f32, f32)) {
    let (w, h) = SURFACE;
    let Some(Spot { screen, at }) = spot else {
        let placement = OverlayPlacement::Edge {
            edge: ScreenEdge::Bottom,
            margin: 0.0,
            align: Align::Center,
            inset: 0.0,
        };
        return (placement, ((w - pill.0) / 2.0, h - REST - pill.1));
    };
    let x = (at.0 - (w - pill.0) / 2.0)
        .clamp(0.0, (screen.size.0 - w).max(0.0))
        .round();
    let y = (at.1 - LANE)
        .clamp(0.0, (screen.size.1 - h).max(0.0))
        .round();
    (
        OverlayPlacement::Rect {
            x,
            y,
            width: w,
            height: h,
        },
        (at.0 - x, at.1 - y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, x: f32, w: f32) -> Screen {
        Screen {
            id: None,
            name: Some(name.into()),
            origin: (x, 0.0),
            size: (w, 1440.0),
        }
    }

    #[test]
    fn the_pill_stays_put_when_its_window_is_held_on_the_screen() {
        for at in [(0.0, 0.0), (700.0, 600.0), (2260.0, 1392.0)] {
            let spot = Spot {
                screen: screen("a", 0.0, 2560.0),
                at,
            };
            let (OverlayPlacement::Rect { x, y, .. }, inset) = frame(Some(&spot), (300.0, 48.0))
            else {
                panic!("no rect")
            };
            assert_eq!((x + inset.0, y + inset.1), at);
        }
    }

    #[test]
    fn letting_go_past_the_edge_lands_on_the_next_screen() {
        let all = [screen("a", 0.0, 2560.0), screen("b", 2560.0, 2560.0)];
        let spot = Spot {
            screen: all[0].clone(),
            at: (2000.0, 600.0),
        };
        let moved = spot.dropped(&all, (2700.0, 620.0), (2600.0, 600.0), (300.0, 48.0));
        assert_eq!(
            (moved.screen.name.as_deref(), moved.at),
            (Some("b"), (40.0, 600.0))
        );
    }
}
