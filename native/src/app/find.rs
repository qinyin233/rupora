//! Find and replace on the active document. Count matches without copying
//! the document or storing one range per hit.
use super::*;
pub(super) use crate::editing::find::FindIndex;
use crate::editing::find::MAX_LIVE_QUERY;
use std::task::Poll;

const SIDE_MARGIN: i8 = 20;
const FIELD_MIN: f32 = 110.0;
const ACTIONS_WIDTH: f32 = 278.0;
pub(super) const BAR_MIN: f32 = 2.0 * SIDE_MARGIN as f32 + FIELD_MIN + ACTIONS_WIDTH;

pub(super) struct PendingFind {
    selection: Option<std::ops::Range<usize>>,
    forward: bool,
}

impl RuporaApp {
    fn show_match_count(&mut self, ui: &mut Ui, palette: AppPalette) {
        // Resume only at the original selection. The index also checks the
        // document id, revision, query and case option before each retry.
        if let Some(jump) = self.pending_find.take()
            && self.session.active().is_some_and(|doc| {
                self.find_index
                    .valid_for(doc, &self.find_query, self.find_match_case)
            })
            && self.editor_surface.cursor().map(cursor_range_to_char_range) == jump.selection
            && !self.editor_surface.composing()
            && !self.dialog_open()
            && ui.memory(|m| {
                m.has_focus(FindField::Query.id()) || m.has_focus(FindField::Replacement.id())
            })
        {
            self.find_match(jump.forward);
        }
        let Some(doc) = self.session.active() else {
            self.find_index = FindIndex::default();
            return;
        };
        // Pasting a very large search term must not allocate a second copy
        // or trigger a full scan every frame. Explicit searches still work.
        if self.find_query.is_empty() || self.find_query.len() > MAX_LIVE_QUERY {
            self.find_index = FindIndex::default();
            return;
        }
        // Short queries with few hits can finish several chunks in the same
        // frame. Bound the work even on a very fast machine.
        let start = Instant::now();
        let mut count = None;
        for _ in 0..8 {
            count = self
                .find_index
                .advance(doc, &self.find_query, self.find_match_case);
            if count.is_some() || start.elapsed() >= Duration::from_millis(2) {
                break;
            }
        }
        if self.pending_find.is_some() {
            ui.ctx().request_repaint();
        }
        let selection = self
            .editor_surface
            .cursor()
            .map(cursor_range_to_char_range)
            .unwrap_or_default();
        let current = self.find_index.ordinal(&doc.content, selection);
        let label = match count {
            _ if self.pending_find.is_some() => "定位中…".to_owned(),
            None => {
                ui.ctx().request_repaint();
                "统计中…".to_owned()
            }
            Some(0) => "无匹配".to_owned(),
            Some(n) => current.map_or_else(|| format!("{n} 处"), |i| format!("{i} / {n}")),
        };
        let color = if count == Some(0) {
            palette.accent
        } else {
            palette.secondary
        };
        let result =
            ui.add(egui::Label::new(RichText::new(&label).size(12.0).color(color)).truncate());
        ui.ctx().accesskit_node_builder(result.id, |node| {
            node.set_role(egui::accesskit::Role::Status);
            node.set_label(format!("匹配结果：{label}"));
            node.set_live(egui::accesskit::Live::Polite);
        });
        result.on_hover_text(format!(
            "{label} · 按全部替换的规则统计，不重复计算重叠部分。"
        ));
    }

    pub(super) fn open_find(&mut self, field: FindField) {
        if self.command_palette_open {
            self.close_command_palette();
        }
        self.editor_surface.cancel_focus_request();
        self.find_open = true;
        self.find_focus_requested = Some(FindFocus::SelectAll(if self.find_query.is_empty() {
            FindField::Query
        } else {
            field
        }));
    }

    pub(super) fn close_find(&mut self) {
        self.find_open = false;
        self.pending_find = None;
        self.find_index = FindIndex::default();
        self.find_focus_requested = None;
        self.refocus_editor();
    }

    pub(super) fn find_match(&mut self, forward: bool) {
        self.seek_match(forward, self.find_open);
    }

