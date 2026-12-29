//! Keep the heading list responsive and independent of editor focus.
use super::*;
use crate::{document::SnapshotToken, editor::OutlinePosition, markdown::Heading};

#[derive(Default)]
pub(super) struct OutlineState {
    cached_line: Option<(SnapshotToken, usize, usize)>,
    last_active: Option<(u64, usize, bool)>,
}

impl OutlineState {
    fn current(&mut self, document: &Document, position: OutlinePosition) -> Option<usize> {
        let headings = &document.analysis.headings;
        if headings.is_empty() {
            return None;
        }
        let line = match position {
            OutlinePosition::Line(line) => line,
            OutlinePosition::Character(cursor) => {
                let token = document.snapshot_token();
                if let Some((cached, at, line)) = self.cached_line
                    && cached == token
                    && at == cursor
                {
                    line
                } else {
                    let byte = char_to_byte(&document.content, cursor);
                    let line = 1 + document.content.as_bytes()[..byte]
                        .iter()
                        .filter(|&&b| b == b'\n')
                        .count();
                    self.cached_line = Some((token, cursor, line));
                    line
                }
            }
        };
        headings
            .partition_point(|heading| heading.line <= line)
            .checked_sub(1)
    }
}

impl RuporaApp {
    pub(super) fn outline(&mut self, root: &mut Ui) {
        if !self.compact_navigation && !self.state.show_outline {
            self.outline_state.last_active = None;
            return;
        }
        let document = self.session.active();
        let headings = document
            .map(|doc| doc.analysis.headings.as_slice())
            .unwrap_or_default();
        let document_id = document.map_or(0, Document::id);
        let current = document.and_then(|doc| {
            self.outline_state.current(
                doc,
                self.editor_surface.outline_position(self.state.view_mode),
            )
        });
        // The pinned and floating outlines have independent scroll positions.
        let active = current.map(|index| (document_id, index, self.compact_navigation));
        let reveal = active != self.outline_state.last_active;
        self.outline_state.last_active = active;
        let mut jump = None;
        let palette = app_palette(self.state.dark);
        let panel = if self.compact_navigation {
            Panel::right("floating-outline")
                .exact_size(root.available_width())
                .resizable(false)
        } else {
            let editor_width = if self.state.view_mode == ViewMode::Split {
                shell::SPLIT_WIDTH
            } else {
                340.0
            };
            let maximum_width =
                (root.available_width() - editor_width).clamp(shell::OUTLINE_MIN, 300.0);
            let id = egui::Id::new("outline");
            let default = if root.available_width() < 768.0 {
                168.0
            } else {
                208.0
            };
            Panel::right(id)
                .default_size(shell::panel_width(root, id, default, maximum_width))
                .size_range(shell::OUTLINE_MIN..=maximum_width)
                .resizable(maximum_width > shell::OUTLINE_MIN)
        };
        panel
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.surface)
                    .inner_margin(Margin::symmetric(12, 26)),
            )
            .show(root, |ui| {
                // Preserve the chosen panel width even when there are no heading rows.
                ui.set_min_width(ui.available_width());
                let edge = ui.max_rect().left() - 12.0;
                ui.painter().vline(
                    edge,
                    ui.max_rect().y_range(),
                    egui::Stroke::new(1.0, palette.border),
                );
                ui.horizontal(|ui| {
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(17.0), egui::Sense::hover());
                    paint_app_icon(ui.painter(), mark, AppIcon::Outline, palette.accent);
                    ui.label(
                        RichText::new("文档大纲")
                            .size(13.0)
                            .strong()
                            .color(palette.text),
                    );
                    if !headings.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(headings.len().to_string())
                                    .size(12.0)
                                    .color(palette.secondary),
                            )
                            .on_hover_text("标题总数");
                        });
                    }
                });
                ui.add_space(10.0);
                if headings.is_empty() {
                    ui.label(
                        RichText::new("添加标题后可在这里跳转")
                            .small()
                            .color(palette.secondary),
                    );
                } else {
                    ScrollArea::vertical()
                        .id_salt(("outline-scroll", document_id))
                        .animated(false)
                        .show(ui, |ui| {
                            jump =
                                heading_list(ui, document_id, headings, current, reveal, palette);
                        });
                }
            });
        if let Some(index) = jump {
            if self.compact_navigation {
                root.close();
            }
            self.activate_heading(index);
        }
    }

    fn activate_heading(&mut self, index: usize) {
        let Some(document) = self.session.active_mut() else {
            return;
        };
        let headings = &document.analysis.headings;
        let Some(heading) = headings.get(index) else {
            return;
        };
        let mut line = heading.line;
        // Analysis is deferred during typing. Resolve the clicked heading in
        // the new snapshot only on activation, never on every keystroke.
        if document.derived_state_is_stale() {
            let heading = heading.clone();
            let matches = |h: &&Heading| h.level == heading.level && h.text == heading.text;
            let occurrence = headings[..index].iter().filter(matches).count();
            let count = headings.iter().filter(matches).count();
            document.refresh_derived_state();
            let headings = &document.analysis.headings;
            let mut updated = headings.iter().filter(matches);
            if updated.clone().count() != count {
                self.status = "标题已变化，请重新选择".to_owned();
                return;
            }
            if let Some(target) = updated.nth(occurrence) {
                line = target.line;
            }
        }
        self.jump_to_line(line);
    }
}

