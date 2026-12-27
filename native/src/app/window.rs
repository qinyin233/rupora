//! Use the monitor of the actual hidden window, including its native frame.
//! Let eframe restore a prior placement. Only fresh windows need centering.
use eframe::egui::{Rect, Vec2, ViewportCommand};

use super::RuporaApp;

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
    let restored = frame
        .storage()
        .is_some_and(|data| data.get_string("window").is_some());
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
    let size = inner.min(available);
    if minimum.min(available) != minimum {
        apply(ViewportCommand::MinInnerSize(minimum.min(available)));
    }
    if size != inner {
        apply(ViewportCommand::InnerSize(size));
    }
    if !restored {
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
