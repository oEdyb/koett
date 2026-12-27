//! Colours of the landscape, and the real sun that picks them.

pub type Rgb = [f32; 3];

const fn hx(v: u32) -> Rgb {
    [
        (v >> 16 & 255) as f32,
        (v >> 8 & 255) as f32,
        (v & 255) as f32,
    ]
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

/// Opaque pixel, little-endian RGBA.
pub fn pixel(c: Rgb) -> u32 {
    let b = |v: f32| v.clamp(0.0, 255.0) as u32;
    255 << 24 | b(c[2]) << 16 | b(c[1]) << 8 | b(c[0])
}

pub fn unpixel(v: u32) -> Rgb {
    [
        (v & 255) as f32,
        (v >> 8 & 255) as f32,
        (v >> 16 & 255) as f32,
    ]
}

/// Colours the controls and text draw in; they switch halfway through a blend.
#[derive(Clone, Copy, PartialEq)]
pub struct Ink {
    pub ink: Rgb,
    pub big: Rgb,
    pub top: Rgb,
    pub pop: Rgb,
    pub hot: Rgb,
    pub light: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub sky: [Rgb; 4],
    pub ground: [Rgb; 4],
    pub sun: Rgb,
    pub mist: Rgb,
    pub stars: f32,
    pub glow: f32,
    pub ink: Ink,
}

const fn dark(ink: u32, big: u32, pop: u32, hot: u32) -> Ink {
    Ink {
        ink: hx(ink),
        big: hx(big),
        top: hx(0xffffff),
        pop: hx(pop),
        hot: hx(hot),
        light: false,
    }
}

const fn four(a: u32, b: u32, c: u32, d: u32) -> [Rgb; 4] {
    [hx(a), hx(b), hx(c), hx(d)]
}

pub const DAWN: Palette = Palette {
    sky: four(0x2c2a63, 0x7d5598, 0xe98fa0, 0xffd9ae),
    ground: four(0x7b4f86, 0x51366f, 0x33264f, 0x17132a),
    sun: hx(0xfff0cf),
    mist: hx(0xf6a9a6),
    stars: 0.0,
    glow: 1.0,
    ink: dark(0xfbf3ee, 0xfff3e6, 0x2c2445, 0xff9d8a),
};
pub const DAY: Palette = Palette {
    sky: four(0x7fb9e6, 0xa9d3ee, 0xd4e8ee, 0xfdf0d6),
    ground: four(0x6d9fae, 0xa9c4b4, 0xdfe2cd, 0xf4f0e4),
    sun: hx(0xfffdf0),
    mist: hx(0xe6efe4),
    stars: 0.0,
    glow: 1.0,
    ink: Ink {
        ink: hx(0x22261f),
        big: hx(0xfffef6),
        top: hx(0x12303f),
        pop: hx(0xfffdf6),
        hot: hx(0xe0643c),
        light: true,
    },
};
pub const DUSK: Palette = Palette {
    sky: four(0x1e1a3c, 0x5d3069, 0xd4606a, 0xffb673),
    ground: four(0x7d3a61, 0x4d2650, 0x2e1b38, 0x140e1a),
    sun: hx(0xffe3ad),
    mist: hx(0xea8a72),
    stars: 0.0,
    glow: 1.0,
    ink: dark(0xfbf3ee, 0xfff3e6, 0x2f2136, 0xff7d66),
};
pub const NIGHT: Palette = Palette {
    sky: four(0x05081a, 0x0d1a3d, 0x1d3a68, 0x4b7398),
    ground: four(0x284a6e, 0x1b3050, 0x122039, 0x0a0f1c),
    sun: hx(0xeef3ff),
    mist: hx(0x5a88b4),
    stars: 1.0,
    glow: 1.0,
    ink: dark(0xeef3fb, 0xe9f1ff, 0x18253d, 0x8fb8ff),
};
const BLUE: Palette = Palette {
    sky: four(0x0c0f2e, 0x262a63, 0x5f4d8c, 0xc08396),
    ground: four(0x46427a, 0x2d2a57, 0x1e1b3e, 0x0e0d1e),
    sun: hx(0xffd9c0),
    mist: hx(0x8a72a4),
    stars: 1.0,
    glow: 1.0,
    ink: dark(0xfbf3ee, 0xfff3e6, 0x211f45, 0xb79bff),
};
const GOLD: Palette = Palette {
    sky: four(0x41649f, 0x8f93b8, 0xe9b092, 0xffdf9f),
    ground: four(0x7f6272, 0x4f3c56, 0x302744, 0x151323),
    sun: hx(0xfff3cd),
    mist: hx(0xf0bd95),
    stars: 0.0,
    glow: 1.0,
    ink: dark(0xfbf3ee, 0xfff3e6, 0x2d263f, 0xff9a6b),
};

const NOON: Palette = Palette {
    sky: four(0x5a9ad0, 0x8fc0e2, 0xc5dfe6, 0xf6ecd2),
    ground: four(0x5d8c9c, 0x335a68, 0x1e3a47, 0x0f1f29),
    sun: hx(0xfffdf0),
    mist: hx(0xb9d6d2),
    stars: 0.0,
    glow: 1.0,
    ink: dark(0xfbf3ee, 0xfff3e6, 0x1d3440, 0xffb36b),
};

impl Palette {
    /// The same landscape, dimmed almost into the page.
    pub fn calm(&self) -> Palette {
        const SKY: [f32; 4] = [0.86, 0.82, 0.76, 0.68];
        const GROUND: [f32; 4] = [0.62, 0.55, 0.45, 0.0];
        let near = self.near();
        let ink = if self.ink.light {
            self.ink
        } else {
            Ink {
                big: mix(near, [255.0; 3], 0.82),
                top: mix(near, [255.0; 3], 0.75),
                ..self.ink
            }
        };
        Palette {
            sky: std::array::from_fn(|i| mix(self.sky[i], near, SKY[i])),
            ground: std::array::from_fn(|i| mix(self.ground[i], near, GROUND[i])),
            mist: mix(self.mist, near, 0.8),
            sun: mix(self.sun, near, 0.66),
            glow: 0.0,
            ink,
            ..*self
        }
    }

    pub fn mixed(&self, to: &Palette, t: f32) -> Palette {
        let each = |a: [Rgb; 4], b: [Rgb; 4]| std::array::from_fn(|i| mix(a[i], b[i], t));
        Palette {
            sky: each(self.sky, to.sky),
            ground: each(self.ground, to.ground),
            sun: mix(self.sun, to.sun, t),
            mist: mix(self.mist, to.mist, t),
            stars: lerp(self.stars, to.stars, t),
            glow: lerp(self.glow, to.glow, t),
            ink: if t > 0.5 { to.ink } else { self.ink },
        }
    }

    /// Ground colour from the horizon (0) to the nearest ridge (1).
    pub fn ground_at(&self, t: f32) -> Rgb {
        const STOPS: [f32; 4] = [0.0, 0.2, 0.42, 1.0];
        let t = t.clamp(0.0, 1.0);
        let i = (0..2).find(|&i| t <= STOPS[i + 1]).unwrap_or(2);
        mix(
            self.ground[i],
            self.ground[i + 1],
            (t - STOPS[i]) / (STOPS[i + 1] - STOPS[i]),
        )
    }

    pub fn near(&self) -> Rgb {
        self.ground[3]
    }

    /// The palette under this weather: clouds and fog grey the colours, lightning whitens the sky.
    pub fn under(&self, w: &Weather, flash: f32) -> Palette {
        if w.clouds + w.fog < 0.01 {
            return *self;
        }
        let dim = 1.0 - 0.2 * w.rain.min(1.0) - 0.14 * w.storm;
        let grey = |c: Rgb, k: f32, m: f32| {
            let l = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
            mix(c, [l * 0.92 * m, l * 0.98 * m, (l * 1.1 * m).min(255.0)], k)
        };
        let k = 0.58 * w.clouds;
        let mist = grey(self.mist, k.max(0.6 * w.fog), 1.0);
        const FOG: [f32; 4] = [0.05, 0.2, 0.45, 0.6];
        Palette {
            sky: std::array::from_fn(|i| {
                let c = mix(grey(self.sky[i], k, dim), mist, w.fog * FOG[i]);
                mix(c, [226.0, 230.0, 255.0], flash)
            }),
            ground: std::array::from_fn(|i| match i {
                3 => self.ground[3],
                _ => grey(self.ground[i], k * 0.7, dim),
            }),
            mist,
            sun: grey(self.sun, k * 0.4, 1.0),
            glow: self.glow * (1.0 - 0.7 * w.clouds) * (1.0 - 0.4 * w.fog),
            stars: self.stars * (1.0 - w.clouds),
            ink: self.ink,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Weather {
    pub clouds: f32,
    pub rain: f32,
    pub snow: f32,
    pub fog: f32,
    pub storm: f32,
}

impl Weather {
    pub fn falling(&self) -> bool {
        self.rain + self.snow + self.fog > 0.02
    }

    pub fn moving(&self) -> bool {
        self.clouds > 0.02 || self.falling()
    }
}

/// Where the window is in time: day of the year, minute of the local day, and the offset from UTC.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub day_of_year: i32,
    pub minute: i32,
    pub utc_offset_minutes: i32,
    pub unix: i64,
}

#[derive(Clone, Copy)]
pub struct Sun {
    pub elevation: f32,
    pub rising: bool,
}

impl Moment {
    /// Gothenburg until the real location is a setting.
    const LAT: f32 = 57.7;
    const LON: f32 = 11.97;

    pub fn sun(&self) -> Sun {
        let rad = std::f32::consts::PI / 180.0;
        let decl = -23.44 * (std::f32::consts::TAU / 365.0 * (self.day_of_year + 10) as f32).cos();
        let hour =
            (self.minute as f32 + 4.0 * Self::LON - self.utc_offset_minutes as f32) / 4.0 - 180.0;
        let (lat, dec) = (Self::LAT * rad, decl * rad);
        let s = lat.sin() * dec.sin() + lat.cos() * dec.cos() * (hour * rad).cos();
        Sun {
            elevation: s.asin() / rad,
            rising: hour < 0.0,
        }
    }

    /// Age of the moon as a fraction of its cycle; 0 is new, 0.5 full.
    pub fn moon(&self) -> f32 {
        const NEW_MOON: i64 = 947_182_440;
        const CYCLE: f64 = 29.530_588;
        let days = (self.unix - NEW_MOON) as f64 / 86_400.0;
        (days.rem_euclid(CYCLE) / CYCLE) as f32
    }

    /// The sky's colours; `light` days are pale, otherwise the window stays dark at noon too.
    pub fn palette(&self, light: bool) -> Palette {
        let noon = if light { DAY } else { NOON };
        let sun = self.sun();
        let e = sun.elevation;
        let low = if sun.rising { DAWN } else { DUSK };
        let keys = [(-12.0, NIGHT), (-6.0, BLUE), (-1.0, low), (4.0, GOLD)];
        if e <= keys[0].0 {
            return NIGHT;
        }
        if e >= 7.6 {
            return noon;
        }
        match keys.windows(2).find(|w| e <= w[1].0) {
            Some(w) => w[0].1.mixed(&w[1].1, (e - w[0].0) / (w[1].0 - w[0].0)),
            None => GOLD.mixed(&noon, ((e - 6.4) / 1.2).clamp(0.0, 1.0)),
        }
    }
}

const HOT: [Rgb; 4] = [
    [150.0, 104.0, 220.0],
    [230.0, 96.0, 140.0],
    [255.0, 112.0, 92.0],
    [255.0, 190.0, 104.0],
];

/// The voice colours, violet to amber across the window.
pub fn hot(t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0) * 3.0;
    let i = (t as usize).min(2);
    mix(HOT[i], HOT[i + 1], t - i as f32)
}
