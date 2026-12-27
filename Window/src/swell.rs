//! How the land answers the pointer: mountains near it rise, and settle again once it has gone.
//! Nothing is lit. The near land follows first and the far land after it, so a move travels into the distance.

/// How fast the near and the far land follow, per second.
const NEAR: f32 = 10.0;
const FAR: f32 = 6.0;
/// How fast the land wakes when the pointer comes in, and settles when it leaves.
const WAKE: f32 = 5.0;
/// Less than this moves no pixel.
const STILL: f32 = 0.01;

/// A point that comes to rest at another without passing it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Follower {
    at: [f32; 2],
    speed: [f32; 2],
}

impl Follower {
    /// Critically damped, so it starts and stops softly and never swings back.
    fn step(&mut self, to: [f32; 2], rate: f32, dt: f32) -> bool {
        let fade = (-rate * dt).exp();
        for ((at, speed), to) in self.at.iter_mut().zip(&mut self.speed).zip(to) {
            let off = *at - to;
            let pull = *speed + rate * off;
            (*at, *speed) = (
                to + (off + pull * dt) * fade,
                (*speed - rate * pull * dt) * fade,
            );
        }
        let moving = (0..2).any(|i| (self.at[i] - to[i]).abs() > 0.4 || self.speed[i].abs() > 3.0);
        if !moving {
            *self = Follower {
                at: to,
                speed: [0.0; 2],
            };
        }
        moving
    }
}

/// The rise in the land, in window points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Swell {
    near: Follower,
    far: Follower,
    strength: f32,
}

/// Where a mountain answers: the heights (top, bottom) that count as being on it, and how far around them
/// and to each side it still feels the pointer. `wide` is infinite for a mountain that rises as one.
#[derive(Clone, Copy)]
pub struct Reach {
    pub band: (f32, f32),
    pub tall: f32,
    pub wide: f32,
    /// The least it answers however far above or below the pointer is, 0..1.
    pub least: f32,
}

fn bell(d: f32) -> f32 {
    (-d * d).exp()
}

impl Swell {
    /// Moves the rise towards `pointer`, or lets the land settle when there is none; true while it still moves.
    pub fn step(&mut self, pointer: Option<[f32; 2]>, dt: f32) -> bool {
        if let Some(to) = pointer.filter(|_| self.strength == 0.0) {
            // It rises where the pointer came in, instead of crossing the window from where it last was.
            self.near = Follower {
                at: to,
                speed: [0.0; 2],
            };
            self.far = self.near;
        }
        let to = if pointer.is_some() { 1.0 } else { 0.0 };
        let waking = (to - self.strength).abs() > STILL / 2.0;
        self.strength = if waking {
            self.strength + (to - self.strength) * (1.0 - (-WAKE * dt).exp())
        } else {
            to
        };
        let Some(to) = pointer else { return waking };
        let near = self.near.step(to, NEAR, dt);
        let far = self.far.step(self.near.at, FAR, dt);
        waking || near || far
    }

    /// How strongly a mountain `depth` away (0 at the horizon, 1 nearest) answers, 0..1.
    pub fn strength(&self, depth: f32, reach: &Reach) -> f32 {
        let y = self.at(depth)[1];
        let off = (reach.band.0 - y).max(y - reach.band.1).max(0.0);
        let k = self.strength * bell(off / reach.tall).max(reach.least);
        if k < STILL { 0.0 } else { k }
    }

    /// The part of that answer felt `x` points across.
    pub fn across(&self, depth: f32, reach: &Reach, x: f32) -> f32 {
        bell((x - self.at(depth)[0]) / reach.wide)
    }

