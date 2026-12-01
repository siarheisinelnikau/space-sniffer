//! Composes the startup treemap scan with a moving reveal and a workspace wipe.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, TextureHandle, Vec2,
};
use space_sniffer::i18n::Language;
use std::time::{Duration, Instant};

// Let the scan travel before the workspace wipes in during the last 220 ms.
const DURATION: Duration = Duration::from_millis(1340);
const HANDOFF: f32 = 1.0 - 220.0 / 1340.0;
// A 30 Hz scene is sufficient for its simple movement on the CPU renderer.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
const INK: Color32 = Color32::from_rgb(15, 20, 30);
const PAPER: Color32 = Color32::from_rgb(242, 242, 250);
const MUTED: Color32 = Color32::from_rgb(172, 181, 202);
const COPPER: Color32 = Color32::from_rgb(238, 175, 113);

pub(crate) struct Splash {
    art: TextureHandle,
    started: Option<Instant>,
}

impl Splash {
    pub(crate) fn load(ctx: &egui::Context) -> Self {
        let art = image::load_from_memory_with_format(
            include_bytes!("../assets/launch-map.png"),
            image::ImageFormat::Png,
        )
        .expect("Bundled startup artwork must decode")
        .into_rgba8();
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [art.width() as usize, art.height() as usize],
            art.as_raw(),
        );
        Self {
            art: ctx.load_texture("launch treemap", pixels, egui::TextureOptions::LINEAR),
            started: None,
        }
    }

    pub(crate) fn frame(&mut self, ctx: &egui::Context) -> Option<Frame> {
        let elapsed = self.started.get_or_insert_with(Instant::now).elapsed();
        if elapsed >= DURATION {
            return None;
        }
        ctx.request_repaint_after(FRAME_INTERVAL.min(DURATION - elapsed));
        Some(Frame {
            progress: elapsed.as_secs_f32() / DURATION.as_secs_f32(),
        })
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

    pub(crate) fn paint(&self, ctx: &egui::Context, frame: Frame, language: Language) {
        let rect = ctx.content_rect();
        let width = rect.width();
        let height = rect.height();
        let p = frame.progress;
        let x = |fraction| rect.left() + width * fraction;
        let y = |fraction| rect.top() + height * fraction;
        let wipe = ease(fraction(p, HANDOFF, 1.0));
        let scene = Rect::from_min_max(Pos2::new(x(wipe), rect.top()), rect.right_bottom());
        let painter = ctx
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("startup-scan"),
            ))
            .with_clip_rect(scene);
        painter.rect_filled(rect, 0.0, INK);

        // Keep the artwork fixed so the software renderer can retain unchanged tiles.
        let art_left = 0.35;
        let art_rect = Rect::from_min_max(Pos2::new(x(art_left), rect.top()), rect.right_bottom());
        let uv = Rect::from_min_max(Pos2::new(art_left, 0.0), Pos2::new(1.0, 1.0));
        let scan = x(0.34 + 0.68 * ease(fraction(p, 0.04, 0.76)));
        painter.image(self.art.id(), art_rect, uv, Color32::WHITE);
        let mut seam = egui::Mesh::default();
        seam.colored_vertex(art_rect.left_top(), INK);
        seam.colored_vertex(art_rect.left_bottom(), INK);
        seam.colored_vertex(Pos2::new(x(0.40), rect.top()), Color32::TRANSPARENT);
        seam.colored_vertex(Pos2::new(x(0.40), rect.bottom()), Color32::TRANSPARENT);
        seam.add_triangle(0, 1, 2);
        seam.add_triangle(2, 1, 3);
        painter.add(egui::Shape::mesh(seam));
        if scan < rect.right() {
            let unscanned = Rect::from_min_max(
                Pos2::new(scan.max(art_rect.left()), rect.top()),
                rect.right_bottom(),
            );
            painter.rect_filled(unscanned, 0.0, Color32::from_black_alpha(94));
            for step in (0..5).rev() {
                let end = scan - 6.0 * step as f32;
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(end - 6.0, y(0.13)), Pos2::new(end, y(0.87))),
                    0.0,
                    Color32::from_rgba_unmultiplied(238, 175, 113, 42 - step * 8),
                );
            }
            painter.line_segment(
                [Pos2::new(scan, y(0.13)), Pos2::new(scan, y(0.87))],
                Stroke::new(1.6_f32, COPPER),
            );
        }

        // After the scanner crosses the largest folder, reveal its file blocks.
        let reveal = ease(fraction(p, 0.42, 0.72));
        if reveal > 0.0 {
            let folder =
                Rect::from_min_max(Pos2::new(x(0.717), y(0.305)), Pos2::new(x(0.901), y(0.558)))
                    .shrink(4.0);
            let tiles = [
                ([0.0, 0.0, 0.58, 1.0], [101, 114, 163]),
                ([0.58, 0.0, 1.0, 0.49], [151, 110, 75]),
                ([0.58, 0.49, 0.86, 1.0], [72, 94, 123]),
                ([0.86, 0.49, 1.0, 0.73], [104, 119, 164]),
                ([0.86, 0.73, 1.0, 1.0], [62, 82, 110]),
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
                let translated = target.translate(Vec2::new((1.0 - amount) * 15.0, 0.0));
                painter.rect_filled(
                    translated,
                    2.0,
                    Color32::from_rgba_unmultiplied(r, g, b, (215.0 * amount) as u8),
                );
            }
            painter.rect_stroke(
                folder.expand(4.0),
                2.0,
                Stroke::new(2.0_f32, COPPER.gamma_multiply(reveal)),
                StrokeKind::Inside,
            );
        }

        let title_size = (width * 0.045).clamp(34.0, 69.0);
        painter.text(
            Pos2::new(x(0.074), y(0.446)),
            Align2::LEFT_CENTER,
            "Space Sniffer",
            FontId::proportional(title_size),
            PAPER,
        );
        painter.text(
            Pos2::new(x(0.076), y(0.446) + title_size * 0.83),
            Align2::LEFT_CENTER,
            language.text("Disk usage explorer"),
            FontId::proportional((title_size * 0.35).clamp(15.0, 22.0)),
            MUTED,
        );
        painter.text(
            Pos2::new(x(0.076), y(0.88)),
            Align2::LEFT_CENTER,
            language.text("Skip"),
            FontId::proportional(14.0),
            PAPER,
        );
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    progress: f32,
}

impl Frame {
    pub(crate) fn shows_workspace(self) -> bool {
        self.progress >= HANDOFF
    }
}

fn fraction(progress: f32, from: f32, to: f32) -> f32 {
    ((progress - from) / (to - from)).clamp(0.0, 1.0)
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}
