//! A centered picture follows the pointer, but the document and undo
//! history only see one edit, on release.
use super::*;
use crate::{
    document::SnapshotToken,
    markdown::image_size::{MAX_WIDTH, MIN_WIDTH},
};
use egui::{
    PointerButton::Primary,
    Rect, Response,
    accesskit::{Action, ActionData},
};
use std::ops::Range;

const STEP: u16 = 16;

enum ResizeAction {
    Set(u16),
    Reset,
}

pub(super) struct Drag {
    token: SnapshotToken,
    block: BlockId,
    revision: u64,
    origin: f32,
    width: f32,
    limit: u16,
}

impl Drag {
    fn width_at(&self, x: f32) -> u16 {
        // Both edges move as the image stays centered.
        ((self.width + (x - self.origin) * 2.0).round() as u16).clamp(MIN_WIDTH, self.limit)
    }
}

pub(super) struct ResizeFrame {
    token: SnapshotToken,
    previous: Option<Drag>,
    pointer_x: Option<f32>,
    pub(super) drag: Option<Drag>,
    pub(super) claimed: bool,
    pub(super) edit: Option<ResizeEdit>,
}

impl ResizeFrame {
    pub(super) fn new(
        ui: &Ui,
        token: SnapshotToken,
        previous: Option<Drag>,
        cache: &RenderCache,
    ) -> Self {
        let pointer_x = ui.input(|i| {
            if i.key_pressed(Key::Escape)
                || !i.focused
                || !(i.pointer.primary_down() || i.pointer.primary_released())
            {
                None
            } else {
                i.pointer.interact_pos().map(|p| p.x)
            }
        });
        let previous = previous.filter(|drag| drag.token == token && pointer_x.is_some());
        if let Some(drag) = &previous
            && ui.input(|i| i.pointer.primary_released())
        {
            cache.request_image_check(token.document_id(), drag.block);
        }
        Self {
            token,
            claimed: previous.is_some(),
            previous,
            pointer_x,
            drag: None,
            edit: None,
        }
    }

    pub(super) fn preview(&self, id: BlockId) -> Option<(u64, u16)> {
        let drag = self.previous.as_ref().filter(|drag| drag.block == id)?;
        let x = self.pointer_x?;
        ((x - drag.origin).abs() >= 0.5).then(|| (drag.revision, drag.width_at(x)))
    }

    pub(super) fn show(
        &mut self,
        ui: &Ui,
        block: &markdown::MarkdownBlock,
        preview: &NativeBlockPreview,
        palette: AppPalette,
    ) {
        let NativePointerMapping::Image { layout, .. } = &preview.mapping else {
            return;
        };
        let current = layout.rect.width().round() as u16;
        let limit = (layout.max_width.floor() as u16).min(MAX_WIDTH);
        let mut action = None;
        let mut show_controls = false;

        if limit >= MIN_WIDTH {
            let rect = Rect::from_center_size(layout.rect.right_center(), egui::vec2(22.0, 32.0));
            let handle = ui
                .interact(
                    rect,
                    ui.id().with("image-width"),
                    egui::Sense::click_and_drag(),
                )
                .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal)
                .on_hover_text("左右拖动调整宽度，按 Esc 取消")
                .reveal_on_focus();
            self.claimed |=
                handle.is_pointer_button_down_on() || handle.clicked() || handle.dragged();

            if let Some(width) = keyboard_width(ui, &handle, current, limit) {
                action = Some(ResizeAction::Set(width));
            } else if let Some(drag) = self.previous.take_if(|d| d.block == block.id) {
                if drag.revision == layout.revision && drag.limit == limit {
                    self.claimed = true;
                    if handle.drag_stopped_by(Primary) {
                        if current != drag.width.round() as u16 {
                            action = Some(ResizeAction::Set(current.clamp(MIN_WIDTH, limit)));
                        }
                    } else if handle.is_pointer_button_down_on() {
                        self.drag = Some(drag);
                    }
                }
            } else if handle.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_pressed())
                && let Some(origin) = self.pointer_x
            {
                self.drag = Some(Drag {
                    token: self.token,
                    block: block.id,
                    revision: layout.revision,
                    origin,
                    width: layout.rect.width(),
                    limit,
                });
            }
            let dragging = self.drag.as_ref().is_some_and(|d| d.block == block.id);
            show_controls = dragging || handle.has_focus();
            if show_controls || ui.rect_contains_pointer(preview.rect) {
                paint_handle(
                    ui,
                    layout.rect,
                    palette,
                    dragging || handle.hovered() || handle.has_focus(),
                );
            }
        }

        if let Some(request) = toolbar(
            ui,
            preview.rect,
            layout,
            palette,
            show_controls,
            &mut self.claimed,
        ) {
            action = Some(request);
        }
        let width = match action {
            Some(ResizeAction::Set(width)) => Some(width),
            Some(ResizeAction::Reset) => None,
            None => return,
        };
        if let Some(replacement) = layout.size.replacement(width) {
            let start = block.range.start + layout.size.marker.start;
            self.edit = Some(ResizeEdit {
                range: start..start + layout.size.marker.len(),
                replacement,
                width,
            });
            self.claimed = true;
            ui.ctx().request_repaint();
        }
    }
}

