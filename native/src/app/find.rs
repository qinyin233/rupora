//! Find and replace on the active document. Count matches without copying
//! the document or storing one range per hit.
use super::*;
pub(super) use crate::editing::find::FindIndex;
use crate::editing::find::MAX_LIVE_QUERY;
use std::task::Poll;

const COMPACT_MARGIN: i8 = 8;
const SCOPE_ICON: f32 = 30.;
const GAP: f32 = 4.0;
const TOGGLE_WIDTH: f32 = 72.0;
const CASE_COMPACT: f32 = 36.0;
const COUNT_MIN: f32 = 60.0;
// Leave the query at least 90 points before pinning another side panel.
// At the minimum window size and 200% zoom the field can shrink to 72.
const ACTIONS: f32 = 3.0 * 32.0 + TOGGLE_WIDTH + 7.0 * GAP;
pub(super) const BAR_MIN: f32 =
    2.0 * COMPACT_MARGIN as f32 + ACTIONS + CASE_COMPACT + COUNT_MIN + SCOPE_ICON + 90.;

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
        self.replace_expanded |= field == FindField::Replacement;
        self.find_focus_requested = Some(FindFocus::SelectAll(if self.find_query.is_empty() {
            FindField::Query
        } else {
            field
        }));
    }

    pub(super) fn close_find(&mut self) {
        self.find_open = false;
        self.replace_expanded = false;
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
        // A pointer press or Tab can move focus to a button for several
        // frames before it runs. Keep the last field inside this bar so
        // navigating a match can resume its exact TextEdit selection.
        if response.has_focus() {
            self.find_bar_field = field;
        }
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
        {
            if modifiers.matches_exact(egui::Modifiers::COMMAND)
                && field == FindField::Query
                && !repeat
                && !fields::busy(ui.ctx())
            {
                self.search_from_find();
            } else if modifiers.command || modifiers.ctrl || modifiers.alt {
                return response;
            } else if field == FindField::Replacement && !modifiers.shift {
                if !repeat {
                    self.replace_current();
                }
            } else {
                self.find_match(!modifiers.shift);
            }
        }
        response
    }

    fn replace_toggle(&mut self, ui: &mut Ui, palette: AppPalette, query: &egui::Response) {
        let (icon, label) = if self.replace_expanded {
            (AppIcon::ChevronDown, "收起替换")
        } else {
            (AppIcon::ChevronRight, "展开替换")
        };
        let toggle = app_action_button(
            ui,
            icon,
            "替换",
            self.replace_expanded,
            palette,
            TOGGLE_WIDTH,
        );
        ui.ctx().accesskit_node_builder(toggle.id, |node| {
            node.set_label(label);
            node.set_expanded(self.replace_expanded);
        });
        let tooltip = if self.replace_expanded {
            label.to_owned()
        } else {
            format!(
                "{label} · {}",
                shortcuts::display_shortcut(ui, &self.state.key_bindings.replace)
            )
        };
        if toggle.on_hover_text(tooltip).command_clicked() {
            self.replace_expanded = !self.replace_expanded;
            if self.replace_expanded && !self.find_query.is_empty() {
                self.find_focus_requested = Some(FindFocus::SelectAll(FindField::Replacement));
            } else {
                // The query is already drawn. Restore its caret without
                // selecting the draft or leaving focus on a hidden TextEdit.
                self.find_focus_requested = None;
                query.request_focus();
            }
        }
    }

    fn workspace_button(&mut self, ui: &mut Ui, palette: AppPalette, width: f32) {
        let button = if width == SCOPE_ICON {
            ui.add(AppIconButton {
                icon: AppIcon::WorkspaceSearch,
                selected: false,
                palette,
                size: width,
            })
        } else {
            app_action_button(
                ui,
                AppIcon::WorkspaceSearch,
                "工作区",
                false,
                palette,
                width,
            )
        };
        let label = "在工作区搜索";
        let key = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND,
            Key::Enter,
        ));
        ui.ctx().accesskit_node_builder(button.id, |node| {
            node.set_label(label);
            node.set_description(format!("在查找框按 {key}，沿用查找内容和大小写设置"));
        });
        if button
            .on_hover_text(format!("{label} · 查找框内按 {key}"))
            .command_clicked()
            && !fields::busy(ui.ctx())
        {
            self.search_from_find();
        }
    }

    fn replacement_row(&mut self, ui: &mut Ui, palette: AppPalette, field_width: f32) {
        ui.horizontal(|ui| {
            let replacement = self.find_field(ui, FindField::Replacement, field_width);
            let can_replace = !self.find_query.is_empty() && !fields::busy(ui.ctx());
            if ui
                .add_enabled(
                    can_replace,
                    Button::new(RichText::new("替换").color(palette.accent))
                        .fill(palette.accent_soft)
                        .min_size(Vec2::new(64.0, 30.0)),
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
        });
    }

    pub(super) fn find_bar(&mut self, root: &mut Ui) {
        if !self.find_open {
            return;
        }
        let palette = app_palette(self.state.dark);
        let margin = if root.available_width() < 468. {
            COMPACT_MARGIN
        } else {
            20
        };
        Panel::top("find-and-replace")
            .frame(
                egui::Frame::new()
                    .fill(palette.canvas)
                    .inner_margin(Margin::symmetric(margin, 8)),
            )
            .show(root, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                let width = ui.available_width();
                let (case_label, case_width) = if width < 520.0 {
                    ("Aa", CASE_COMPACT)
                } else {
                    ("区分大小写", 96.0)
                };
                // A fixed slot prevents the controls from jumping as a new
                // query is counted or the user steps through its matches.
                let scope_width = if width < 630. { SCOPE_ICON } else { 92. };
                let available = width - ACTIONS - case_width - scope_width;
                let count_width = (available - 100.0).clamp(COUNT_MIN, 116.0);
                let field_width = (available - count_width).clamp(72.0, 360.0);
                let mut resume = false;
                let mut status = ui
                    .horizontal(|ui| {
                        let query = self.find_field(ui, FindField::Query, field_width);
                        let (_, slot) = ui.allocate_space(Vec2::new(count_width, 30.0));
                        let status = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(slot)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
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
                                resume = true;
                            }
                        }
                        let case = ui
                            .add_sized(
                                [case_width, 30.0],
                                Button::selectable(self.find_match_case, case_label),
                            )
                            .on_hover_text("区分大小写 · 关闭时忽略英文字母 A–Z 的大小写");
                        crate::editor_buffer::set_accessible_label(ui.ctx(), case.id, "区分大小写");
                        if case.command_clicked() {
                            self.find_match_case = !self.find_match_case;
                            resume = true;
                        }
                        self.replace_toggle(ui, palette, &query);
                        self.workspace_button(ui, palette, scope_width);
                        let close = app_icon_button(ui, AppIcon::Close, false, "关闭查找", palette);
                        crate::editor_buffer::set_accessible_label(ui.ctx(), close.id, "关闭查找");
                        if close.command_clicked() {
                            self.close_find();
                        }
                        status
                    })
                    .inner;
                if self.find_open {
                    if self.replace_expanded {
                        self.replacement_row(ui, palette, field_width);
                    }
                    if resume {
                        // The release click is outside both fields. Request
                        // focus only after both TextEdits have handled it.
                        let field = if self.replace_expanded {
                            self.find_bar_field
                        } else {
                            FindField::Query
                        };
                        ui.memory_mut(|m| m.request_focus(field.id()));
                    }
                    // Resolve after both rows. An option or a replacement may
                    // have invalidated the index in this same input pass.
                    self.show_match_count(&mut status, palette);
                }
            });
    }
}
