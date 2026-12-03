//! Restores the Windows workspace within a monitor's usable desktop area.

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use winit::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event_loop::ActiveEventLoop,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

const DEFAULT_SIZE: LogicalSize<f64> = LogicalSize::new(1280.0, 760.0);
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(800.0, 520.0);

/// Retains the Windows fields of the legacy egui `window` storage value.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Placement {
    outer_position_pixels: Option<egui::Pos2>,
    inner_size_points: Option<egui::Vec2>,
    maximized: bool,
}

impl Placement {
    pub(crate) fn restore(&mut self, window: &Window, event_loop: &ActiveEventLoop, zoom: f32) {
        let Some(position) = self
            .outer_position_pixels
            .filter(|pos| pos.x.is_finite() && pos.y.is_finite())
            .map(|pos| PhysicalPosition::new(pos.x as i32, pos.y as i32))
            .or_else(|| window.outer_position().ok())
        else {
            return;
        };
        let Some(display) = MonitorInfo::nearest(position) else {
            return;
        };

        let scale = event_loop
            .available_monitors()
            .find(|monitor| monitor.position() == display.bounds.top_left())
            .map_or_else(|| window.scale_factor(), |monitor| monitor.scale_factor());
        let pixels_per_point = scale * f64::from(zoom);
        let frame = frame_size(window, (scale * 96.0).round() as u32);
        let preferred = self
            .inner_size_points
            .filter(|size| size.x.is_finite() && size.y.is_finite() && size.x > 0.0 && size.y > 0.0)
            .map_or(DEFAULT_SIZE, |size| {
                LogicalSize::new(f64::from(size.x), f64::from(size.y))
            });
        let (position, size, minimum) = display.work.fit(
            position,
            preferred.to_physical(pixels_per_point),
            MIN_SIZE.to_physical(pixels_per_point),
            frame,
        );
        window.set_outer_position(position);
        window.set_min_inner_size(Some(minimum));
        let _ = window.request_inner_size(size);
        self.store_normal(position, size.to_logical(pixels_per_point));
        if self.maximized {
            window.set_maximized(true);
        }
    }

    pub(crate) fn remember(&mut self, window: &Window, zoom: f32) {
        if window.is_visible() != Some(true) || window.is_minimized() == Some(true) {
            return;
        }
        self.maximized = window.is_maximized();
        if self.maximized || window.fullscreen().is_some() {
            return;
        }
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        if let Ok(position) = window.outer_position()
            && let Some(display) = MonitorInfo::nearest(position)
            && display.work.contains_title(
                position,
                window.outer_size().width,
                window.scale_factor(),
            )
        {
            self.store_normal(
                position,
                size.to_logical(window.scale_factor() * f64::from(zoom)),
            );
        }
    }

    fn store_normal(&mut self, position: PhysicalPosition<i32>, size: LogicalSize<f32>) {
        self.outer_position_pixels = Some(egui::pos2(position.x as f32, position.y as f32));
        self.inner_size_points = Some(egui::vec2(size.width, size.height));
    }
}

#[repr(C)]
#[derive(Default)]
struct ScreenRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl ScreenRect {
    fn top_left(&self) -> PhysicalPosition<i32> {
        PhysicalPosition::new(self.left, self.top)
    }

    fn fit(
        &self,
        position: PhysicalPosition<i32>,
        preferred: PhysicalSize<u32>,
        minimum: PhysicalSize<u32>,
        frame: PhysicalSize<u32>,
    ) -> (PhysicalPosition<i32>, PhysicalSize<u32>, PhysicalSize<u32>) {
        let width = self
            .right
            .abs_diff(self.left)
            .saturating_sub(frame.width)
            .max(1);
        let height = self
            .bottom
            .abs_diff(self.top)
            .saturating_sub(frame.height)
            .max(1);
        let minimum = PhysicalSize::new(minimum.width.min(width), minimum.height.min(height));
        let size = PhysicalSize::new(
            preferred.width.clamp(minimum.width, width),
            preferred.height.clamp(minimum.height, height),
        );
        let position = PhysicalPosition::new(
            position.x.clamp(
                self.left,
                self.left.saturating_add((width - size.width) as i32),
            ),
            position.y.clamp(
                self.top,
                self.top.saturating_add((height - size.height) as i32),
            ),
        );
        (position, size, minimum)
    }

