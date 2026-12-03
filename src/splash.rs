//! Composes the startup treemap scan with a moving reveal and a workspace wipe.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, TextureHandle, Vec2,
};
use space_sniffer::i18n::{Preferences, Theme};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(1880);
const HANDOFF: Duration = Duration::from_millis(1560);
// A 30 Hz scene is sufficient for its simple movement on the CPU renderer.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
const COPPER: Color32 = Color32::from_rgb(238, 175, 113);

pub(crate) struct Splash {
    art: TextureHandle,
    scanner: TextureHandle,
    started: Option<Instant>,
}

impl Splash {
    pub(crate) fn load(ctx: &egui::Context) -> Self {
        Self {
            art: load_art(
                ctx,
                "launch treemap",
                include_bytes!("../assets/launch-map.png"),
            ),
            scanner: load_art(
                ctx,
                "launch scan head",
                include_bytes!("../assets/launch-scanner.png"),
            ),
            started: None,
        }
    }

    pub(crate) fn presented(&mut self, now: Instant) {
        self.started.get_or_insert(now);
    }

    pub(crate) fn frame(&self, ctx: &egui::Context) -> Option<Frame> {
        let elapsed = self.started.map_or(Duration::ZERO, |start| start.elapsed());
        if elapsed >= DURATION {
            return None;
        }
        // egui subtracts its predicted frame time before notifying the host.
        // Compensate so an otherwise idle scene advances at the intended rate.
        let frame_lead = ctx.input(|input| Duration::from_secs_f32(input.predicted_dt));
        ctx.request_repaint_after(FRAME_INTERVAL.min(DURATION - elapsed) + frame_lead);
        Some(Frame { elapsed })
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

    pub(crate) fn paint(&self, ctx: &egui::Context, frame: Frame, preferences: Preferences) {
        let rect = ctx.content_rect();
        let width = rect.width();
        let height = rect.height();
        let seconds = frame.elapsed.as_secs_f32();
        let x = |fraction| rect.left() + width * fraction;
        let y = |fraction| rect.top() + height * fraction;
        let wipe = ease(fraction(
            seconds,
            HANDOFF.as_secs_f32(),
            DURATION.as_secs_f32(),
        ));
        let scene = Rect::from_min_max(Pos2::new(x(wipe), rect.top()), rect.right_bottom());
        let painter = ctx
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("startup-scan"),
            ))
            .with_clip_rect(scene);
        let palette = preferences.theme.palette();
        let text = ctx.style().visuals.strong_text_color();
        painter.rect_filled(rect, 0.0, palette.background);

