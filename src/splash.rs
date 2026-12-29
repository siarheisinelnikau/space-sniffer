//! The startup scene, after the launch art of the first release.
//!
//! The name of the application sits on the plain window colour at the left; to its right a wall
//! of brushed metal blocks with copper seams, laid out like a treemap, waits in low light. A thin
//! copper scan line sweeps across the wall. Behind it the wall comes up to full light, the seams
//! it crossed keep a warm afterglow, and a sheen runs over the larger blocks. Once the line has
//! crossed the large folder, its five files slide in, in their treemap colours, settling with a
//! slight spring, and its copper frame comes up. A wipe with a glowing copper edge then carries
//! the scene off to the right, over the workspace. A click or key press runs the wipe at once.
//!
//! The wall is shaded once for each window size (see [`wall`]). A frame only copies parts of its
//! images and of the light (see [`beam`]), so the CPU renderer keeps its pace.

mod beam;
mod wall;

use beam::Beam;
use eframe::egui::{
    self, Color32, FontId, Id, LayerId, Mesh, Order, Painter, Rect, Shape, Stroke, StrokeKind,
    TextureHandle, epaint::TextShape, pos2, vec2,
};
use space_sniffer::i18n::{Preferences, Theme};
use std::time::{Duration, Instant};
use wall::{Px, Wall};

/// The window shows the authored timeline from this point.
const ARTWORK_START: f32 = 0.;
const TITLE: (f32, f32) = (60., 460.);
const CAPTION: (f32, f32) = (180., 580.);
/// The scan line comes up at the edge of the wall, then sweeps across it.
const LINE_IN: (f32, f32) = (0., 140.);
const SWEEP: (f32, f32) = (80., 1080.);
/// Where the scan line starts and ends, as shares of the window width.
const BEAM_FROM: f32 = 0.34;
const BEAM_TO: f32 = 1.04;
/// A sheen runs over a large block as the line reaches it.
const SHEEN: f32 = 220.;
/// The seams cool down over this time after the line passes.
const AFTERGLOW: f32 = 160.;
/// The folder's files arrive one after another once the line has crossed its left edge.
const FILES_DELAY: f32 = 60.;
const FILE_STAGGER: f32 = 60.;
const FILE: f32 = 320.;
/// How far a file slides in from the right, in points.
const FILE_SLIDE: f32 = 18.;
const FRAME_UP: f32 = 300.;
/// The wipe carries the scene off to the right, over the workspace.
const WIPE: (f32, f32) = (1260., 1600.);
/// The workspace is laid out under the wall a little before the wipe, so the wipe never waits.
const PREPARE: f32 = 120.;
const END: f32 = 1600.;
/// A click or key press runs the wipe over this time.
const DISMISS: f32 = 340.;
/// The wall is copied in columns of this many pixels, a multiple of the renderer's tiles, so
/// only the columns the line or the wipe is crossing change from one frame to the next.
const COLUMN: i32 = 128;
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// Two frames this close together start the clock; it starts at the latest after the limit.
const STEADY: Duration = Duration::from_millis(50);
const SETTLE_LIMIT: Duration = Duration::from_millis(450);

const STANDARD: Curve = Curve(0.4, 0., 0.2, 1.);
const DECELERATE: Curve = Curve(0., 0., 0.2, 1.);
const SPRING: Curve = Curve(0.22, 1.18, 0.36, 1.);
const SWEEP_CURVE: Curve = Curve(0.45, 0., 0.6, 1.);
const WIPE_CURVE: Curve = Curve(0.5, 0., 0.25, 1.);

pub(crate) struct Splash {
    started: Option<Instant>,
    dismissed: Option<Instant>,
    first_present: Option<Instant>,
    last_present: Option<Instant>,
    stage: Option<Stage>,
}

impl Splash {
    pub(crate) fn new() -> Self {
        Self {
            started: None,
            dismissed: None,
            first_present: None,
            last_present: None,
            stage: None,
        }
    }

    /// The clock starts once frames reach the screen at a steady pace, so the slow first frames
    /// of a starting process do not swallow the opening of the scene.
    pub(crate) fn presented(&mut self, now: Instant) {
        if self.started.is_some() {
            return;
        }
        let first = *self.first_present.get_or_insert(now);
        let steady = self
            .last_present
            .is_some_and(|last| now.saturating_duration_since(last) <= STEADY);
        if steady || now.saturating_duration_since(first) >= SETTLE_LIMIT {
            self.started = Some(now);
        }
        self.last_present = Some(now);
    }

