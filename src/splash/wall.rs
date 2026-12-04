//! The wall of the startup scene: a treemap of brushed metal blocks with copper seams on the
//! right of the window, after the launch art of the first release.
//!
//! The wall is laid out and shaded once for each window size, in whole physical pixels, as
//! images: lit, as the scan leaves it; dimmed, as it waits for the scan; its seams as light;
//! and the five file blocks of the folder the scan finds. The scene shows parts of them as the
//! scan passes. The renderer copies such parts pixel for pixel, so no frame shades the metal
//! again.

use super::Rgb;
use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, pos2};
use space_sniffer::i18n::Theme;

/// The wall fills the window from here, as a share of its width; a soft seam joins it to the
/// plain window colour on the left, under the title.
const WALL_FROM: f32 = 0.35;
const WALL_SEAM: f32 = 0.40;
/// The large folder the scan finds, as shares of the window.
const FOLDER: [f32; 4] = [0.717, 0.305, 0.901, 0.558];
/// The folder's file blocks, as shares of its inside, with their colours in the treemap.
const FILES: [([f32; 4], Rgb); 5] = [
    ([0., 0., 0.58, 1.], Rgb::hex(0x6572a3)),
    ([0.58, 0., 1., 0.49], Rgb::hex(0x976e4b)),
    ([0.58, 0.49, 0.86, 1.], Rgb::hex(0x485e7b)),
    ([0.86, 0.49, 1., 0.73], Rgb::hex(0x6877a4)),
    ([0.86, 0.73, 1., 1.], Rgb::hex(0x3e526e)),
];
/// Seam widths in points: the folder's frame, then by the depth of the split.
const FRAME_SEAM: f32 = 4.;
const SEAMS: [f32; 5] = [3., 3., 2.5, 2., 1.5];
/// The gap between the folder's file blocks, in points.
const FILE_GAP: f32 = 2.;
/// Blocks larger than this always divide; smaller ones choose how fine to go.
const TOP_GRAIN: f32 = 230.;
const COARSE_GRAIN: f32 = 56.;
const FINE_GRAIN: f32 = 13.;
/// A block below this size may turn into a cluster of fine blocks.
const CLUSTER: f32 = 132.;

/// A rectangle of whole physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Px {
    pub(super) x0: i32,
    pub(super) y0: i32,
    pub(super) x1: i32,
    pub(super) y1: i32,
}

impl Px {
    pub(super) const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub(super) fn width(self) -> i32 {
        self.x1 - self.x0
    }

    pub(super) fn height(self) -> i32 {
        self.y1 - self.y0
    }

    pub(super) fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub(super) fn points(self, ppp: f32) -> Rect {
        Rect::from_min_max(
            pos2(self.x0 as f32 / ppp, self.y0 as f32 / ppp),
            pos2(self.x1 as f32 / ppp, self.y1 as f32 / ppp),
        )
    }

    fn center(self) -> [f32; 2] {
        [
            (self.x0 + self.x1) as f32 * 0.5,
            (self.y0 + self.y1) as f32 * 0.5,
        ]
    }
}

/// The folder the scan finds, in a window of `size` pixels.
pub(super) fn folder(size: [i32; 2]) -> Px {
    let [w, h] = size.map(|side| side as f32);
    let [x0, y0, x1, y1] = FOLDER;
    Px::new(
        (w * x0).round() as i32,
        (h * y0).round() as i32,
        (w * x1).round() as i32,
        (h * y1).round() as i32,
    )
}

/// One block of the wall.
pub(super) struct Cell {
    /// The block with its share of the seams around it; the cells tile the window.
    pub(super) rect: Px,
    /// The share of the seam on each side: left, top, right and bottom.
    inset: [i32; 4],
    tone: f32,
    /// How far the steel leans toward periwinkle, as some blocks of the launch art do.
    tint: f32,
    /// Brushed top to bottom rather than side to side.
    upright: bool,
}

