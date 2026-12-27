//! Use the monitor of the actual hidden window, including its native frame.
//! Center fresh windows and repair collapsed placements from older versions.
use eframe::egui::{Pos2, Rect, Vec2, ViewportCommand, ViewportInfo};

use super::RuporaApp;

const WINDOW_KEY: &str = "window";

// egui-winit clamps even a zero-sized minimized window to 64 points on
// restore. Normal editor windows are substantially larger on both axes.
fn collapsed(size: Vec2) -> bool {
    !size.is_finite() || size.min_elem() <= 64.0
}

// The five fields use the same units and serde format as egui-winit's
// WindowSettings. Only replace its record if Windows reported a collapsed
// window. Leave normal saves and future fields entirely to eframe.
#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Placement {
    inner_position_pixels: Option<Pos2>,
    outer_position_pixels: Option<Pos2>,
    fullscreen: bool,
    maximized: bool,
    inner_size_points: Option<Vec2>,
}

impl Placement {
    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        storage
            .and_then(|s| eframe::get_value::<Self>(s, WINDOW_KEY))
            .filter(|p| !p.inner_size_points.is_some_and(collapsed))
            .unwrap_or_default()
    }

    pub(super) fn observe(&mut self, view: &ViewportInfo, ctx: &eframe::egui::Context) {
        let (Some(inner), Some(outer)) = (view.inner_rect, view.outer_rect) else {
            return;
        };
        // raw_input_hook runs before egui adopts the monitor's new scale.
        let scale = view.native_pixels_per_point.map_or_else(
            || ctx.pixels_per_point(),
            |native| native * ctx.zoom_factor(),
        );
        if view.minimized == Some(true)
            || !inner.is_finite()
            || !outer.is_finite()
            || !outer.is_positive()
            || collapsed(inner.size())
            || !scale.is_finite()
            || scale <= 0.
        {
            return;
        }
        *self = Self {
            inner_position_pixels: Some((inner.min * scale).round()),
            outer_position_pixels: Some((outer.min * scale).round()),
            fullscreen: view.fullscreen.unwrap_or_default(),
            maximized: view.maximized.unwrap_or_default(),
            inner_size_points: Some(inner.size()),
        };
    }

    pub(super) fn preserve(&self, storage: &mut dyn eframe::Storage) {
        if eframe::get_value::<Self>(storage, WINDOW_KEY)
            .and_then(|p| p.inner_size_points)
            .is_some_and(collapsed)
        {
            eframe::set_value(storage, WINDOW_KEY, self);
        }
    }
}

#[cfg(windows)]
pub(super) fn place(ctx: &eframe::egui::Context, frame: &eframe::Frame) {
    let Some((outer, inner)) = ctx.input(|input| {
        let view = input.viewport();
        if view.fullscreen == Some(true)
            || view.maximized == Some(true)
            || view.minimized == Some(true)
        {
            return None;
        }
        Some((view.outer_rect?, view.inner_rect?))
    }) else {
        return;
    };
    let scale = ctx.pixels_per_point();
    let Some(work) = work_area(outer * scale) else {
        return;
    };
    // eframe's WindowSettings entry is independent of the editor session.
    let restored = Placement::load(frame.storage())
        .outer_position_pixels
        .is_some();
    fit(work / scale, outer, inner.size(), restored, |command| {
        ctx.send_viewport_cmd(command)
    });
}