    /// Runs the ending from `now`.
    pub(crate) fn dismiss(&mut self, now: Instant) {
        self.dismissed.get_or_insert(now);
    }

    pub(crate) fn skip_requested(ctx: &egui::Context) -> bool {
        ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        pressed: true,
                        repeat: false,
                        ..
                    } | egui::Event::PointerButton { pressed: true, .. }
                )
            })
        })
    }

    /// The frame to show now, or `None` once the scene has ended.
    pub(crate) fn frame(&self, ctx: &egui::Context) -> Option<Frame> {
        let frame = self.frame_at(Instant::now())?;
        // egui subtracts its predicted frame time before notifying the host.
        let frame_lead = ctx.input(|input| Duration::from_secs_f32(input.predicted_dt));
        ctx.request_repaint_after(FRAME_INTERVAL + frame_lead);
        Some(frame)
    }

    /// Wall-clock time drives the scene: a late paint skips frames rather than stretching it.
    fn frame_at(&self, now: Instant) -> Option<Frame> {
        let since = |instant: Option<Instant>| {
            instant.map_or(0., |instant| {
                now.saturating_duration_since(instant).as_secs_f32() * 1000.
            })
        };
        let millis = (ARTWORK_START + since(self.started)).min(END);
        let dismissed = self
            .dismissed
            .map_or(0., |_| (since(self.dismissed) / DISMISS).min(1.));
        (millis < END && dismissed < 1.).then_some(Frame {
            millis,
            dismissed,
            settling: self.started.is_none(),
        })
    }

    /// The scene at `frame` in the current window. The wall is shaded again only when the
    /// window's size, scale or theme changes.
    pub(crate) fn scene(&mut self, ctx: &egui::Context, frame: Frame, theme: Theme) -> Scene<'_> {
        let viewport = ctx.content_rect();
        let (size, ppp) = raster_size(ctx, viewport);
        if !self
            .stage
            .as_ref()
            .is_some_and(|stage| stage.wall.fits(size, ppp, theme))
        {
            self.stage = Some(Stage::new(ctx, size, ppp, theme));
        }
        let stage = self.stage.as_ref().expect("the stage was just prepared");
        Scene::new(frame, viewport, stage)
    }
}

/// Leave room for the duplicated edge pixels. Scale only the artwork when the
/// viewport exceeds the renderer's texture limit, keeping layout in points.
fn raster_size(ctx: &egui::Context, viewport: Rect) -> ([i32; 2], f32) {
    let limit = ctx.input(|input| input.max_texture_side) as f32 - wall::PAD as f32;
    let ppp = ctx
        .pixels_per_point()
        .min(limit / viewport.size().max_elem().max(1.));
    let size =
        [viewport.width(), viewport.height()].map(|side| (side * ppp).round().max(1.) as i32);
    (size, ppp)
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    millis: f32,
    /// How far a click or key press has run the ending, 0..1.
    dismissed: f32,
    settling: bool,
}

impl Frame {
    /// The clock waits for steady frames. Meanwhile the workspace can be laid out under the
    /// wall, so the first frame of the wipe does not pay for its text.
    pub(crate) fn settling(self) -> bool {
        self.settling
    }
}

#[derive(Clone, Copy)]
struct Curve(f32, f32, f32, f32);