/// Where the blocks of the wall and the folder's file blocks are.
pub(super) struct Plan {
    pub(super) size: [i32; 2],
    pub(super) cells: Vec<Cell>,
    pub(super) folder: Px,
    /// The inside of the folder's frame, and its file blocks there.
    pub(super) inside: Px,
    pub(super) files: [Px; 5],
}

impl Plan {
    /// Lays out a wall of `size` pixels with `unit` pixels to a point. The same window size in
    /// points gives the same wall at any display scale.
    pub(super) fn new(size: [i32; 2], unit: f32) -> Self {
        let [w, h] = size;
        let folder = folder(size);
        let frame = px(FRAME_SEAM, unit);
        let (near, far) = (frame / 2, frame - frame / 2);
        let mut plan = Divider {
            rng: Rng(0x5eed_5ca1_ab1e_0042 ^ ((w as u64) << 32) ^ h as u64),
            unit,
            width: w as f32,
            cells: Vec::new(),
        };
        // The folder's frame runs on as the long seams of the wall.
        let regions = [
            (Px::new(0, 0, folder.x0, h), [0, 0, near, 0]),
            (Px::new(folder.x1, 0, w, h), [far, 0, 0, 0]),
            (
                Px::new(folder.x0, 0, folder.x1, folder.y0),
                [far, 0, near, near],
            ),
            (
                Px::new(folder.x0, folder.y1, folder.x1, h),
                [far, far, near, 0],
            ),
        ];
        for (rect, inset) in regions {
            if !rect.is_empty() {
                plan.divide(rect, inset, 1, TOP_GRAIN);
            }
        }
        let side = (folder.width().min(folder.height()) as f32 / unit / 3.).max(FINE_GRAIN);
        plan.divide(folder, [far, far, near, near], 2, side);
        let inside = Px::new(
            folder.x0 + far,
            folder.y0 + far,
            folder.x1 - near,
            folder.y1 - near,
        );
        let gap = px(FILE_GAP, unit);
        let files = FILES.map(|([l, t, r, b], _)| {
            let at =
                |share: f32, from: i32, length: i32| from + (length as f32 * share).round() as i32;
            Px::new(
                at(l, inside.x0, inside.width()) + gap,
                at(t, inside.y0, inside.height()) + gap,
                at(r, inside.x0, inside.width()) - gap,
                at(b, inside.y0, inside.height()) - gap,
            )
        });
        Self {
            size,
            cells: plan.cells,
            folder,
            inside,
            files,
        }
    }
}

fn px(points: f32, unit: f32) -> i32 {
    (points * unit).round().max(1.) as i32
}

struct Divider {
    rng: Rng,
    unit: f32,
    width: f32,
    cells: Vec<Cell>,
}

impl Divider {
    /// Splits `rect` like a treemap, the larger side first, until its blocks reach the grain.
    fn divide(&mut self, rect: Px, inset: [i32; 4], depth: usize, grain: f32) {
        let (w, h) = (
            rect.width() as f32 / self.unit,
            rect.height() as f32 / self.unit,
        );
        let (long, short) = (w.max(h), w.min(h));
        let grain = if grain == TOP_GRAIN && long < TOP_GRAIN {
            COARSE_GRAIN
        } else if grain == COARSE_GRAIN && long < CLUSTER {
            // Small clusters of fine blocks gather toward the right.
            let share = rect.center()[0] / self.width;
            let fine = 0.06 + 0.34 * smoothstep(0.45, 0.85, share);
            if self.rng.next() < fine {
                FINE_GRAIN
            } else {
                grain
            }
        } else {
            grain
        };
        let wide = w >= h;
        let across = if short >= 2.8 * grain && self.rng.next() < 0.2 {
            !wide
        } else {
            wide
        };
        let extent = if across { w } else { h };
        let stop = grain * (1.5 + 1.7 * self.rng.next());
        let slender = long > 2.7 * short;
        if (grain != TOP_GRAIN && long < stop && !slender) || extent < 2. * grain.min(64.) {
            self.leaf(rect, inset);
            return;
        }
        let margin = (grain.min(64.) / extent).max(0.26);
        let ratio = margin + (1. - 2. * margin) * self.rng.next();
        let seam = px(SEAMS[depth.min(SEAMS.len() - 1)], self.unit);
        let (near, far) = (seam / 2, seam - seam / 2);
        let [left, top, right, bottom] = inset;
        if across {
            let x = rect.x0 + (rect.width() as f32 * ratio).round() as i32;
            self.divide(
                Px::new(rect.x0, rect.y0, x, rect.y1),
                [left, top, near, bottom],
                depth + 1,
                grain,
            );
            self.divide(
                Px::new(x, rect.y0, rect.x1, rect.y1),
                [far, top, right, bottom],
                depth + 1,
                grain,
            );
        } else {
            let y = rect.y0 + (rect.height() as f32 * ratio).round() as i32;
            self.divide(
                Px::new(rect.x0, rect.y0, rect.x1, y),
                [left, top, right, near],
                depth + 1,
                grain,
            );
            self.divide(
                Px::new(rect.x0, y, rect.x1, rect.y1),
                [left, far, right, bottom],
                depth + 1,
                grain,
            );
        }
    }