    fn contains_title(&self, position: PhysicalPosition<i32>, width: u32, scale: f64) -> bool {
        let right = i64::from(position.x) + i64::from(width);
        let overlap = right.min(i64::from(self.right)) - i64::from(position.x.max(self.left));
        overlap >= (48.0 * scale).round() as i64
            && position.y >= self.top
            && i64::from(position.y) + (24.0 * scale).round() as i64 <= i64::from(self.bottom)
    }
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    size: u32,
    bounds: ScreenRect,
    work: ScreenRect,
    flags: u32,
}

impl MonitorInfo {
    fn nearest(position: PhysicalPosition<i32>) -> Option<Self> {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MonitorFromPoint(point: Point, flags: u32) -> *mut c_void;
            fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        }
        const MONITOR_DEFAULTTONEAREST: u32 = 2;
        let mut info = Self {
            size: std::mem::size_of::<Self>() as u32,
            ..Self::default()
        };
        // SAFETY: MonitorInfo matches MONITORINFO and its size is set for the call.
        // The returned handle is only used for this query and is never dereferenced.
        let ok = unsafe {
            let monitor = MonitorFromPoint(
                Point {
                    x: position.x,
                    y: position.y,
                },
                MONITOR_DEFAULTTONEAREST,
            );
            !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0
        };
        (ok && info.work.right > info.work.left && info.work.bottom > info.work.top).then_some(info)
    }
}

fn frame_size(window: &Window, dpi: u32) -> PhysicalSize<u32> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongW(window: *mut c_void, index: i32) -> i32;
        fn AdjustWindowRectExForDpi(
            rect: *mut ScreenRect,
            style: u32,
            has_menu: i32,
            ex_style: u32,
            dpi: u32,
        ) -> i32;
    }
    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        let hwnd = std::ptr::without_provenance_mut(handle.hwnd.get() as usize);
        let mut frame = ScreenRect::default();
        // SAFETY: the live winit HWND owns these styles. A writable RECT receives
        // the non-client insets for an empty client rect at the target DPI.
        let adjusted = unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            AdjustWindowRectExForDpi(&mut frame, style, 0, ex_style, dpi)
        };
        if adjusted != 0 {
            return PhysicalSize::new(
                frame.right.abs_diff(frame.left),
                frame.bottom.abs_diff(frame.top),
            );
        }
    }
    let outer = window.outer_size();
    let inner = window.inner_size();
    PhysicalSize::new(
        outer.width.saturating_sub(inner.width),
        outer.height.saturating_sub(inner.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_a_negative_monitor_and_reserves_the_taskbar_and_frame() {
        let area = ScreenRect {
            left: -1920,
            top: -150,
            right: -48,
            bottom: 880,
        };
        let (position, size, _) = area.fit(
            PhysicalPosition::new(-100, 860),
            PhysicalSize::new(1200, 780),
            PhysicalSize::new(800, 520),
            PhysicalSize::new(16, 40),
        );
        assert_eq!(size, PhysicalSize::new(1200, 780));
        assert_eq!(position, PhysicalPosition::new(-1264, 60));
        assert!(area.contains_title(position, size.width + 16, 1.0));
        assert!(!area.contains_title(PhysicalPosition::new(-32000, -32000), 1216, 1.0));
    }

    #[test]
    fn fits_an_oversized_saved_window_on_a_smaller_display() {
        let area = ScreenRect {
            left: 80,
            top: 0,
            right: 800,
            bottom: 568,
        };
        let (position, size, minimum) = area.fit(
            PhysicalPosition::new(20_000, -20_000),
            PhysicalSize::new(2000, 1800),
            PhysicalSize::new(1000, 650),
            PhysicalSize::new(20, 45),
        );
        assert_eq!(position, PhysicalPosition::new(80, 0));
        assert_eq!(size, PhysicalSize::new(700, 523));
        assert_eq!(minimum, size);
    }
}