pub(super) struct ResizeEdit {
    range: Range<usize>,
    replacement: String,
    width: Option<u16>,
}

impl ResizeEdit {
    pub(super) fn apply(
        self,
        editor: &mut EditorSurface,
        document: &mut Document,
        output: &mut EditorOutput,
    ) {
        let before = editor.editor_cursor.map(cursor_range_to_char_range);
        // Only ASCII characters are inserted or removed. Leave selections
        // before the comment alone and keep subsequent carets with their text.
        if let Some(cursor) = &mut editor.editor_cursor {
            let start = document.content[..self.range.start].chars().count();
            for index in [&mut cursor.primary.index.0, &mut cursor.secondary.index.0] {
                if *index >= start {
                    *index = start
                        + self.replacement.len()
                        + index.saturating_sub(start + self.range.len());
                }
            }
        }
        document.edit(EditKind::Format, before, |content| {
            content.replace_range(self.range, &self.replacement);
            editor.editor_cursor.map(cursor_range_to_char_range)
        });
        editor.invalidate_content();
        output.notice = self.width.map_or_else(
            || "已还原图片尺寸".to_owned(),
            |w| format!("图片宽度已调整为 {w} px"),
        );
    }
}

fn keyboard_width(ui: &Ui, handle: &Response, width: u16, limit: u16) -> Option<u16> {
    handle.widget_info(|| {
        egui::WidgetInfo::slider(ui.is_enabled(), f64::from(width), "调整图片宽度")
    });
    ui.ctx().accesskit_node_builder(handle.id, |node| {
        node.set_label("调整图片宽度");
        node.set_min_numeric_value(f64::from(MIN_WIDTH.min(width)));
        node.set_max_numeric_value(f64::from(limit.max(width)));
        node.set_numeric_value_step(1.0);
        node.add_action(Action::SetValue);
        if width < limit {
            node.add_action(Action::Increment);
        }
        if width > MIN_WIDTH {
            node.add_action(Action::Decrement);
        }
    });
    let focused = handle.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                handle.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    ui.input(|i| {
        for request in i.accesskit_action_requests(handle.id, Action::SetValue) {
            if let Some(ActionData::NumericValue(value)) = request.data
                && value.is_finite()
            {
                return Some((value.round() as u16).clamp(MIN_WIDTH, limit));
            }
        }
        let mut add = i.num_accesskit_action_requests(handle.id, Action::Increment);
        let mut sub = i.num_accesskit_action_requests(handle.id, Action::Decrement);
        if focused && !i.modifiers.command && !i.modifiers.alt {
            add += i.num_presses(Key::ArrowRight);
            sub += i.num_presses(Key::ArrowLeft);
        }
        if add == sub {
            return None;
        }
        let step = if i.modifiers.shift { STEP } else { 1 };
        let value = i64::from(width) + (add as i64 - sub as i64) * i64::from(step);
        Some(value.clamp(i64::from(MIN_WIDTH), i64::from(limit)) as u16)
    })
    .filter(|value| *value != width)
}

fn paint_handle(ui: &Ui, image: Rect, palette: AppPalette, highlighted: bool) {
    let painter = ui.painter();
    painter.rect_stroke(
        image.expand(1.5),
        3,
        Stroke::new(1.0, palette.accent),
        egui::StrokeKind::Outside,
    );
    let size = if highlighted {
        egui::vec2(9.0, 24.0)
    } else {
        egui::vec2(7.0, 20.0)
    };
    let grip = Rect::from_center_size(image.right_center(), size);
    painter.rect_filled(grip.expand(1.5), 6, palette.surface);
    painter.rect_filled(grip, 5, palette.accent);
}