    fn leaf(&mut self, rect: Px, inset: [i32; 4]) {
        let tone = 0.9 + 0.2 * self.rng.next();
        let large = rect.width().min(rect.height()) as f32 / self.unit > 30.;
        let tint = if large && self.rng.next() < 0.14 {
            0.6 + 0.3 * self.rng.next()
        } else {
            0.
        };
        let upright = self.rng.next() < 0.16;
        self.cells.push(Cell {
            rect,
            inset,
            tone,
            tint,
            upright,
        });
    }
}

/// A small deterministic generator, so a window size always gets the same wall.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// A hash of `x` in -1..1.
fn noise(x: u32) -> f32 {
    (hash(x) >> 8) as f32 / (1u32 << 23) as f32 - 1.
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// The colours of the wall in one theme.
struct Look {
    window: Rgb,
    /// The bare metal: its body, its lit edge and its shadow.
    body: Rgb,
    light: Rgb,
    dark: Rgb,
    periwinkle: Rgb,
    /// The floor of a seam and its copper.
    floor: Rgb,
    copper: Rgb,
    /// How much light the wall keeps until the scan reaches it.
    dim: f32,
    /// The light along the seams as the scan passes; on the light wall it also covers some of
    /// the metal, so it reads as warm rather than white.
    glow: Rgb,
    cover: f32,
    /// How strongly the brushing shows, and how dark the top and bottom edges get.
    grain: f32,
    vignette: f32,
    /// The light across the wall: a base, then its rise to the right and its fall downward.
    light_base: f32,
    light_right: f32,
    light_down: f32,
}

impl Look {
    fn of(theme: Theme) -> Self {
        let window = Rgb::of(theme.palette().background);
        match theme {
            Theme::Dark => Self {
                window,
                body: Rgb::hex(0x373c47),
                light: Rgb::hex(0x80889a),
                dark: Rgb::hex(0x14171d),
                periwinkle: Rgb::hex(0x6672a8),
                floor: Rgb::hex(0x0b0d11),
                copper: Rgb::hex(0xb06a36),
                dim: 0.6,
                glow: Rgb::hex(0xffad5c),
                cover: 0.,
                grain: 0.09,
                vignette: 0.24,
                light_base: 0.84,
                light_right: 0.26,
                light_down: 0.12,
            },
            Theme::Light => Self {
                window,
                body: Rgb::hex(0xc3c9d2),
                light: Rgb::hex(0xf7f9fc),
                dark: Rgb::hex(0x7e8796),
                periwinkle: Rgb::hex(0x9ea8d8),
                floor: Rgb::hex(0x6e6a68),
                copper: Rgb::hex(0xbc7440),
                dim: 0.8,
                glow: Rgb::hex(0xd8782a),
                cover: 0.5,
                grain: 0.05,
                vignette: 0.06,
                light_base: 0.95,
                light_right: 0.07,
                light_down: 0.05,
            },
        }
    }
}

/// Everything the shading shares between threads.
struct Shader<'a> {
    plan: &'a Plan,
    look: Look,
    unit: f32,
    /// How much of the wall shows at each column and row.
    reach: Vec<f32>,
    fall: Vec<f32>,
    /// The light across the wall at each column and row.
    light_x: Vec<f32>,
    light_y: Vec<f32>,
    /// The brushing: a value and a phase for each row and each column.
    rows: Vec<(f32, f32)>,
    columns: Vec<(f32, f32)>,
}

