//! Monochrome marks on a 20-unit grid. Leave the paper unpainted so that the
//! same paths work over a selected tab, a button or either editor theme.

use eframe::egui::{
    self, Color32, Pos2, Rect, Shape, Stroke, StrokeKind, epaint::CubicBezierShape,
};

use super::AppIcon;

pub(crate) fn paint_app_icon(painter: &egui::Painter, rect: Rect, icon: AppIcon, color: Color32) {
    let scale = rect.width().min(rect.height()) / 20.0;
    let origin = rect.center() - egui::Vec2::splat(10.0 * scale);
    let p = |x, y| origin + egui::vec2(x, y) * scale;
    let width = match icon {
        AppIcon::Bold => 2.6,
        AppIcon::Italic | AppIcon::Heading => 2.0,
        _ => 1.6,
    };
    let stroke = Stroke::new(width * scale, color);
    let dot = |center, radius: f32| {
        painter.circle_filled(center, radius * scale, color);
    };
    let line = |points: &[Pos2]| {
        if let [first, .., last] = points {
            painter.line(points.to_vec(), stroke);
            dot(*first, width * 0.5);
            dot(*last, width * 0.5);
        }
    };
    let curve = |points: [Pos2; 4]| {
        painter.add(CubicBezierShape::from_points_stroke(
            points,
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    };
    let outline = |points| {
        painter.add(Shape::closed_line(points, stroke));
    };
    let fill = |points| {
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    let panel = |min, max| {
        painter.rect_stroke(
            Rect::from_min_max(min, max),
            1.8 * scale,
            stroke,
            StrokeKind::Middle,
        );
    };

    match icon {
        AppIcon::New => {
            line(&[p(3.0, 10.0), p(17.0, 10.0)]);
            line(&[p(10.0, 3.0), p(10.0, 17.0)]);
        }
        AppIcon::Folder => {
            line(&[
                p(2.5, 15.8),
                p(2.5, 4.0),
                p(7.4, 4.0),
                p(9.6, 6.2),
                p(16.0, 6.2),
            ]);
            outline(vec![p(2.5, 15.8), p(5.0, 9.2), p(18.0, 9.2), p(15.5, 15.8)]);
        }
        AppIcon::Save => {
            outline(vec![
                p(3.0, 3.0),
                p(13.2, 3.0),
                p(17.0, 6.8),
                p(17.0, 17.0),
                p(3.0, 17.0),
            ]);
            painter.rect_filled(Rect::from_min_max(p(6.3, 3.0), p(11.5, 7.4)), scale, color);
            line(&[p(6.6, 16.8), p(6.6, 11.0), p(13.4, 11.0), p(13.4, 16.8)]);
        }
        AppIcon::Sidebar => {
            panel(p(2.2, 3.5), p(17.8, 16.5));
            painter.rect_filled(Rect::from_min_max(p(2.2, 3.5), p(7.0, 16.5)), scale, color);
        }
        AppIcon::Outline => {
            for (y, end) in [(4.8, 17.0), (10.0, 13.5), (15.2, 16.0)] {
                dot(p(3.5, y), 1.2);
                line(&[p(7.5, y), p(end, y)]);
            }
        }
        AppIcon::Source => {
            line(&[p(5.8, 5.8), p(2.0, 10.0), p(5.8, 14.2)]);
            line(&[p(14.2, 5.8), p(18.0, 10.0), p(14.2, 14.2)]);
            line(&[p(11.6, 3.0), p(8.4, 17.0)]);
        }
        AppIcon::File => {
            outline(vec![
                p(4.0, 2.4),
                p(11.0, 2.4),
                p(16.0, 7.4),
                p(16.0, 17.6),
                p(4.0, 17.6),
            ]);
            fill(vec![p(10.5, 2.4), p(16.0, 7.9), p(10.5, 7.9)]);
            line(&[p(7.5, 12.4), p(12.5, 12.4)]);
        }
        AppIcon::Close => {
            line(&[p(5.0, 5.0), p(15.0, 15.0)]);
            line(&[p(15.0, 5.0), p(5.0, 15.0)]);
        }
        AppIcon::Search => {
            painter.circle_stroke(p(8.6, 8.6), 5.8 * scale, stroke);
            line(&[p(12.7, 12.7), p(17.3, 17.3)]);
        }
        AppIcon::WorkspaceSearch => {
            line(&[
                p(7.0, 16.0),
                p(2.0, 16.0),
                p(2.0, 3.5),
                p(7.6, 3.5),
                p(9.5, 5.4),
                p(17.5, 5.4),
                p(17.5, 8.0),
            ]);
            painter.circle_stroke(p(12.0, 12.2), 3.6 * scale, stroke);
            line(&[p(14.6, 14.8), p(18.0, 18.2)]);
        }
        AppIcon::Write => {
            // A steel nib, with the slit meeting the vent.
            outline(vec![
                p(3.0, 17.0),
                p(5.1, 7.6),
                p(10.6, 5.0),
                p(15.0, 9.4),
                p(12.4, 14.9),
            ]);
            fill(vec![p(9.9, 4.9), p(13.0, 1.8), p(18.2, 7.0), p(15.1, 10.1)]);
            line(&[p(3.4, 16.6), p(8.7, 11.3)]);
            dot(p(8.7, 11.3), 1.55);
        }
        AppIcon::Read => {
            for (edge, middle) in [(2.2, 6.6), (17.8, 13.4)] {
                for y in [3.5, 14.8] {
                    curve([p(edge, y), p(middle, y), p(middle, y), p(10.0, y + 1.9)]);
                }
                line(&[p(edge, 3.5), p(edge, 14.8)]);
            }
            line(&[p(10.0, 5.4), p(10.0, 16.7)]);
        }
        AppIcon::Split => {
            panel(p(2.2, 3.5), p(8.2, 16.5));
            panel(p(11.8, 3.5), p(17.8, 16.5));
        }
        AppIcon::More => {
            for x in [4.0, 10.0, 16.0] {
                dot(p(x, 10.0), 1.45);
            }
        }
        AppIcon::Refresh => {
            curve([p(16.4, 11.8), p(14.4, 19.3), p(3.3, 17.8), p(3.3, 10.0)]);
            curve([p(3.3, 10.0), p(3.3, 3.0), p(12.8, 0.5), p(16.5, 7.1)]);
            line(&[p(12.0, 7.1), p(16.5, 7.1), p(16.5, 2.6)]);
            dot(p(16.4, 11.8), 0.8);
        }
        AppIcon::Back | AppIcon::Forward => {
            let (tip, wing) = if matches!(icon, AppIcon::Back) {
                (3., 9.)
            } else {
                (17., 11.)
            };
            line(&[p(20. - tip, 10.), p(tip, 10.)]);
            line(&[p(wing, 4.), p(tip, 10.), p(wing, 16.)]);
        }
        AppIcon::ArrowUp | AppIcon::ArrowDown => {
            let (top, wing) = match icon {
                AppIcon::ArrowUp => (3.5, 8.7),
                _ => (16.5, 11.3),
            };
            let tip = p(10.0, top);
            line(&[p(10.0, 20.0 - top), tip]);
            line(&[p(4.8, wing), tip, p(15.2, wing)]);
        }
        AppIcon::Copy => {
            line(&[p(3.0, 12.0), p(3.0, 4.5), p(4.5, 3.0), p(12.0, 3.0)]);
            panel(p(6.7, 6.7), p(17.0, 17.0));
        }
        AppIcon::Check => line(&[p(3.3, 10.0), p(8.0, 14.7), p(16.7, 5.5)]),
        AppIcon::ChevronRight => line(&[p(7.5, 4.8), p(12.7, 10.0), p(7.5, 15.2)]),
        AppIcon::ChevronDown => line(&[p(4.8, 7.5), p(10.0, 12.7), p(15.2, 7.5)]),
        AppIcon::Undo | AppIcon::Redo => {
            let undo = matches!(icon, AppIcon::Undo);
            let arrow = |x, y| p(if undo { x } else { 20.0 - x }, y);
            line(&[arrow(7.0, 3.2), arrow(2.5, 7.7), arrow(7.0, 12.2)]);
            line(&[arrow(2.7, 7.7), arrow(10.5, 7.7)]);
            curve([
                arrow(10.5, 7.7),
                arrow(15.3, 7.7),
                arrow(17.3, 10.2),
                arrow(17.3, 15.7),
            ]);
            dot(arrow(17.3, 15.7), 0.8);
        }
        AppIcon::Bold => {
            line(&[p(10.0, 3.6), p(5.6, 3.6), p(5.6, 16.4), p(10.0, 16.4)]);
            line(&[p(5.6, 9.6), p(10.0, 9.6)]);
            curve([p(10.0, 3.6), p(15.5, 3.6), p(15.5, 9.6), p(10.0, 9.6)]);
            curve([p(10.0, 9.6), p(16.6, 9.6), p(16.6, 16.4), p(10.0, 16.4)]);
        }
        AppIcon::Italic => {
            line(&[p(8.5, 3.6), p(15.5, 3.6)]);
            line(&[p(12.0, 3.6), p(8.0, 16.4)]);
            line(&[p(4.5, 16.4), p(11.5, 16.4)]);
        }
        AppIcon::Strike => {
            curve([p(14.5, 5.2), p(12.5, 2.3), p(5.5, 2.6), p(5.5, 6.4)]);
            curve([p(5.5, 6.4), p(5.5, 10.6), p(14.5, 9.4), p(14.5, 13.6)]);
            curve([p(14.5, 13.6), p(14.5, 17.4), p(7.5, 17.7), p(5.5, 14.8)]);
            line(&[p(2.8, 10.0), p(17.2, 10.0)]);
            dot(p(14.5, 5.2), 0.8);
            dot(p(5.5, 14.8), 0.8);
        }
        AppIcon::Link => {
            for sign in [-1.0_f32, 1.0] {
                let link = |x, y| p(10.0 + sign * x, 10.0 + sign * y);
                line(&[link(-1.5, -3.5), link(1.4, -6.4)]);
                curve([
                    link(1.4, -6.4),
                    link(4.8, -9.8),
                    link(9.8, -4.8),
                    link(6.4, -1.4),
                ]);
                line(&[link(6.4, -1.4), link(3.5, 1.5)]);
            }
            line(&[p(7.2, 12.8), p(12.8, 7.2)]);
        }
        AppIcon::Quote => {
            for x in [6.0, 14.0] {
                dot(p(x, 7.8), 2.9);
                curve([
                    p(x + 2.0, 8.0),
                    p(x + 2.0, 11.0),
                    p(x + 0.4, 13.0),
                    p(x - 2.0, 14.8),
                ]);
                dot(p(x - 2.0, 14.8), 0.8);
            }
        }
        AppIcon::Code => {
            line(&[p(7.3, 5.0), p(2.3, 10.0), p(7.3, 15.0)]);
            line(&[p(12.7, 5.0), p(17.7, 10.0), p(12.7, 15.0)]);
        }
        AppIcon::Heading => {
            line(&[p(4.6, 3.6), p(4.6, 16.4)]);
            line(&[p(4.6, 10.0), p(15.4, 10.0)]);
            line(&[p(15.4, 3.6), p(15.4, 16.4)]);
        }
        AppIcon::Sun => {
            painter.circle_stroke(p(10.0, 10.0), 3.8 * scale, stroke);
            for x in [-1.0, 1.0] {
                line(&[p(10.0 + 6.5 * x, 10.0), p(10.0 + 8.2 * x, 10.0)]);
                line(&[p(10.0, 10.0 + 6.5 * x), p(10.0, 10.0 + 8.2 * x)]);
                for y in [-1.0, 1.0] {
                    line(&[
                        p(10.0 + 4.6 * x, 10.0 + 4.6 * y),
                        p(10.0 + 5.8 * x, 10.0 + 5.8 * y),
                    ]);
                }
            }
        }
        AppIcon::Moon => {
            curve([p(8.3, 2.9), p(6.7, 9.0), p(11.0, 13.3), p(17.1, 11.7)]);
            curve([p(17.1, 11.7), p(15.5, 19.4), p(4.4, 19.3), p(2.9, 11.4)]);
            curve([p(2.9, 11.4), p(2.2, 7.5), p(4.5, 3.8), p(8.3, 2.9)]);
            dot(p(8.3, 2.9), 0.8);
            dot(p(17.1, 11.7), 0.8);
        }
        AppIcon::Brand => {
            // The unpainted spine forks along the lifted page's lower fold.
            fill(vec![p(1.4, 4.2), p(9.1, 7.4), p(9.1, 18.5), p(1.4, 15.3)]);
            fill(vec![
                p(10.7, 15.7),
                p(10.7, 7.3),
                p(11.1, 5.5),
                p(12.1, 4.0),
                p(13.8, 2.9),
                p(17.9, 1.4),
                p(17.6, 5.0),
                p(16.6, 8.1),
            ]);
            fill(vec![p(11.0, 18.5), p(18.6, 8.8), p(18.6, 15.3)]);
        }
    }
}