    pub(super) fn seek_match(&mut self, forward: bool, can_defer: bool) {
        self.pending_find = None;
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.find_query.is_empty() {
            self.status = "请输入查找内容".to_owned();
            return;
        }
        let selection = self.editor_surface.cursor().map(cursor_range_to_char_range);
        let from = selection
            .as_ref()
            .map(|s| if forward { s.end } else { s.start })
            .unwrap_or(if forward { 0 } else { usize::MAX });
        let doc = &self.session[index];
        let found = if self.find_query.len() <= MAX_LIVE_QUERY {
            loop {
                match self.find_index.navigate(
                    doc,
                    &self.find_query,
                    self.find_match_case,
                    from,
                    forward,
                ) {
                    Poll::Ready(hit) => break hit,
                    Poll::Pending if can_defer => {
                        self.pending_find = Some(PendingFind { selection, forward });
                        return;
                    }
                    // F3 from the document must resolve before the editor
                    // consumes any text in the same input batch.
                    Poll::Pending => {}
                }
            }
        } else if forward {
            editing::find_next(&doc.content, &self.find_query, from, self.find_match_case)
        } else {
            editing::find_previous(&doc.content, &self.find_query, from, self.find_match_case)
        };

        if let Some(range) = found {
            self.navigate(|app| {
                if app.find_open && app.find_query.len() <= MAX_LIVE_QUERY {
                    app.editor_surface.select_match(range);
                } else {
                    // Without live marks the reading pane cannot show a selection.
                    if app.state.view_mode == ViewMode::Preview {
                        app.execute(AppCommand::SetView(ViewMode::Edit));
                    }
                    app.queue_editor_selection(range);
                }
            });
            self.status = "已找到匹配项".to_owned();
        } else {
            self.status = if self.find_query.len() <= 96 {
                format!("未找到“{}”", self.find_query)
            } else {
                "未找到匹配项".to_owned()
            };
        }
    }

    pub(super) fn replace_current(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        let selection = self.active_selection(index);
        if !editing::selection_matches(
            &self.session[index].content,
            selection.clone(),
            &self.find_query,
            self.find_match_case,
        ) {
            self.find_match(true);
            return;
        }
        let mut cursor = selection.clone();
        let before = self.editor_surface.history_selection(selection.clone());
        let changed =
            self.session[index].edit_with_selection(EditKind::Replace, before, |content| {
                cursor = editing::replace_range(content, selection, &self.replace_query);
                Some(cursor.clone())
            });
        self.finish_document_edit(self.session[index].id(), Some(cursor));
        self.find_match(true);
        self.status = if changed {
            "已替换 1 处".to_owned()
        } else {
            "替换内容相同，文稿未变化".to_owned()
        };
    }