impl Shader<'_> {
    fn new(plan: &Plan, theme: Theme, unit: f32) -> Shader<'_> {
        let [w, h] = plan.size.map(|side| side.max(1) as usize);
        let look = Look::of(theme);
        let share = |index: usize, length: usize| (index as f32 + 0.5) / length as f32;
        let reach = (0..w)
            .map(|x| smoothstep(WALL_FROM, WALL_SEAM, share(x, w)))
            .collect();
        let fall = (0..h)
            .map(|y| {
                let s = share(y, h);
                let edge = (1. - smoothstep(0., 0.2, s)) + (1. - smoothstep(0., 0.2, 1. - s));
                1. - look.vignette * edge
            })
            .collect();
        let light_x = (0..w)
            .map(|x| look.light_base + look.light_right * share(x, w))
            .collect();
        let light_y = (0..h).map(|y| -look.light_down * share(y, h)).collect();
        // A streak is a few pixels tall; neighbouring streaks share some of their value.
        let streaks = |count: usize, seed: u32| -> Vec<(f32, f32)> {
            let fine: Vec<f32> = (0..count)
                .map(|i| noise(i as u32 ^ seed.wrapping_mul(0x9e37)))
                .collect();
            (0..count)
                .map(|i| {
                    let previous = fine[i.saturating_sub(1)];
                    let coarse = noise((i as u32 / 5) ^ seed.wrapping_add(77));
                    let value = 0.5 * fine[i] + 0.2 * previous + 0.3 * coarse;
                    let phase = (hash(i as u32 ^ seed.wrapping_add(13)) % 4096) as f32;
                    (value, phase)
                })
                .collect()
        };
        Shader {
            plan,
            look,
            unit,
            reach,
            fall,
            light_x,
            light_y,
            rows: streaks(h, 0x51),
            columns: streaks(w, 0x7a3),
        }
    }

    /// The brushing at a pixel, in -1..1, along rows or, for an upright block, columns.
    fn brushing(&self, x: usize, y: usize, upright: bool) -> f32 {
        let (along, across, lines) = if upright {
            (y, x, &self.columns)
        } else {
            (x, y, &self.rows)
        };
        let (value, phase) = lines[across];
        let length = 64. * self.unit;
        let p = (along as f32 + phase) / length;
        let i = p.floor();
        let f = p - i;
        let f = f * f * (3. - 2. * f);
        let key = (across as u32).wrapping_mul(0x2c1b_3c6d);
        let a = noise((i as u32).wrapping_add(key));
        let b = noise((i as u32 + 1).wrapping_add(key));
        let run = a + (b - a) * f;
        let speck = noise((along as u32).wrapping_mul(0x27d4_eb2d) ^ key) * 0.25;
        value * (0.65 + 0.35 * run) + 0.18 * run + speck
    }

    /// Shades the rows `rows` of `cell` into the images, which start at row `top`: lit, dimmed
    /// and the seams as light.
    fn cell(&self, cell: &Cell, rows: (i32, i32), top: i32, out: [&mut [Color32]; 3]) {
        let look = &self.look;
        let width = self.plan.size[0] as usize;
        let r = cell.rect;
        let [left, up, right, down] = cell.inset;
        let inner = Px::new(r.x0 + left, r.y0 + up, r.x1 - right, r.y1 - down);
        let bevel = (2.4 * self.unit).round().clamp(2., 5.) as i32;
        let metal = look.body.mix(look.periwinkle, cell.tint).scale(cell.tone);
        let [lit, dimmed, glow] = out;
        let core = 0.9 * self.unit;
        let halo = 2.6 * self.unit;
        for y in rows.0.max(r.y0)..rows.1.min(r.y1) {
            let row = (y - top) as usize * width;
            let yu = y as usize;
            // The distance to the seams above and below; window edges carry none.
            let vertical = [
                (up > 0).then(|| (y - r.y0) as f32 + 0.5),
                (down > 0).then(|| (r.y1 - y) as f32 - 0.5),
            ]
            .into_iter()
            .flatten()
            .fold(f32::MAX, f32::min);
            for x in r.x0..r.x1 {
                let xu = x as usize;
                let seam = [
                    (left > 0).then(|| (x - r.x0) as f32 + 0.5),
                    (right > 0).then(|| (r.x1 - x) as f32 - 0.5),
                ]
                .into_iter()
                .flatten()
                .fold(vertical, f32::min);
                let shine = ((-(seam / core).powi(2)).exp() + 0.32 * (-seam / halo).exp()).min(1.);
                let color = if inner.x0 <= x && x < inner.x1 && inner.y0 <= y && y < inner.y1 {
                    self.block(metal, inner, bevel, (x, y), cell.upright)
                } else {
                    self.seam(cell, inner, x, y)
                };
                let reach = self.reach[xu] * self.fall[yu];
                lit[row + xu] = look.window.mix(color, reach).opaque();
                dimmed[row + xu] = look.window.mix(color.scale(look.dim), reach).opaque();
                let amount = shine * reach;
                let [r, g, b] = look.glow.channels(amount);
                glow[row + xu] =
                    Color32::from_rgba_premultiplied(r, g, b, (amount * look.cover * 255.) as u8);
            }
        }
    }

    /// Brushed metal of `metal` inside `inner`, raised like a cushion and lit from the top left.
    fn block(&self, metal: Rgb, inner: Px, bevel: i32, (x, y): (i32, i32), upright: bool) -> Rgb {
        let look = &self.look;
        let (xu, yu) = (x as usize, y as usize);
        let u = (x - inner.x0) as f32 / inner.width().max(1) as f32;
        let v = (y - inner.y0) as f32 / inner.height().max(1) as f32;
        let brushing = self.brushing(xu, yu, upright);
        let light = self.light_x[xu] + self.light_y[yu];
        // A soft sheen, brighter toward the top left where the light comes from, and a little
        // shade near every edge.
        let sheen = 1.1 - 0.16 * (0.4 * u + 0.6 * v);
        let (toward_light, away) = (
            (x - inner.x0).min(y - inner.y0),
            (inner.x1 - 1 - x).min(inner.y1 - 1 - y),
        );
        let edge = toward_light.min(away);
        let hollow = 1. - smoothstep(0., 10. * self.unit, edge as f32);
        let color =
            metal.scale(sheen * light * (1. + look.grain * brushing) * (1. - 0.16 * hollow));
        // Bevels: lit along the top and the left, shaded along the bottom and the right.
        if edge >= bevel {
            return color;
        }
        let strength = 1. - edge as f32 / bevel as f32;
        if toward_light <= away {
            color.mix(metal.mix(look.light, 0.6), 0.75 * strength.powf(1.5))
        } else {
            color.mix(look.dark, strength * 0.8)
        }
    }

    fn seam(&self, cell: &Cell, inner: Px, x: i32, y: i32) -> Rgb {
        let look = &self.look;
        let r = cell.rect;
        // The distance to the centre line of the nearest seam, the share of that seam on this
        // side, and whether the block casts its shadow across it.
        let mut nearest = (f32::MAX, 0, false);
        let sides = [
            (x < inner.x0, (x - r.x0) as f32 + 0.5, cell.inset[0], false),
            (y < inner.y0, (y - r.y0) as f32 + 0.5, cell.inset[1], false),
            (x >= inner.x1, (r.x1 - x) as f32 - 0.5, cell.inset[2], true),
            (y >= inner.y1, (r.y1 - y) as f32 - 0.5, cell.inset[3], true),
        ];
        for (inside, d, share, shadow) in sides {
            if inside && d < nearest.0 {
                nearest = (d, share, shadow);
            }
        }
        let (distance, share, shadowed) = nearest;
        // Wide seams carry a bright copper core; hairlines between small blocks stay quieter.
        let weight = 0.55 + 0.45 * smoothstep(0.5, 1.4, share as f32 / self.unit);
        let core = (1. - (distance - 0.5) / (0.55 * self.unit + 0.3)).clamp(0., 1.);
        let shade = if shadowed { 0.7 } else { 1. };
        look.floor
            .scale(shade)
            .mix(look.copper.scale(weight), core * weight)
    }

    /// The folder's file blocks in their treemap colours, brushed and bevelled like the wall,
    /// in an image of the folder's inside; the gaps between them stay clear.
    fn files(&self) -> Vec<Color32> {
        let look = &self.look;
        let inside = self.plan.inside;
        let bevel = (2.4 * self.unit).round().clamp(2., 5.) as i32;
        let mut pixels = Vec::with_capacity((inside.width() * inside.height()).max(0) as usize);
        for y in inside.y0..inside.y1 {
            for x in inside.x0..inside.x1 {
                let file =
                    self.plan.files.iter().zip(FILES).find(|(rect, _)| {
                        rect.x0 <= x && x < rect.x1 && rect.y0 <= y && y < rect.y1
                    });
                pixels.push(file.map_or(Color32::TRANSPARENT, |(rect, (_, paint))| {
                    let color = self.block(paint.scale(1.08), *rect, bevel, (x, y), false);
                    let reach = self.reach[x as usize] * self.fall[y as usize];
                    look.window.mix(color, reach).opaque()
                }));
            }
        }
        pixels
    }
}