fn toolbar(
    ui: &Ui,
    frame: Rect,
    layout: &ImageLayout,
    palette: AppPalette,
    show_controls: bool,
    claimed: &mut bool,
) -> Option<ResizeAction> {
    let width = layout.rect.width().round() as u16;
    let limit = (layout.max_width.floor() as u16).min(MAX_WIDTH);
    let visible = show_controls || ui.rect_contains_pointer(frame);
    let bar = layout.toolbar;
    if bar.width() < 60.0 {
        return None;
    }
    let full = bar.width() >= 116.0;
    let top = bar.left_top();
    let x = bar.center().x;
    let button = |name: &str, left: f32, w: f32, enabled: bool| {
        let rect = Rect::from_min_size(egui::pos2(left, top.y), egui::vec2(w, 28.0));
        let sense = if enabled {
            egui::Sense::click()
        } else {
            // Block the underlying source activation even at a size limit.
            egui::Sense::CLICK
        };
        let r = ui
            .interact(rect, ui.id().with(name), sense)
            .reveal_on_focus();
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
        ui.ctx().accesskit_node_builder(r.id, |n| {
            n.set_label(name);
            if !enabled {
                n.set_disabled();
            }
        });
        r
    };
    let down = full.then(|| {
        button("缩小图片", bar.left(), 28.0, width > MIN_WIDTH).on_hover_text("缩小 16 px")
    });
    let reset = button("还原图片尺寸", x - 30.0, 60.0, layout.size.width.is_some()).on_hover_text(
        match layout.size.width {
            Some(saved) if saved != width => {
                format!("已按页面缩放，设置宽度为 {saved} px。点击还原")
            }
            Some(_) => "点击还原图片尺寸".to_owned(),
            None => "自动适应页面".to_owned(),
        },
    );
    let up = full.then(|| {
        button(
            "放大图片",
            x + 30.0,
            28.0,
            width < limit && limit >= MIN_WIDTH,
        )
        .on_hover_text("放大 16 px")
    });
    let buttons = [down.as_ref(), Some(&reset), up.as_ref()];
    let focused = buttons.iter().flatten().any(|r| r.has_focus());
    *claimed |= buttons
        .iter()
        .flatten()
        .any(|r| r.clicked() || r.is_pointer_button_down_on());
    if visible || focused {
        let painter = ui.painter();
        painter.rect_filled(
            bar.translate(egui::vec2(0.0, 1.5)),
            7,
            egui::Color32::from_black_alpha(26),
        );
        painter.rect_filled(bar, 7, palette.surface);
        painter.rect_stroke(
            bar,
            7,
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Outside,
        );
        for (index, r) in buttons.into_iter().enumerate() {
            let Some(r) = r else { continue };
            let active = r.has_focus() || r.hovered() && r.sense.is_focusable();
            if active {
                painter.rect_filled(r.rect.shrink(2.0), 5, palette.accent_soft);
            }
            let color = if active {
                palette.accent
            } else if index == 1 || r.sense.is_focusable() {
                palette.text
            } else {
                palette.secondary
            };
            let center = r.rect.center();
            if index == 1 {
                painter.text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    format!("{width} px"),
                    FontId::proportional(12.0),
                    color,
                );
            } else {
                let stroke = Stroke::new(1.5, color);
                painter.hline(center.x - 5.0..=center.x + 5.0, center.y, stroke);
                if index == 2 {
                    painter.vline(center.x, center.y - 5.0..=center.y + 5.0, stroke);
                }
            }
        }
    }
    if reset.command_clicked() && layout.size.width.is_some() {
        Some(ResizeAction::Reset)
    } else if down.is_some_and(|r| r.command_clicked()) && width > MIN_WIDTH {
        Some(ResizeAction::Set(width.saturating_sub(STEP).max(MIN_WIDTH)))
    } else if up.is_some_and(|r| r.command_clicked()) && width < limit && limit >= MIN_WIDTH {
        Some(ResizeAction::Set(
            width.saturating_add(STEP).clamp(MIN_WIDTH, limit),
        ))
    } else {
        None
    }
}