    /// A mountain's `shape`, one height per column of `px` points, with its peaks risen by up to `rise` of their
    /// height and its passes left low; none while the pointer is too far off to move it.
    pub fn raise(
        &self,
        shape: &[f32],
        px: f32,
        depth: f32,
        reach: &Reach,
        rise: f32,
    ) -> Option<Vec<f32>> {
        let k = self.strength(depth, reach);
        (k > 0.0).then(|| {
            shape
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    v * (1.0 + rise * k * self.across(depth, reach, (i as f32 + 0.5) * px))
                })
                .collect()
        })
    }

    fn at(&self, depth: f32) -> [f32; 2] {
        let k = depth.clamp(0.0, 1.0);
        std::array::from_fn(|i| crate::palette::lerp(self.far.at[i], self.near.at[i], k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 60.0;
    const HILL: Reach = Reach {
        band: (100.0, 160.0),
        tall: 60.0,
        wide: 120.0,
        least: 0.0,
    };

    fn rest_at(pointer: [f32; 2]) -> Swell {
        let mut s = Swell::default();
        for _ in 0..600 {
            if !s.step(Some(pointer), FRAME) {
                return s;
            }
        }
        panic!("the land never came to rest");
    }

    #[test]
    fn the_mountain_at_the_pointer_rises_and_the_rest_stay() {
        let s = rest_at([300.0, 130.0]);
        let shape = [1.0; 200];
        let risen = s
            .raise(&shape, 5.0, 1.0, &HILL, 0.6)
            .expect("it is on this mountain");
        assert!(risen[60] > 1.55, "{}", risen[60]);
        assert!(risen[199] < 1.01, "far to the side it stands as before");
        assert!(risen.iter().all(|v| *v >= 1.0), "nothing sinks");
        assert!(
            s.raise(
                &shape,
                5.0,
                1.0,
                &Reach {
                    band: (500.0, 560.0),
                    ..HILL
                },
                0.6
            )
            .is_none()
        );
        let horizon = s
            .raise(
                &shape,
                5.0,
                1.0,
                &Reach {
                    band: (500.0, 560.0),
                    least: 0.5,
                    ..HILL
                },
                0.6,
            )
            .expect("it always answers");
        assert!(
            horizon[60] > 1.25 && horizon[60] < 1.35 && horizon[199] < 1.01,
            "{}",
            horizon[60]
        );
        assert_eq!(
            s.raise(&[0.0, -99.0], 5.0, 1.0, &HILL, 0.6).map(|v| v[0]),
            Some(0.0),
            "a pass stays low"
        );
        let whole = s
            .raise(
                &shape,
                5.0,
                1.0,
                &Reach {
                    wide: f32::INFINITY,
                    ..HILL
                },
                0.6,
            )
            .expect("on it");
        assert!(
            (whole[0] - whole[199]).abs() < 1e-6,
            "one that rises as one is level across"
        );
    }

    #[test]
    fn it_never_swings_past_the_pointer_and_the_far_land_comes_after() {
        let mut s = rest_at([100.0, 100.0]);
        let mut last = 100.0;
        for i in 0..600 {
            let moving = s.step(Some([500.0, 100.0]), FRAME);
            assert!(s.near.at[0] >= last && s.near.at[0] <= 500.01, "frame {i}");
            assert!(
                s.far.at[0] <= s.near.at[0] + 0.01,
                "the distance leads at frame {i}"
            );
            last = s.near.at[0];
            if !moving {
                assert!((30..150).contains(&i), "came to rest after {i} frames");
                return;
            }
        }
        panic!("the land never came to rest");
    }

    #[test]
    fn it_settles_flat_when_the_pointer_leaves_and_rises_where_it_comes_back() {
        let mut s = rest_at([300.0, 130.0]);
        assert!(
            s.step(None, FRAME) && s.strength(1.0, &HILL) > 0.8,
            "it settles softly, not at once"
        );
        for _ in 0..300 {
            s.step(None, FRAME);
        }
        assert_eq!(s.strength(1.0, &HILL), 0.0);
        assert!(!s.step(None, FRAME), "nothing left to draw");
        s.step(Some([900.0, 600.0]), FRAME);
        assert_eq!(s.near.at, [900.0, 600.0]);
    }

    #[test]
    fn the_same_move_looks_the_same_at_any_frame_rate() {
        let run = |dt: f32| {
            let mut s = rest_at([100.0, 100.0]);
            (0..(0.2 / dt).round() as usize).for_each(|_| {
                s.step(Some([500.0, 300.0]), dt);
            });
            s.near.at[0]
        };
        assert!((run(1.0 / 60.0) - run(1.0 / 240.0)).abs() < 1.0);
    }
}