impl Curve {
    fn at(self, x: f32) -> f32 {
        if x <= 0. || x >= 1. {
            return x.clamp(0., 1.);
        }
        let value = |t: f32, p: f32, q: f32| {
            let u = 1. - t;
            3. * u * u * t * p + 3. * u * t * t * q + t * t * t
        };
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..17 {
            let mid = (lo + hi) * 0.5;
            if value(mid, self.0, self.2) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        value((lo + hi) * 0.5, self.1, self.3)
    }
}

fn span(t: f32, (from, to): (f32, f32)) -> f32 {
    ((t - from) / (to - from)).clamp(0., 1.)
}

fn ease(t: f32, range: (f32, f32)) -> f32 {
    STANDARD.at(span(t, range))
}

/// The scan line's position as a share of the window width.
fn beam(t: f32) -> f32 {
    BEAM_FROM + (BEAM_TO - BEAM_FROM) * SWEEP_CURVE.at(span(t, SWEEP))
}

/// When the scan line passes `share` of the window width.
fn passes(share: f32) -> f32 {
    if share <= BEAM_FROM {
        return SWEEP.0;
    }
    let (mut lo, mut hi) = SWEEP;
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if beam(mid) < share {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// A tint that scales a premultiplied image by `amount`.
fn gray(amount: f32) -> Color32 {
    let v = (amount.clamp(0., 1.) * 255.).round() as u8;
    Color32::from_rgba_premultiplied(v, v, v, v)
}

/// An opaque colour with channels in 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgb([f32; 3]);

impl Rgb {
    const fn hex(value: u32) -> Self {
        Self([
            ((value >> 16) & 255) as f32 / 255.,
            ((value >> 8) & 255) as f32 / 255.,
            (value & 255) as f32 / 255.,
        ])
    }

    fn of(color: Color32) -> Self {
        Self([color.r(), color.g(), color.b()].map(|channel| f32::from(channel) / 255.))
    }

    fn mix(self, other: Self, fraction: f32) -> Self {
        let fraction = fraction.clamp(0., 1.);
        Self(std::array::from_fn(|i| {
            self.0[i] + (other.0[i] - self.0[i]) * fraction
        }))
    }

    fn scale(self, factor: f32) -> Self {
        Self(self.0.map(|channel| channel * factor))
    }

    fn channels(self, opacity: f32) -> [u8; 3] {
        self.0
            .map(|channel| (channel.clamp(0., 1.) * opacity * 255.).round() as u8)
    }

    fn opaque(self) -> Color32 {
        let [r, g, b] = self.channels(1.);
        Color32::from_rgb(r, g, b)
    }

    fn alpha(self, opacity: f32) -> Color32 {
        let opacity = opacity.clamp(0., 1.);
        let [r, g, b] = self.channels(opacity);
        Color32::from_rgba_premultiplied(r, g, b, (opacity * 255.).round() as u8)
    }
}

/// The colours of the text and the light in one theme.
struct Look {
    paper: Rgb,
    muted: Rgb,
    copper: Rgb,
    sheen: Rgb,
    /// Light adds to the dark wall; on the light wall it also covers some of what is below, so
    /// it reads as warm rather than white.
    cover: f32,
    gain: f32,
    shadow: f32,
}

impl Look {
    fn of(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                paper: Rgb::hex(0xf2f2fa),
                muted: Rgb::hex(0xacb5ca),
                copper: Rgb::hex(0xeeaf71),
                sheen: Rgb::hex(0xfff0dc),
                cover: 0.,
                gain: 1.,
                shadow: 0.55,
            },
            Theme::Light => Self {
                paper: Rgb::hex(0x16263d),
                muted: Rgb::of(theme.palette().muted),
                copper: Rgb::hex(0xc8732f),
                sheen: Rgb::hex(0xffffff),
                cover: 0.55,
                gain: 0.85,
                shadow: 0.24,
            },
        }
    }

    /// `color` as light of `amount`.
    fn light(&self, color: Rgb, amount: f32) -> Color32 {
        let amount = (amount * self.gain).clamp(0., 1.);
        let [r, g, b] = color.channels(amount);
        Color32::from_rgba_premultiplied(r, g, b, (amount * self.cover * 255.).round() as u8)
    }
}

/// The wall and the light for the current window, with the time the scan line passes each
/// column of points.
struct Stage {
    wall: Wall,
    beam: Beam,
    passes: Vec<f32>,
}

impl Stage {
    fn new(ctx: &egui::Context, size: [i32; 2], ppp: f32, theme: Theme) -> Self {
        let wall = Wall::new(ctx, size, ppp, theme);
        let beam = Beam::new(ctx, size, ppp, theme);
        let width = size[0] as f32 / ppp;
        let passes = (0..=width.ceil() as usize + 1)
            .map(|x| passes(x as f32 / width))
            .collect();
        Self { wall, beam, passes }
    }

    fn pass(&self, x: f32) -> f32 {
        self.passes[(x.round().max(0.) as usize).min(self.passes.len() - 1)]
    }