    pub(super) fn replace_all_matches(&mut self) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.find_query.is_empty() {
            self.status = "请输入查找内容".to_owned();
            return;
        }
        let source = &self.session[index].content;
        // Decoded text can already be larger than its encoded file. Allow
        // shrinking it, but never amplify a replacement beyond the budget.
        let limit = source
            .len()
            .max(crate::document::MAX_DOCUMENT_BYTES as usize);
        let selection_before = self.editor_surface.current_selection();
        let mut after = selection_before.clone();
        let (output, count) = match editing::prepare_replace_all(
            source,
            &self.find_query,
            &self.replace_query,
            self.find_match_case,
            limit,
            after.range.as_mut(),
        ) {
            Ok(Some(result)) => result,
            Ok(None) => {
                self.status = "未找到匹配项".to_owned();
                return;
            }
            Err(error) => {
                self.status = error;
                return;
            }
        };
        if self.session[index].commit_edit(
            EditKind::Replace,
            selection_before,
            after.range.clone(),
            output,
        ) {
            self.editor_surface.invalidate_content();
            self.editor_surface.restore_selection(after);
            self.status = format!("已替换 {count} 处");
        } else {
            self.status = "替换内容相同，文稿未变化".to_owned();
        }
    }

    fn find_field(&mut self, ui: &mut Ui, field: FindField, width: f32) -> egui::Response {
        let (value, hint) = match field {
            FindField::Query => (&mut self.find_query, "查找内容"),
            FindField::Replacement => (&mut self.replace_query, "替换为"),
        };
        // The first frame after a command can already contain the next
        // keystroke. Give TextEdit its focus and selection before it reads it.
        let opening = self.find_focus_requested == Some(FindFocus::SelectAll(field));
        let focus = opening || self.find_focus_requested == Some(FindFocus::Restore(field));
        if focus {
            self.find_focus_requested = None;
            ui.memory_mut(|memory| memory.request_focus(field.id()));
        }
        if opening {
            let mut state = TextEdit::load_state(ui.ctx(), field.id()).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(value.chars().count()),
            )));
            state.store(ui.ctx(), field.id());
        }
        let response = fields::edit(ui, field.id(), value, |ui, value| {
            ui.add_sized(
                [width, 30.0],
                TextEdit::singleline(value)
                    .id(field.id())
                    .hint_text(hint)
                    .return_key(None),
            )
        });
        // Allocating the field can surrender the focus we just requested
        // when the same pointer click opened the bar from the toolbar.
        if focus && response.enabled() {
            response.request_focus();
        }
        crate::editor_buffer::set_accessible_label(ui.ctx(), field.id(), hint);
        // Keep the text field focused. Forwarding Enter to the newly selected
        // document range would replace a match with a newline.
        if response.has_focus()
            && let Some((modifiers, repeat)) = ui.input_mut(|input| {
                let (modifiers, repeat) = input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        modifiers,
                        repeat,
                        ..
                    } => Some((*modifiers, *repeat)),
                    _ => None,
                })?;
                input.consume_key(modifiers, Key::Enter);
                Some((modifiers, repeat))
            })
            && !modifiers.command
            && !modifiers.ctrl
            && !modifiers.alt
        {
            if field == FindField::Replacement && !modifiers.shift {
                if !repeat {
                    self.replace_current();
                }
            } else {
                self.find_match(!modifiers.shift);
            }
        }
        response
    }

    pub(super) fn find_bar(&mut self, root: &mut Ui) {
        if !self.find_open {
            return;
        }
        let palette = app_palette(self.state.dark);
        Panel::top("find-and-replace")
            .frame(
                egui::Frame::new()
                    .fill(palette.canvas)
                    .inner_margin(Margin::symmetric(SIDE_MARGIN, 10)),
            )
            .show(root, |ui| {
                let field_width = (ui.available_width() - ACTIONS_WIDTH).clamp(FIELD_MIN, 360.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("查找").size(13.0));
                    let query = self.find_field(ui, FindField::Query, field_width);
                    for (icon, forward, label) in [
                        (AppIcon::ArrowUp, false, "上一个匹配项 · Shift+Enter"),
                        (AppIcon::ArrowDown, true, "下一个匹配项 · Enter"),
                    ] {
                        if ui
                            .add_enabled(
                                !self.find_query.is_empty() && !fields::busy(ui.ctx()),
                                icon_button_widget(icon, false, palette),
                            )
                            .on_hover_text(label)
                            .command_clicked()
                        {
                            self.find_match(forward);
                            query.request_focus();
                        }
                    }
                    ui.scope(|ui| {
                        let widgets = &mut ui.visuals_mut().widgets;
                        widgets.inactive.bg_stroke = egui::Stroke::new(1.0, palette.secondary);
                        widgets.hovered.bg_stroke = egui::Stroke::new(1.0, palette.accent);
                        ui.checkbox(&mut self.find_match_case, "区分大小写")
                            .on_hover_text("关闭时忽略英文字母 A–Z 的大小写。");
                    });
                    let close = app_icon_button(ui, AppIcon::Close, false, "关闭查找", palette);
                    crate::editor_buffer::set_accessible_label(ui.ctx(), close.id, "关闭查找");
                    if close.command_clicked() {
                        self.close_find();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("替换").size(13.0));
                    let replacement = self.find_field(ui, FindField::Replacement, field_width);
                    let can_replace = !self.find_query.is_empty() && !fields::busy(ui.ctx());
                    if ui
                        .add_enabled(
                            can_replace,
                            Button::new("替换").min_size(Vec2::new(64.0, 30.0)),
                        )
                        .command_clicked()
                    {
                        self.replace_current();
                        replacement.request_focus();
                    }
                    if ui
                        .add_enabled(
                            can_replace,
                            Button::new("全部替换").min_size(Vec2::new(88.0, 30.0)),
                        )
                        .command_clicked()
                    {
                        self.replace_all_matches();
                        replacement.request_focus();
                    }
                    self.show_match_count(ui, palette);
                });
            });
    }
}
