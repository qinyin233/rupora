//! Find and replace on the active document. Count matches without copying
//! the document or storing one range per hit.
use super::*;
use crate::document::SnapshotToken;

const COUNT_STEP: usize = 256 * 1024;
const MAX_LIVE_QUERY: usize = COUNT_STEP / 4;

#[derive(Default)]
pub(super) struct MatchCount {
    token: Option<SnapshotToken>,
    query: String,
    match_case: bool,
    next: usize,
    total: usize,
}

impl MatchCount {
    // A pass owns at most COUNT_STEP bytes. Preserve the end of the last
    // non-overlapping hit and retry only possible starts at the boundary.
    fn advance(&mut self, doc: &Document, query: &str, match_case: bool) -> Option<usize> {
        debug_assert!((1..=MAX_LIVE_QUERY).contains(&query.len()));
        let token = Some(doc.snapshot_token());
        if self.token != token || self.match_case != match_case || self.query != query {
            *self = Self {
                token,
                query: query.to_owned(),
                match_case,
                ..Self::default()
            };
        }
        let text = &doc.content;
        if self.next == text.len() {
            return Some(self.total);
        }
        let start = self.next;
        let end = text.floor_char_boundary(start + COUNT_STEP);
        for hit in editing::byte_matches(&text[start..end], query, match_case) {
            self.total += 1;
            self.next = start + hit.end;
        }
        if end == text.len() {
            self.next = end;
            Some(self.total)
        } else {
            self.next = self
                .next
                .max(text.ceil_char_boundary(end + 1 - query.len()));
            None
        }
    }
}

impl RuporaApp {
    fn show_match_count(&mut self, ui: &mut Ui, palette: AppPalette) {
        let Some(doc) = self.session.active() else {
            return;
        };
        // Pasting a very large search term must not allocate a second copy
        // or trigger a full scan every frame. Explicit searches still work.
        if self.find_query.is_empty() || self.find_query.len() > MAX_LIVE_QUERY {
            return;
        }
        let count = self
            .find_count
            .advance(doc, &self.find_query, self.find_match_case);
        let label = match count {
            None => {
                ui.ctx().request_repaint();
                "统计中…".to_owned()
            }
            Some(0) => "无匹配".to_owned(),
            Some(n) => format!("{n} 处"),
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
        self.find_focus_requested = Some(if self.find_query.is_empty() {
            FindField::Query
        } else {
            field
        });
    }

    pub(super) fn close_find(&mut self) {
        self.find_open = false;
        self.find_focus_requested = None;
        self.refocus_editor();
    }

    pub(super) fn find_match(&mut self, forward: bool) {
        let Some(index) = self.session.active_index() else {
            return;
        };
        if self.find_query.is_empty() {
            self.status = "请输入查找内容".to_owned();
            return;
        }
        let selection = self.active_selection(index);
        let found = if forward {
            editing::find_next(
                &self.session[index].content,
                &self.find_query,
                selection.end,
                self.find_match_case,
            )
        } else {
            editing::find_previous(
                &self.session[index].content,
                &self.find_query,
                selection.start,
                self.find_match_case,
            )
        };

        if let Some(range) = found {
            self.navigate(|app| {
                if app.state.view_mode == ViewMode::Preview {
                    app.execute(AppCommand::SetView(ViewMode::Edit));
                }
                app.queue_editor_selection(range);
            });
            self.status = "已找到匹配项".to_owned();
        } else {
            self.status = format!("未找到“{}”", self.find_query);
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
        let changed =
            self.session[index].edit(EditKind::Replace, Some(selection.clone()), |content| {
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
        let (output, count) = match editing::prepare_replace_all(
            source,
            &self.find_query,
            &self.replace_query,
            self.find_match_case,
            limit,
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
        let selection_before = self.editor_surface.cursor().map(cursor_range_to_char_range);
        if self.session[index].commit_edit(EditKind::Replace, selection_before, None, output) {
            self.editor_surface.invalidate_content();
            self.editor_surface.clear_selection();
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
        if self.find_focus_requested == Some(field) {
            self.find_focus_requested = None;
            ui.memory_mut(|memory| memory.request_focus(field.id()));
            let mut state = TextEdit::load_state(ui.ctx(), field.id()).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(value.chars().count()),
            )));
            state.store(ui.ctx(), field.id());
        }
        let response = ui.add_sized(
            [width, 30.0],
            TextEdit::singleline(value)
                .id(field.id())
                .hint_text(hint)
                .return_key(None),
        );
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
                    .inner_margin(Margin::symmetric(20, 10)),
            )
            .show(root, |ui| {
                let field_width = (ui.available_width() - 278.0).clamp(110.0, 360.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("查找").size(13.0));
                    let query = self.find_field(ui, FindField::Query, field_width);
                    for (icon, forward, label) in [
                        (AppIcon::ArrowUp, false, "上一个匹配项 · Shift+Enter"),
                        (AppIcon::ArrowDown, true, "下一个匹配项 · Enter"),
                    ] {
                        if ui
                            .add_enabled(
                                !self.find_query.is_empty(),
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
                    if app_icon_button(ui, AppIcon::Close, false, "关闭查找", palette)
                        .command_clicked()
                    {
                        self.close_find();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("替换").size(13.0));
                    let replacement = self.find_field(ui, FindField::Replacement, field_width);
                    let can_replace = !self.find_query.is_empty();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_count_preserves_utf8_and_non_overlapping_matches_at_step_boundaries() {
        for (query, body) in [
            ("aaa", "aAaAaAAa"),
            ("文a🙂", "文A🙂文a🙂文a"),
            ("Aa中🙂Z", "AA中🙂zaa中🙂Z"),
        ] {
            for cut in 0..=body.len() {
                let mut doc = Document::untitled(1);
                doc.content = format!("{}{body}!", ".".repeat(COUNT_STEP - cut));
                for case in [true, false] {
                    let mut progress = MatchCount::default();
                    let expected =
                        editing::replace_all(&mut doc.content.to_string(), query, "x", case);
                    assert_eq!(progress.advance(&doc, query, case), None);
                    assert!(doc.content.is_char_boundary(progress.next));
                    assert_eq!(
                        progress.advance(&doc, query, case),
                        Some(expected),
                        "{query} {cut}"
                    );
                    assert_eq!(progress.advance(&doc, query, case), Some(expected));
                }
            }
        }
    }

    #[test]
    fn match_count_restarts_on_edits_document_switches_or_changed_terms() {
        let mut doc = Document::untitled(1);
        doc.content = "a".repeat(COUNT_STEP * 2) + "A";
        let mut other = Document::untitled(2);
        other.content = "Aa文".into();
        let mut progress = MatchCount::default();
        assert_eq!(progress.advance(&doc, "aa", false), None);
        assert_eq!(progress.total, COUNT_STEP / 2);
        assert_eq!(progress.advance(&other, "aa", false), Some(1));
        assert_eq!(progress.advance(&other, "aa", true), Some(0));
        assert_eq!(progress.advance(&other, "文", true), Some(1));
        assert_eq!(progress.advance(&doc, "a", false), None);
        assert_eq!(progress.advance(&doc, "a", false), None);
        assert_eq!(progress.advance(&doc, "a", false), Some(COUNT_STEP * 2 + 1));
        doc.edit(EditKind::Typing, None, |text| {
            *text = "aA".into();
            None
        });
        assert_eq!(progress.advance(&doc, "a", false), Some(2));
        doc.undo().unwrap();
        assert_eq!(progress.advance(&doc, "a", false), None);
    }
}