    /// When the folder's files start to arrive: once the line has crossed its left edge.
    fn files_from(&self) -> f32 {
        self.pass(self.wall.plan.folder.points(self.wall.ppp).left()) + FILES_DELAY
    }
}

/// The part of `column` behind the scan line and the part still ahead of it, both right of the
/// wipe.
fn split(column: Px, scan: i32, wipe: i32) -> [Px; 2] {
    let x0 = column.x0.max(wipe);
    let at = scan.clamp(x0, column.x1.max(x0));
    [
        Px::new(x0, column.y0, at, column.y1),
        Px::new(at, column.y0, column.x1.max(at), column.y1),
    ]
}

/// One frame of the scene in a window.
pub(crate) struct Scene<'a> {
    t: f32,
    dismissed: f32,
    viewport: Rect,
    stage: &'a Stage,
    ppp: f32,
    /// How bright the scan line is.
    line: f32,
    /// How far the wipe has run, 0..1.
    wipe: f32,
}

impl<'a> Scene<'a> {
    fn new(frame: Frame, viewport: Rect, stage: &'a Stage) -> Self {
        let (t, d) = (frame.millis, frame.dismissed);
        Self {
            t,
            dismissed: d,
            viewport,
            stage,
            ppp: stage.wall.ppp,
            line: ease(t, LINE_IN)
                * (1. - span(t, (SWEEP.1 - 120., SWEEP.1)))
                * (1. - span(d, (0., 0.3))),
            wipe: WIPE_CURVE.at(span(t, WIPE).max(d)),
        }
    }

    /// Whether the workspace is drawn under the scene: for the wipe, and a little before it.
    pub(crate) fn shows_workspace(&self) -> bool {
        self.t >= WIPE.0 - PREPARE || self.dismissed > 0.
    }

    /// Where the wipe's edge is, in pixels: the scene shows only to its right.
    fn wipe_px(&self) -> i32 {
        (self.stage.wall.plan.size[0] as f32 * self.wipe).round() as i32
    }

    /// The scan line's position in points.
    fn beam_x(&self) -> f32 {
        self.viewport.left() + self.viewport.width() * beam(self.t)
    }