        // Keep the artwork fixed so the software renderer can retain unchanged tiles.
        let art_left = 0.35;
        let art_rect = Rect::from_min_max(Pos2::new(x(art_left), rect.top()), rect.right_bottom());
        let uv = Rect::from_min_max(Pos2::new(art_left, 0.0), Pos2::new(1.0, 1.0));
        painter.image(self.art.id(), art_rect, uv, Color32::WHITE);
        let mut seam = egui::Mesh::default();
        let edge = match preferences.theme {
            Theme::Light => 0.48,
            Theme::Dark => 0.40,
        };
        seam.colored_vertex(art_rect.left_top(), palette.background);
        seam.colored_vertex(art_rect.left_bottom(), palette.background);
        seam.colored_vertex(Pos2::new(x(edge), rect.top()), Color32::TRANSPARENT);
        seam.colored_vertex(Pos2::new(x(edge), rect.bottom()), Color32::TRANSPARENT);
        seam.add_triangle(0, 1, 2);
        seam.add_triangle(2, 1, 3);
        painter.add(egui::Shape::mesh(seam));
        let sweep = ease(fraction(seconds, 0.05, 0.80));
        let scan = x(0.47 + 0.34 * sweep);
        let beam = 1.0 - ease(fraction(seconds, 0.78, 1.14));
        if scan < rect.right() && beam > 0.0 {
            let unscanned = Rect::from_min_max(Pos2::new(scan, rect.top()), rect.right_bottom());
            painter.rect_filled(
                unscanned,
                0.0,
                Color32::from_black_alpha((88.0 * beam) as u8),
            );
            for step in (0..5).rev() {
                let end = scan - 9.0 * step as f32;
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(end - 9.0, y(0.21)), Pos2::new(end, y(0.77))),
                    0.0,
                    Color32::from_rgba_unmultiplied(
                        238,
                        175,
                        113,
                        (beam * (44 - step * 8) as f32) as u8,
                    ),
                );
            }
            painter.line_segment(
                [Pos2::new(scan, y(0.18)), Pos2::new(scan, y(0.79))],
                Stroke::new(1.7_f32, COPPER.gamma_multiply(beam)),
            );
        }

        // The selected folder unfolds from its embedded tile into a larger treemap.
        let reveal = fraction(seconds, 0.73, 1.46);
        if reveal > 0.0 {
            let embedded =
                Rect::from_min_max(Pos2::new(x(0.717), y(0.305)), Pos2::new(x(0.901), y(0.558)));
            let unfolded =
                Rect::from_min_max(Pos2::new(x(0.494), y(0.214)), Pos2::new(x(0.941), y(0.743)));
            let expand = ease(fraction(reveal, 0.17, 0.89));
            let plate = Rect::from_min_max(
                embedded.min.lerp(unfolded.min, expand),
                embedded.max.lerp(unfolded.max, expand),
            );
            let strength = ease(fraction(reveal, 0.0, 0.25));
            let folder = plate.shrink(5.0 + 3.0 * expand);
            painter.rect_filled(
                plate.translate(Vec2::new(4.0, 7.0)),
                4.0,
                Color32::from_black_alpha((145.0 * strength) as u8),
            );
            painter.rect_filled(
                plate,
                4.0,
                Color32::from_rgb(27, 35, 51).gamma_multiply(strength),
            );
            let tiles = [
                ([0.0, 0.0, 0.53, 1.0], [107, 124, 177]),
                ([0.53, 0.0, 1.0, 0.46], [170, 123, 81]),
                ([0.53, 0.46, 0.81, 1.0], [75, 100, 133]),
                ([0.81, 0.46, 1.0, 0.70], [124, 138, 179]),
                ([0.81, 0.70, 1.0, 1.0], [68, 87, 118]),
            ];
            for (index, ([left, top, right, bottom], [r, g, b])) in tiles.into_iter().enumerate() {
                let amount = ease(fraction(
                    reveal,
                    index as f32 * 0.10,
                    0.70 + index as f32 * 0.05,
                ));
                let a = Pos2::new(
                    folder.left() + folder.width() * left,
                    folder.top() + folder.height() * top,
                );
                let end = Pos2::new(
                    folder.left() + folder.width() * right,
                    folder.top() + folder.height() * bottom,
                );
                let target = Rect::from_min_max(a, end).shrink(2.0);
                let tile = Rect::from_center_size(
                    target.center() + Vec2::new((1.0 - amount) * 18.0, 0.0),
                    target.size() * (0.50 + 0.50 * amount),
                );
                painter.rect_filled(
                    tile,
                    2.0,
                    Color32::from_rgba_unmultiplied(r, g, b, (255.0 * amount) as u8),
                );
            }
            painter.rect_stroke(
                plate,
                4.0,
                Stroke::new(2.0_f32, COPPER.gamma_multiply(strength)),
                StrokeKind::Inside,
            );
        }

        if beam > 0.0 {
            let head_height = (height * 0.29).clamp(72.0, 192.0);
            let head = Rect::from_center_size(
                Pos2::new(scan, y(0.48)),
                Vec2::new(head_height * 0.352, head_height),
            );
            painter.image(
                self.scanner.id(),
                head,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE.gamma_multiply(beam),
            );
        }

        let title_size = (width * 0.045).clamp(34.0, 69.0);
        painter.text(
            Pos2::new(x(0.074), y(0.446)),
            Align2::LEFT_CENTER,
            "Space Sniffer",
            FontId::proportional(title_size),
            text,
        );
        painter.text(
            Pos2::new(x(0.076), y(0.446) + title_size * 0.83),
            Align2::LEFT_CENTER,
            preferences.language.text("Disk usage explorer"),
            FontId::proportional((title_size * 0.35).clamp(15.0, 22.0)),
            palette.muted,
        );
        painter.text(
            Pos2::new(x(0.076), y(0.88)),
            Align2::LEFT_CENTER,
            preferences.language.text("Skip"),
            FontId::proportional(14.0),
            text,
        );
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    elapsed: Duration,
}

impl Frame {
    pub(crate) fn shows_workspace(self) -> bool {
        self.elapsed >= HANDOFF
    }
}

fn load_art(ctx: &egui::Context, name: &str, png: &[u8]) -> TextureHandle {
    let art = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("Bundled startup artwork must decode")
        .into_rgba8();
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [art.width() as usize, art.height() as usize],
        art.as_raw(),
    );
    ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR)
}

fn fraction(progress: f32, from: f32, to: f32) -> f32 {
    ((progress - from) / (to - from)).clamp(0.0, 1.0)
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}