fn heading_list(
    ui: &mut Ui,
    document_id: u64,
    headings: &[Heading],
    current: Option<usize>,
    reveal: bool,
    palette: AppPalette,
) -> Option<usize> {
    const HEIGHT: f32 = 30.0;
    const STRIDE: f32 = HEIGHT + 2.0;
    let (_, rect) = ui.allocate_space(Vec2::new(
        ui.available_width(),
        STRIDE * headings.len() as f32 - 2.0,
    ));
    let clip = ui.clip_rect();
    let first = ((clip.top() - rect.top()) / STRIDE).floor() as usize;
    let end = ((clip.bottom() - rect.top()) / STRIDE).ceil() as usize;
    let first = first.saturating_sub(2).min(headings.len());
    let end = end.saturating_add(2).min(headings.len());
    let row = |i: usize| {
        egui::Rect::from_min_size(
            rect.min + Vec2::new(0.0, STRIDE * i as f32),
            Vec2::new(rect.width(), HEIGHT),
        )
    };
    let row_id = |i: usize| {
        let heading = &headings[i];
        // Keep the focused option and update its accessible name in place
        // when the title changes at the same position in the same document.
        ui.make_persistent_id(("heading", document_id, i, heading.line, heading.level))
    };
    ui.ctx().accesskit_node_builder(ui.id(), |node| {
        node.set_role(egui::accesskit::Role::ListBox);
        node.set_label("文档大纲");
        node.set_size_of_set(headings.len());
    });
    let mut jump = None;
    let mut focus = None;
    let mut focused = false;
    for i in first..end {
        let response = ui.interact(row(i), row_id(i), egui::Sense::click());
        let response = outline_row(ui, response, &headings[i], current == Some(i), palette);
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(egui::accesskit::Role::ListBoxOption);
            node.set_position_in_set(i + 1);
        });
        focused |= response.has_focus();
        if response.command_clicked() {
            jump = Some(i);
        } else if response.has_focus() && response.enabled() {
            let page = ((clip.height() / STRIDE).floor() as usize).max(1);
            focus = navigate(ui, headings, i, page);
        }
    }
    let animation = egui::style::ScrollAnimation::none();
    if let Some(i) = focus {
        ui.memory_mut(|memory| memory.request_focus(row_id(i)));
        ui.scroll_to_rect_animation(row(i), None, animation);
        ui.ctx().request_repaint();
    } else if reveal
        && !focused
        && let Some(i) = current
    {
        let target = row(i);
        let center = (!clip.intersects(target)).then_some(Align::Center);
        ui.scroll_to_rect_animation(target, center, animation);
    }
    jump
}

fn navigate(ui: &Ui, headings: &[Heading], i: usize, page: usize) -> Option<usize> {
    use Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, End, Home, PageDown, PageUp};
    let key = ui.input_mut(|input| {
        [
            ArrowDown, ArrowUp, ArrowLeft, ArrowRight, Home, End, PageUp, PageDown,
        ]
        .into_iter()
        .find(|key| input.consume_key(egui::Modifiers::NONE, *key))
    })?;
    ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    let last = headings.len() - 1;
    Some(match key {
        ArrowDown => (i + 1).min(last),
        ArrowUp => i.saturating_sub(1),
        Home => 0,
        End => last,
        PageUp => i.saturating_sub(page),
        PageDown => (i + page).min(last),
        ArrowLeft => (0..i)
            .rev()
            .find(|&n| headings[n].level < headings[i].level)
            .unwrap_or(i),
        ArrowRight if i < last && headings[i + 1].level > headings[i].level => i + 1,
        _ => i,
    })
}