    pub(crate) fn paint(&self, ctx: &egui::Context, preferences: Preferences) {
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("startup-scene")));
        let look = Look::of(preferences.theme);
        let wipe = self.wipe_px();
        let [w, h] = self.stage.wall.plan.size;
        if wipe >= w {
            return;
        }
        let shown = Px::new(wipe, 0, w, h).points(self.ppp);
        let scene = painter.with_clip_rect(shown);
        self.wall(&scene);
        if self.wipe <= 0. {
            for cell in &self.stage.wall.plan.cells {
                self.sheen(&scene, &look, cell.rect);
            }
        }
        self.seam_light(&scene);
        self.files(&scene, &look);
        self.title(
            &scene,
            &look,
            preferences.language.text("Disk usage explorer"),
        );
        self.line(&scene);
        if self.wipe > 0. {
            self.edge(&painter.with_clip_rect(self.viewport), wipe);
        }
    }

    /// The wall in columns: lit behind the scan line, dimmed ahead of it, and gone left of the
    /// wipe. Each column keeps its own clipping rectangle, so the renderer reuses the columns
    /// neither the line nor the wipe is crossing.
    fn wall(&self, painter: &Painter) {
        let wall = &self.stage.wall;
        let [w, h] = wall.plan.size;
        let scan = (self.beam_x() * self.ppp).round() as i32;
        let wipe = self.wipe_px();
        for x in (0..w).step_by(COLUMN as usize) {
            let column = Px::new(x, 0, (x + COLUMN).min(w), h);
            let [lit, dimmed] = split(column, scan, wipe);
            if lit.is_empty() && dimmed.is_empty() {
                continue;
            }
            let painter = painter.with_clip_rect(column.points(self.ppp));
            for (part, texture) in [(lit, &wall.lit), (dimmed, &wall.dimmed)] {
                if !part.is_empty() {
                    painter.add(self.blit(texture, &[part], Color32::WHITE));
                }
            }
        }
    }

    /// A shape that copies `pieces` of a wall image to the same place, pixel for pixel.
    fn blit(&self, texture: &TextureHandle, pieces: &[Px], tint: Color32) -> Shape {
        let copies: Vec<_> = pieces
            .iter()
            .map(|piece| (*piece, [piece.x0, piece.y0], tint))
            .collect();
        self.copy(texture, self.stage.wall.plan.size, &copies)
    }

    /// A shape that copies parts of an image of `size` pixels (without its padding), each to
    /// the given top left and with its own tint. The renderer copies such rectangles pixel for
    /// pixel, which keeps a frame cheap.
    fn copy(
        &self,
        texture: &TextureHandle,
        size: [i32; 2],
        copies: &[(Px, [i32; 2], Color32)],
    ) -> Shape {
        let [w, h] = size.map(|side| (side + wall::PAD) as f32);
        let mut mesh = Mesh::with_texture(texture.id());
        for (source, [x, y], tint) in copies {
            let uv = Rect::from_min_max(
                pos2(source.x0 as f32 / w, source.y0 as f32 / h),
                pos2(source.x1 as f32 / w, source.y1 as f32 / h),
            );
            let target = Px::new(*x, *y, x + source.width(), y + source.height());
            mesh.add_rect_with_uv(target.points(self.ppp), uv, *tint);
        }
        // The renderer copies a rectangle directly only when more triangles follow it.
        mesh.indices.extend([0, 0, 0]);
        Shape::mesh(mesh)
    }

    /// A sheen over a large block as the scan line reaches it.
    fn sheen(&self, painter: &Painter, look: &Look, cell: Px) {
        let rect = cell.points(self.ppp);
        let wall_from = self.viewport.left() + self.viewport.width() * 0.36;
        if rect.width().min(rect.height()) < 48. || rect.left() < wall_from {
            return;
        }
        let reached = self.stage.pass(rect.left());
        let progress = span(self.t, (reached, reached + SHEEN));
        if progress <= 0. || progress >= 1. {
            return;
        }
        // Each block keeps its own clipping rectangle, so the renderer leaves the rest alone.
        let mut canvas = Canvas::default();
        canvas.glint(rect, progress, |amount| look.light(look.sheen, amount));
        painter.with_clip_rect(rect).extend(canvas.finish());
    }

    /// The light along the seams: just ahead of the line and in its afterglow. Narrow strips of
    /// the image of the seams as light each take their own brightness.
    fn seam_light(&self, painter: &Painter) {
        let wall = &self.stage.wall;
        let [w, h] = wall.plan.size;
        let ppp = self.ppp;
        let t = self.t;
        let beam = self.beam_x();
        let spill = 36.;
        let strip = (16. * ppp).round().max(4.) as i32;
        let copies: Vec<_> = (0..(w as u32).div_ceil(strip as u32) as i32)
            .filter_map(|k| {
                let piece = Px::new(k * strip, 0, ((k + 1) * strip).min(w), h);
                let x = (piece.x0 + piece.x1) as f32 * 0.5 / ppp;
                let passed = self.stage.pass(x);
                let after = if t >= passed {
                    (1. - (t - passed) / AFTERGLOW).max(0.).powi(2)
                } else {
                    0.
                };
                let ahead = x - beam;
                let near = if (0. ..spill).contains(&ahead) {
                    (1. - ahead / spill).powi(2)
                } else {
                    0.
                };
                let amount = 0.6 * after.max(near) * self.line;
                (amount > 0.01).then(|| (piece, [piece.x0, piece.y0], gray(amount)))
            })
            .collect();
        if !copies.is_empty() {
            painter.add(self.copy(&wall.glow, wall.plan.size, &copies));
        }
    }

    /// The folder's files slide in from the right one after another and settle with a slight
    /// spring, and the folder's copper frame comes up.
    fn files(&self, painter: &Painter, look: &Look) {
        let plan = &self.stage.wall.plan;
        let from = self.stage.files_from();
        let inside = plan.inside;
        let slide = FILE_SLIDE * self.ppp;
        let copies: Vec<_> = plan
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                let start = from + index as f32 * FILE_STAGGER;
                let arrived = span(self.t, (start, start + FILE));
                (arrived > 0.).then(|| {
                    let offset = ((1. - SPRING.at(arrived)) * slide).round() as i32;
                    let source = Px::new(
                        file.x0 - inside.x0,
                        file.y0 - inside.y0,
                        file.x1 - inside.x0,
                        file.y1 - inside.y0,
                    );
                    let fade = STANDARD.at(span(arrived, (0., 0.55)));
                    (source, [file.x0 + offset, file.y0], gray(fade))
                })
            })
            .collect();
        if !copies.is_empty() {
            painter
                .with_clip_rect(inside.points(self.ppp))
                .add(self.copy(
                    &self.stage.wall.files,
                    [inside.width(), inside.height()],
                    &copies,
                ));
        }
        let up = ease(self.t, (from, from + FRAME_UP));
        if up > 0. {
            self.frame(painter, look, plan.folder, up);
        }
    }

    /// The copper frame around the folder, with a soft glow and shadow around it.
    fn frame(&self, painter: &Painter, look: &Look, around: Px, strength: f32) {
        let rect = around.points(self.ppp);
        let spread = 12.;
        let mut canvas = Canvas::default();
        canvas.ring(
            rect,
            spread * 1.6,
            Rgb::hex(0).alpha(look.shadow * 0.7 * strength),
            Color32::TRANSPARENT,
        );
        canvas.ring(
            rect,
            spread,
            look.light(look.copper, 0.6 * strength),
            Color32::TRANSPARENT,
        );
        canvas.shape(Shape::rect_stroke(
            rect,
            2.,
            Stroke::new(2_f32, look.copper.alpha(strength)),
            StrokeKind::Middle,
        ));
        painter
            .with_clip_rect(rect.expand(spread * 1.6 + 2.))
            .extend(canvas.finish());
    }

    /// The name and the caption, on the plain window colour at the left; they rise in.
    fn title(&self, painter: &Painter, look: &Look, caption: &str) {
        let t = self.t;
        let shown = ease(t, TITLE);
        if shown <= 0. {
            return;
        }
        let v = self.viewport;
        let size = (v.width() * 0.045).clamp(34., 69.);
        let middle = v.top() + v.height() * 0.446;
        let name = painter.layout_no_wrap(
            "Space Sniffer".to_owned(),
            FontId::proportional(size),
            look.paper.opaque(),
        );
        let rise = 8. * (1. - DECELERATE.at(span(t, TITLE)));
        let name_at = pos2(
            v.left() + v.width() * 0.074,
            middle - name.size().y * 0.5 + rise,
        );
        let words = painter.layout_no_wrap(
            caption.to_owned(),
            FontId::proportional((size * 0.35).clamp(15., 22.)),
            look.muted.opaque(),
        );
        let caption_shown = ease(t, CAPTION);
        let caption_at = pos2(
            v.left() + v.width() * 0.076,
            middle + size * 0.83 - words.size().y * 0.5
                + 6. * (1. - DECELERATE.at(span(t, CAPTION))),
        );
        let bounds = Rect::from_min_max(
            pos2(name_at.x - 8., name_at.y - 12.),
            pos2(
                name_at.x + name.size().x.max(words.size().x) + 16.,
                caption_at.y + words.size().y + 16.,
            ),
        );
        let mut shapes = vec![Shape::Text(
            TextShape::new(name_at, name, Color32::WHITE).with_opacity_factor(shown),
        )];
        if caption_shown > 0. {
            shapes.push(Shape::Text(
                TextShape::new(caption_at, words, Color32::WHITE)
                    .with_opacity_factor(caption_shown),
            ));
        }
        // Its own clipping rectangle keeps the text apart from the moving light.
        painter.with_clip_rect(bounds).extend(shapes);
    }

    /// The copper scan line with its trail and glow.
    fn line(&self, painter: &Painter) {
        if self.line <= 0. {
            return;
        }
        let x = (self.beam_x() * self.ppp).round() as i32;
        self.sprite(painter, &self.stage.beam.line, x, self.line);
    }

    /// The glowing copper edge of the wipe; its glow falls on the workspace too.
    fn edge(&self, painter: &Painter, wipe: i32) {
        let strength = span(self.wipe, (0., 0.04)) * (1. - span(self.wipe, (0.9, 1.)));
        if strength > 0. {
            self.sprite(painter, &self.stage.beam.edge, wipe, strength);
        }
    }

    fn sprite(&self, painter: &Painter, sprite: &beam::Sprite, x: i32, amount: f32) {
        let [w, h] = sprite.size;
        painter.add(self.copy(
            &sprite.texture,
            sprite.size,
            &[(
                Px::new(0, 0, w, h),
                [x + sprite.offset[0], sprite.offset[1]],
                gray(amount),
            )],
        ));
    }
}