/// The wall images for one window size, display scale and theme.
pub(super) struct Wall {
    pub(super) plan: Plan,
    pub(super) ppp: f32,
    pub(super) theme: Theme,
    pub(super) lit: TextureHandle,
    pub(super) dimmed: TextureHandle,
    /// The seams as light, added over the wall as the scan passes.
    pub(super) glow: TextureHandle,
    /// The folder's file blocks, an image of its inside.
    pub(super) files: TextureHandle,
}

impl Wall {
    pub(super) fn new(ctx: &egui::Context, size: [i32; 2], ppp: f32, theme: Theme) -> Self {
        let plan = Plan::new(size, ppp);
        let ([lit, dimmed, glow], files) = shade(&plan, theme, ppp);
        let load = |name: &str, image| ctx.load_texture(name, image, TextureOptions::NEAREST);
        Self {
            lit: load("startup wall", lit),
            dimmed: load("startup wall waiting", dimmed),
            glow: load("startup wall seams", glow),
            files: load("startup folder", files),
            plan,
            ppp,
            theme,
        }
    }

    pub(super) fn fits(&self, size: [i32; 2], ppp: f32, theme: Theme) -> bool {
        self.plan.size == size && self.ppp == ppp && self.theme == theme
    }
}

/// Shades the images of the wall, a band of rows on each thread, and the folder's file blocks.
fn shade(plan: &Plan, theme: Theme, unit: f32) -> ([ColorImage; 3], ColorImage) {
    let [w, h] = plan.size.map(|side| side.max(1) as usize);
    let shader = Shader::new(plan, theme, unit);
    let mut images = [(); 3].map(|()| vec![Color32::TRANSPARENT; w * h]);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 8));
    let band = h.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let [lit, dimmed, glow] = &mut images;
        for (index, ((lit, dimmed), glow)) in lit
            .chunks_mut(band * w)
            .zip(dimmed.chunks_mut(band * w))
            .zip(glow.chunks_mut(band * w))
            .enumerate()
        {
            let shader = &shader;
            scope.spawn(move || {
                let top = (index * band) as i32;
                let bottom = top + (lit.len() / w) as i32;
                for cell in &shader.plan.cells {
                    if cell.rect.y1 > top && cell.rect.y0 < bottom {
                        shader.cell(
                            cell,
                            (top, bottom),
                            top,
                            [&mut *lit, &mut *dimmed, &mut *glow],
                        );
                    }
                }
            });
        }
    });
    let inside = plan.inside;
    let files = pad(
        &shader.files(),
        inside.width().max(1) as usize,
        inside.height().max(1) as usize,
    );
    (images.map(|pixels| pad(&pixels, w, h)), files)
}

