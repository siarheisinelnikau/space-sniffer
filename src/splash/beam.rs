//! The scan line and the leading edge of the closing wipe, rasterised once for each window
//! size, so each frame only copies them to their place.

use super::{Rgb, wall::pad};
use eframe::egui::{self, Color32, TextureHandle, TextureOptions};
use space_sniffer::i18n::Theme;

/// The scan line runs between these shares of the window height.
pub(super) const SPAN: (f32, f32) = (0.13, 0.87);
/// The warm trail the scan line leaves on the wall behind it, and how far its soft glow
/// reaches, in points.
const TRAIL: f32 = 34.;
const REACH: f32 = 70.;

/// One image with where its top left goes, relative to the line and the top of the window.
pub(super) struct Sprite {
    pub(super) texture: TextureHandle,
    pub(super) size: [i32; 2],
    pub(super) offset: [i32; 2],
}

pub(super) struct Beam {
    /// The copper scan line with its trail and its glow.
    pub(super) line: Sprite,
    /// The glowing copper edge of the wipe that hands over to the workspace.
    pub(super) edge: Sprite,
}

/// The colours of the light in one theme.
struct Look {
    copper: Rgb,
    hot: Rgb,
    /// On the light wall, light also covers some of what is below, so it reads as warm.
    cover: f32,
    gain: f32,
}

impl Look {
    fn of(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                copper: Rgb::hex(0xeeaf71),
                hot: Rgb::hex(0xfff0d8),
                cover: 0.,
                gain: 1.,
            },
            Theme::Light => Self {
                copper: Rgb::hex(0xd07a36),
                hot: Rgb::hex(0xffe2b8),
                cover: 0.6,
                gain: 0.9,
            },
        }
    }

    /// Light of `color` with `amount`, premultiplied.
    fn light(&self, color: Rgb, amount: f32) -> Color32 {
        let amount = (amount * self.gain).clamp(0., 1.);
        let [r, g, b] = color.channels(amount);
        Color32::from_rgba_premultiplied(r, g, b, (amount * self.cover * 255.) as u8)
    }
}

impl Beam {
    /// The light for a window of `size` pixels with `unit` pixels to a point.
    pub(super) fn new(ctx: &egui::Context, size: [i32; 2], unit: f32, theme: Theme) -> Self {
        let look = Look::of(theme);
        let height = size[1].max(1) as f32;
        let load = |name: &str, image| ctx.load_texture(name, image, TextureOptions::NEAREST);
        let reach = (REACH * unit).round() as i32;
        let trail = (TRAIL * unit).round() as i32;
        // The scan line, with soft ends a little beyond its span.
        let top = (height * (SPAN.0 - 0.03)).floor() as i32;
        let bottom = (height * (SPAN.1 + 0.03)).ceil() as i32;
        let line = Profile {
            behind: reach.max(trail),
            ahead: reach / 2,
            rows: (top, bottom),
            ends: Some((height * SPAN.0, height * SPAN.1, height * 0.025)),
            trail: trail as f32,
            glow: (REACH * unit * 0.45, 0.16),
            core: 0.75 * unit,
            middle: height * 0.5,
        };
        let edge = Profile {
            behind: reach / 2,
            ahead: reach / 2,
            rows: (0, size[1].max(1)),
            ends: None,
            trail: 0.,
            glow: (REACH * unit * 0.3, 0.28),
            core: unit,
            middle: height * 0.5,
        };
        Self {
            line: line.sprite(load("startup scan line", line.image(&look))),
            edge: edge.sprite(load("startup wipe edge", edge.image(&look))),
        }
    }
}

/// The shape of a vertical line of light, in pixels.
struct Profile {
    /// How far the image reaches behind (left of) and ahead of the line.
    behind: i32,
    ahead: i32,
    /// The rows the image covers.
    rows: (i32, i32),
    /// Where the line starts and ends, with the length of its soft ends.
    ends: Option<(f32, f32, f32)>,
    trail: f32,
    /// How far the soft glow reaches, and how bright it is.
    glow: (f32, f32),
    core: f32,
    middle: f32,
}

impl Profile {
    fn size(&self) -> [i32; 2] {
        [self.behind + self.ahead, self.rows.1 - self.rows.0]
    }

    fn sprite(&self, texture: TextureHandle) -> Sprite {
        Sprite {
            texture,
            size: self.size(),
            offset: [-self.behind, self.rows.0],
        }
    }

    fn image(&self, look: &Look) -> egui::ColorImage {
        let [w, h] = self.size().map(|side| side.max(1) as usize);
        let mut pixels = Vec::with_capacity(w * h);
        for row in 0..h {
            let y = (self.rows.0 + row as i32) as f32 + 0.5;
            let along = self.ends.map_or(1., |(top, bottom, soft)| {
                ((y - (top - soft)) / (2. * soft)).clamp(0., 1.)
                    * ((bottom + soft - y) / (2. * soft)).clamp(0., 1.)
            });
            // A little more light toward the middle of the window.
            let d = (y - self.middle) / (self.middle * 0.6);
            let middle = 0.8 + 0.2 * (-d * d).exp();
            for column in 0..w {
                let dx = column as f32 + 0.5 - self.behind as f32;
                let core = (-(dx / self.core).powi(2)).exp();
                let trail = if dx < 0. && self.trail > 0. {
                    0.38 * (1. + dx / self.trail).max(0.).powi(2)
                } else {
                    0.
                };
                let falloff = if dx < 0. { 1. } else { 0.7 };
                let glow = self.glow.1 * (-dx.abs() / self.glow.0).exp() * falloff;
                let warm = (trail + glow) * along * middle;
                let hot = core * along;
                let amount = (warm + hot).min(1.);
                let color = look.copper.mix(look.hot, hot / (warm + hot).max(1e-6));
                pixels.push(look.light(color, amount));
            }
        }
        pad(&pixels, w, h)
    }
}