/// Builds vertex-coloured meshes, interleaved with ordinary shapes.
#[derive(Default)]
struct Canvas {
    shapes: Vec<Shape>,
    mesh: Mesh,
}

impl Canvas {
    fn flush(&mut self) {
        if !self.mesh.is_empty() {
            self.shapes
                .push(Shape::mesh(std::mem::take(&mut self.mesh)));
        }
    }

    fn shape(&mut self, shape: Shape) {
        self.flush();
        self.shapes.push(shape);
    }

    fn finish(mut self) -> Vec<Shape> {
        self.flush();
        self.shapes
    }

    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.mesh.add_triangle(a, b, c);
        self.mesh.add_triangle(a, c, d);
    }

    /// A band of `width` around the outside of `rect`, from `inner` at its edge to `outer`.
    fn ring(&mut self, rect: Rect, width: f32, inner: Color32, outer: Color32) {
        let wide = rect.expand(width);
        let corners = |r: Rect| {
            [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]
        };
        let base = self.mesh.vertices.len() as u32;
        for (p, q) in corners(rect).into_iter().zip(corners(wide)) {
            self.mesh.colored_vertex(p, inner);
            self.mesh.colored_vertex(q, outer);
        }
        for k in 0..4 {
            let (a, b) = (base + 2 * k, base + 2 * ((k + 1) % 4));
            self.quad(a, b, b + 1, a + 1);
        }
    }

    /// A broad diagonal sheen crossing `rect` at `progress` 0..1.
    fn glint(&mut self, rect: Rect, progress: f32, color: impl Fn(f32) -> Color32) {
        let direction = vec2(0.86, 0.5);
        let across = vec2(-direction.y, direction.x);
        let diagonal = rect.size().length();
        let half = (diagonal * 0.22).clamp(18., 60.);
        let extent = rect.width() * direction.x + rect.height() * direction.y;
        let center = rect.left_top() + direction * (-half + (extent + 2. * half) * progress);
        let strength = (std::f32::consts::PI * progress).sin() * 0.12;
        let base = self.mesh.vertices.len() as u32;
        for (offset, weight) in [
            (-half, 0.),
            (-half * 0.25, 0.7),
            (0., 1.),
            (half * 0.25, 0.7),
            (half, 0.),
        ] {
            let c = center + direction * offset;
            self.mesh
                .colored_vertex(c - across * diagonal, color(strength * weight));
            self.mesh
                .colored_vertex(c + across * diagonal, color(strength * weight));
        }
        for k in 0..4 {
            let a = base + 2 * k;
            self.quad(a, a + 1, a + 3, a + 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Pos2;

    fn viewports() -> [Rect; 3] {
        [
            Rect::from_min_size(Pos2::ZERO, vec2(1280., 760.)),
            Rect::from_min_size(Pos2::ZERO, vec2(800., 520.)),
            Rect::from_min_size(Pos2::ZERO, vec2(2560., 1400.)),
        ]
    }

    fn at(millis: f32) -> Frame {
        Frame {
            millis,
            dismissed: 0.,
            settling: false,
        }
    }

    fn stage(ctx: &egui::Context, viewport: Rect) -> Stage {
        let (size, ppp) = raster_size(ctx, viewport);
        Stage::new(ctx, size, ppp, Theme::Dark)
    }

    #[test]
    fn padded_splash_fits_wide_and_tall_texture_limits_without_cropping() {
        let ctx = egui::Context::default();
        let limit = ctx.input(|input| input.max_texture_side) as i32;
        for size in [vec2(3840., 2160.), vec2(2160., 3840.), vec2(1280., 760.)] {
            let ([w, h], scale) = raster_size(&ctx, Rect::from_min_size(Pos2::ZERO, size));
            assert!(w.max(h) + wall::PAD <= limit);
            assert!((w as f32 - scale * size.x).abs() <= 0.5);
            assert!((h as f32 - scale * size.y).abs() <= 0.5);
            if size.x == 1280. {
                assert_eq!(scale, 1.);
            }
        }
    }

    #[test]
    fn the_workspace_appears_only_as_the_wipe_runs() {
        let ctx = egui::Context::default();
        for viewport in viewports() {
            let stage = stage(&ctx, viewport);
            for millis in [ARTWORK_START, 400., 900., WIPE.0 - PREPARE - 1.] {
                let scene = Scene::new(at(millis), viewport, &stage);
                assert!(!scene.shows_workspace() && scene.wipe_px() == 0);
            }
            let starting = Scene::new(at(WIPE.0), viewport, &stage);
            assert!(starting.shows_workspace() && starting.wipe_px() == 0);
            let midway = Scene::new(at((WIPE.0 + WIPE.1) * 0.5), viewport, &stage).wipe_px();
            let late = Scene::new(at(END - 1.), viewport, &stage).wipe_px();
            assert!(0 < midway && midway < late && late <= viewport.width() as i32);
        }
    }

    #[test]
    fn every_file_lands_after_the_line_crosses_the_folder_and_before_the_wipe() {
        let ctx = egui::Context::default();
        for viewport in viewports() {
            let stage = stage(&ctx, viewport);
            let folder = stage.wall.plan.folder.points(stage.wall.ppp);
            let from = stage.files_from();
            assert!(beam(from) * viewport.width() >= folder.left());
            assert!(from + 4. * FILE_STAGGER + FILE <= WIPE.0);
            // The scan sweeps from left to right, from the edge of the wall past the window.
            assert!(stage.pass(viewport.width() * 0.5) < stage.pass(viewport.width() * 0.9));
            assert!(beam(SWEEP.1) * viewport.width() > viewport.right());
        }
    }

    #[test]
    fn the_wall_is_lit_behind_the_line_and_gone_behind_the_wipe() {
        let column = Px::new(256, 0, 384, 700);
        assert_eq!(split(column, 100, 0), [Px::new(256, 0, 256, 700), column]);
        assert_eq!(
            split(column, 300, 0),
            [Px::new(256, 0, 300, 700), Px::new(300, 0, 384, 700)]
        );
        assert_eq!(split(column, 900, 0), [column, Px::new(384, 0, 384, 700)]);
        let [lit, dimmed] = split(column, 900, 320);
        assert_eq!(lit, Px::new(320, 0, 384, 700));
        assert!(dimmed.is_empty());
        assert!(split(column, 900, 500).iter().all(|part| part.is_empty()));
    }

    #[test]
    fn a_late_paint_does_not_extend_the_scene() {
        let launch = Instant::now();
        let start = launch + Duration::from_millis(200);
        let mut splash = Splash::new();
        // A slow first frame holds the opening until frames come at a steady pace.
        splash.presented(launch);
        let waiting = splash.frame_at(start).unwrap();
        assert!(waiting.settling() && waiting.millis == ARTWORK_START);
        splash.presented(start - Duration::from_millis(30));
        splash.presented(start);
        assert!(!splash.frame_at(start).unwrap().settling());
        splash.presented(start + Duration::from_millis(500));
        let frame = splash.frame_at(start + Duration::from_millis(250)).unwrap();
        assert_eq!(frame.millis, ARTWORK_START + 250.);
        let last = Duration::from_secs_f32((END - ARTWORK_START - 1.) / 1000.);
        assert!(splash.frame_at(start + last).is_some());
        let end = Duration::from_secs_f32((END - ARTWORK_START + 1.) / 1000.);
        assert!(splash.frame_at(start + end).is_none());
        assert!(splash.frame_at(start + Duration::from_secs(5)).is_none());
    }

    #[test]
    fn a_click_runs_the_wipe_at_once() {
        let start = Instant::now();
        let mut splash = Splash::new();
        splash.presented(start);
        // Without steady frames the clock starts at the latest after the settling limit.
        splash.presented(start + SETTLE_LIMIT);
        assert_eq!(splash.started, Some(start + SETTLE_LIMIT));
        let click = start + Duration::from_millis(300);
        splash.dismiss(click);
        splash.dismiss(click + Duration::from_millis(100));
        let ctx = egui::Context::default();
        let viewport = viewports()[0];
        let stage = stage(&ctx, viewport);
        let early = splash.frame_at(click + Duration::from_millis(10)).unwrap();
        assert!(Scene::new(early, viewport, &stage).shows_workspace());
        let midway = splash.frame_at(click + Duration::from_millis(170)).unwrap();
        let scene = Scene::new(midway, viewport, &stage);
        assert!(scene.line <= 0. && scene.wipe_px() >= viewport.width() as i32 / 2);
        assert!(
            splash
                .frame_at(click + Duration::from_millis(340))
                .is_none()
        );
    }
}