/// The renderer copies a part of an image pixel for pixel only when the part ends before the
/// image's last column and row, so each image gets one more of each, repeating its edge.
pub(super) const PAD: i32 = 1;

pub(super) fn pad(pixels: &[Color32], w: usize, h: usize) -> ColorImage {
    if w == 0 || h == 0 || pixels.len() < w * h {
        return ColorImage::new([1, 1], vec![Color32::TRANSPARENT]);
    }
    let padded = PAD as usize;
    let stride = w + padded;
    let mut out = Vec::with_capacity(stride * (h + padded));
    for row in pixels
        .chunks_exact(w)
        .chain(std::iter::repeat_n(&pixels[(h - 1) * w..], padded))
    {
        out.extend_from_slice(row);
        out.extend(std::iter::repeat_n(row[w - 1], padded));
    }
    ColorImage::new([stride, h + padded], out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_tile_the_window_and_the_files_fill_the_folder() {
        for (size, unit) in [([1280, 760], 1.), ([1000, 650], 1.25), ([3840, 2100], 1.5)] {
            let plan = Plan::new(size, unit);
            let area: i64 = plan
                .cells
                .iter()
                .map(|cell| i64::from(cell.rect.width()) * i64::from(cell.rect.height()))
                .sum();
            assert_eq!(area, i64::from(size[0]) * i64::from(size[1]));
            for cell in &plan.cells {
                assert!(!cell.rect.is_empty());
                assert!(cell.rect.x0 >= 0 && cell.rect.y0 >= 0);
                assert!(cell.rect.x1 <= size[0] && cell.rect.y1 <= size[1]);
            }
            let folder = plan.folder;
            assert!((folder.x0 as f32 / size[0] as f32 - FOLDER[0]).abs() < 0.002);
            assert!((folder.y1 as f32 / size[1] as f32 - FOLDER[3]).abs() < 0.002);
            let inside = plan
                .cells
                .iter()
                .filter(|cell| {
                    cell.rect.x0 >= folder.x0
                        && cell.rect.x1 <= folder.x1
                        && cell.rect.y0 >= folder.y0
                        && cell.rect.y1 <= folder.y1
                })
                .count();
            assert!((2..=16).contains(&inside), "{inside} blocks in the folder");
            assert!(plan.cells.len() > 40, "{} blocks", plan.cells.len());
            for file in plan.files {
                assert!(!file.is_empty());
                assert!(file.x0 >= plan.inside.x0 && file.x1 <= plan.inside.x1);
                assert!(file.y0 >= plan.inside.y0 && file.y1 <= plan.inside.y1);
            }
        }
    }

    #[test]
    fn the_wall_leaves_the_title_on_plain_window_colour_in_both_themes() {
        let plan = Plan::new([640, 380], 1.);
        for theme in [Theme::Dark, Theme::Light] {
            let ([lit, dimmed, _], files) = shade(&plan, theme, 1.);
            let window = theme.palette().background;
            let distance = |image: &ColorImage, x: usize| {
                let stride = image.size[0];
                let (pixel, window) =
                    (image.pixels[190 * stride + x].to_array(), window.to_array());
                [0, 1, 2]
                    .map(|i| (i32::from(pixel[i]) - i32::from(window[i])).abs())
                    .into_iter()
                    .sum::<i32>()
            };
            for image in [&lit, &dimmed] {
                assert!(image.pixels.iter().all(|pixel| pixel.a() == 255));
                assert_eq!(distance(image, 200), 0);
                assert!(distance(image, 560) > 20);
            }
            // The scan brings the wall up from its waiting light.
            let brightness = |image: &ColorImage| -> u32 {
                image
                    .pixels
                    .iter()
                    .map(|pixel| u32::from(pixel.r()) + u32::from(pixel.g()))
                    .sum()
            };
            assert!(brightness(&dimmed) < brightness(&lit));
            assert!(files.pixels.iter().any(|pixel| pixel.a() == 255));
            assert!(files.pixels.iter().any(|pixel| pixel.a() == 0));
        }
    }
}