#[cfg(windows)]
fn work_area(outer: Rect) -> Option<Rect> {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    };
    let bounds = RECT {
        left: outer.left().round() as i32,
        top: outer.top().round() as i32,
        right: outer.right().round() as i32,
        bottom: outer.bottom().round() as i32,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Both structures live through the calls, the output describes
    // its exact size, and we pass only the monitor returned by Windows.
    unsafe {
        let monitor = MonitorFromRect(&bounds, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
    }
    let work = info.rcWork;
    Some(Rect::from_min_max(
        eframe::egui::pos2(work.left as f32, work.top as f32),
        eframe::egui::pos2(work.right as f32, work.bottom as f32),
    ))
}

fn fit(
    work: Rect,
    outer: Rect,
    inner: Vec2,
    restored: bool,
    mut apply: impl FnMut(ViewportCommand),
) {
    if !work.is_positive() || !outer.is_positive() || !inner.is_finite() || inner.min_elem() <= 0.0
    {
        return;
    }
    let frame = (outer.size() - inner).max(Vec2::ZERO);
    let available = (work.size() - frame).floor();
    if !available.is_finite() || available.min_elem() < 64.0 {
        return;
    }
    let minimum = Vec2::from(RuporaApp::MIN_WINDOW_SIZE);
    let repair = collapsed(inner);
    let size = if repair {
        Vec2::from(RuporaApp::DEFAULT_WINDOW_SIZE)
    } else {
        inner
    }
    .min(available);
    if minimum.min(available) != minimum {
        apply(ViewportCommand::MinInnerSize(minimum.min(available)));
    }
    if size != inner {
        apply(ViewportCommand::InnerSize(size));
    }
    if !restored || repair {
        apply(ViewportCommand::OuterPosition(
            work.min + ((available - size) * 0.5).floor(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn layout(work: Rect, outer: Rect, inner: Vec2, restored: bool) -> (Rect, Vec2, Vec2) {
        let frame = outer.size() - inner;
        let mut pos = outer.min;
        let mut client = inner;
        let mut minimum = Vec2::from(RuporaApp::MIN_WINDOW_SIZE);
        fit(work, outer, inner, restored, |command| match command {
            ViewportCommand::MinInnerSize(s) => minimum = s,
            ViewportCommand::InnerSize(s) => client = s,
            ViewportCommand::OuterPosition(p) => pos = p,
            _ => unreachable!(),
        });
        (Rect::from_min_size(pos, client + frame), client, minimum)
    }

    #[test]
    fn a_fresh_window_does_not_lose_the_mode_buttons_behind_the_taskbar() {
        let work = Rect::from_min_size(pos2(0., 0.), vec2(1920., 1032.));
        let outer = Rect::from_min_size(pos2(182., 182.), vec2(1336., 899.));
        let inner = vec2(1320., 860.);
        assert!(outer.bottom() > work.bottom());
        let (placed, client, _) = layout(work, outer, inner, false);
        assert_eq!(client, inner);
        assert_eq!(placed.min, pos2(292., 66.));
        assert!(work.contains_rect(placed));
    }

    #[test]
    fn small_and_scaled_work_areas_include_the_native_frame() {
        for (origin, size, scale) in [
            (pos2(0., 0.), vec2(1366., 728.), 1.),
            (pos2(-1920., 60.), vec2(1920., 1020.), 1.25),
            (pos2(0., -1080.), vec2(1920., 1008.), 2.),
            (pos2(72., 0.), vec2(952., 768.), 1.5),
        ] {
            let work = Rect::from_min_size(origin, size) / scale;
            let outer = Rect::from_min_size(work.min, vec2(1336., 899.));
            let (placed, client, minimum) = layout(work, outer, vec2(1320., 860.), false);
            assert!(work.contains_rect(placed));
            assert!(client.x >= minimum.x && client.y >= minimum.y);
            assert!(client.x <= 1320. && client.y <= 860.);
            assert!((placed.center() - work.center()).abs().max_elem() < 2.);
        }
    }

    #[test]
    fn restores_a_collapsed_window_inside_the_current_work_area() {
        let inner = vec2(64., 64.);
        let outer = Rect::from_min_size(pos2(0., 0.), vec2(80., 103.));
        for (work, expected) in [
            (
                Rect::from_min_size(pos2(0., 0.), vec2(1920., 1032.)),
                vec2(1320., 860.),
            ),
            (
                Rect::from_min_size(pos2(-960., 40.), vec2(960., 504.)),
                vec2(944., 465.),
            ),
        ] {
            let (placed, client, minimum) = layout(work, outer, inner, true);
            assert_eq!(client, expected);
            assert!(client.x >= minimum.x && client.y >= minimum.y);
            assert!(work.contains_rect(placed));
            assert!((placed.center() - work.center()).abs().max_elem() < 2.);
        }
    }

    #[test]
    fn restored_and_unavailable_work_areas_do_not_recenter() {
        let work = Rect::from_min_size(pos2(0., 0.), vec2(1920., 1032.));
        let outer = Rect::from_min_size(pos2(243., 115.), vec2(975., 753.));
        for (work, restored) in [(work, true), (Rect::ZERO, false), (Rect::NOTHING, false)] {
            fit(work, outer, vec2(959., 714.), restored, |_| {
                panic!("unexpected window adjustment")
            });
        }
    }
}
