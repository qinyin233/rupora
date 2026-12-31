//! Jump to an exact source line and column without previewing edits or moving
//! the cursor until the user confirms a valid destination.
use super::*;
use crate::{
    document::SnapshotToken,
    editing::location::{Position, RangeError, line_count},
};

pub(super) fn query_id() -> egui::Id {
    egui::Id::new("line-jump-query")
}

pub(super) struct LineJump {
    token: SnapshotToken,
    mode: ViewMode,
    current: Position,
    lines: usize,
    destination: Option<Result<Target, String>>,
}

#[derive(Debug)]
struct Target {
    at: usize,
    position: Position,
    excerpt: String,
    source_only: bool,
}

fn number(token: &str) -> Option<usize> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    token.chars().try_fold(0usize, |n, c| {
        let value = match c {
            '0'..='9' => c as usize - '0' as usize,
            '０'..='９' => c as usize - '０' as usize,
            _ => return None,
        };
        n.checked_mul(10)?.checked_add(value)
    })
}

fn resolve(
    editor: &EditorSurface,
    doc: &mut Document,
    mode: ViewMode,
    lines: usize,
    query: &str,
) -> Result<Target, String> {
    let (line, col) = query.split_once([':', '：']).unwrap_or((query, "1"));
    let (Some(line), Some(column)) = (number(line), number(col)) else {
        return Err("请输入行号，或用冒号分隔行号和列号".to_owned());
    };
    let position = Position { line, column };
    let (at, text) =
        editor
            .resolve_source_position(doc, position)
            .map_err(|error| match error {
                RangeError::Line if lines == 1 => "文稿只有 1 行，请输入行号 1".to_owned(),
                RangeError::Line => format!("行号应在 1 到 {lines} 之间"),
                RangeError::Column(1) => format!("第 {line} 行是空行，只能转到第 1 列"),
                RangeError::Column(max) => format!("第 {line} 行的列号应在 1 到 {max} 之间"),
            })?;
    // Bound both allocation and painting for generated lines and minified files.
    let begin = column.saturating_sub(17);
    let start = char_to_byte(text, begin);
    let end = start + char_to_byte(&text[start..], 56);
    let excerpt = if text.is_empty() {
        "空行".to_owned()
    } else {
        format!(
            "{}{}{}",
            if start > 0 { "…" } else { "" },
            &text[start..end].replace('\t', "    "),
            if end < text.len() { "…" } else { "" }
        )
    };
    let source_only = mode == ViewMode::Hybrid && EditorSurface::jump_needs_source(doc, at);
    Ok(Target {
        at,
        position,
        excerpt,
        source_only,
    })
}

fn keep_non_text_input(event: &egui::Event) -> bool {
    !is_editor_event(event) || matches!(event, egui::Event::PointerMoved(_))
}

impl RuporaApp {
    pub(super) fn open_line_jump(&mut self) {
        if self.dialog_open() && !self.command_palette_open {
            return;
        }
        let Some(doc) = self.session.active() else {
            self.status = "请先打开文稿".to_owned();
            return;
        };
        let current = if self.state.view_mode == ViewMode::Preview {
            match self.editor_surface.outline_position(self.state.view_mode) {
                crate::editor::OutlinePosition::Line(line) => Position { line, column: 1 },
                crate::editor::OutlinePosition::Character(at) => Position::at(&doc.content, at),
            }
        } else {
            self.editor_surface.source_location(doc)
        };
        self.line_jump = Some(LineJump {
            token: doc.snapshot_token(),
            mode: self.state.view_mode,
            lines: doc
                .display_counts()
                .map_or_else(|| line_count(&doc.content), |counts| counts.lines.max(1)),
            current,
            destination: None,
        });
        self.workspace_search.close();
        self.quick_open = None;
        self.command_query.clear();
        self.command_selected = None;
        self.editor_surface.cancel_focus_request();
        self.command_palette_open = true;
        self.command_focus_requested = true;
    }

    pub(super) fn line_jump_window(&mut self, root: &mut Ui) {
        let Some(mut state) = self.line_jump.take() else {
            return;
        };
        let Some(doc) = self
            .session
            .active_mut()
            .filter(|d| d.snapshot_token() == state.token && self.state.view_mode == state.mode)
        else {
            // A destination can become stale while the query still owns
            // the keyboard. Do not replay its text or Enter in the new file.
            if root.memory(|m| m.has_focus(query_id())) {
                root.input_mut(|input| input.events.retain(keep_non_text_input));
                for queued in &mut self.ordered_raw_input {
                    if has_pointer_gesture(queued) {
                        break;
                    }
                    queued.events.retain(keep_non_text_input);
                }
            }
            self.close_command_palette();
            self.status = "文稿或视图已更改，已取消定位".to_owned();
            return;
        };
        let mut open = true;
        let mut submit = false;
        let palette = app_palette(self.state.dark);

        egui::Window::new("转到行")
            .id(egui::Id::new("line-jump"))
            .anchor(egui::Align2::CENTER_TOP, [0., 48.])
            .default_width((root.ctx().content_rect().width() - 64.).clamp(230., 380.))
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .open(&mut open)
            .show(root.ctx(), |ui| {
                let id = query_id();
                let summary = format!(
                    "当前第 {} 行，第 {} 列   ·   共 {} 行",
                    state.current.line, state.current.column, state.lines
                );
                ui.label(RichText::new(&summary).size(13.).color(palette.secondary));
                ui.add_space(4.);
                let opening = std::mem::take(&mut self.command_focus_requested);
                if opening {
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                let response = fields::edit(ui, id, &mut self.command_query, |ui, value| {
                    ui.add_sized(
                        [ui.available_width(), 32.],
                        TextEdit::singleline(value)
                            .id(id)
                            .return_key(None)
                            .char_limit(64)
                            .hint_text("输入行号，如 42 或 42:8"),
                    )
                });
                if opening {
                    response.request_focus();
                }
                if response.changed() || state.destination.is_none() {
                    state.destination = (!self.command_query.trim().is_empty()).then(|| {
                        resolve(
                            &self.editor_surface,
                            doc,
                            state.mode,
                            state.lines,
                            &self.command_query,
                        )
                    });
                }
                let source_only =
                    matches!(state.destination.as_ref(),Some(Ok(target)) if target.source_only);
                let (label, color, valid) = match state.destination.as_ref() {
                    Some(Ok(target)) => (
                        format!(
                            "第 {} 行，第 {} 列    {}",
                            target.position.line, target.position.column, target.excerpt
                        ),
                        palette.text,
                        true,
                    ),
                    Some(Err(error)) => (error.clone(), palette.accent, false),
                    None => ("行号和列号均从 1 开始".to_owned(), palette.secondary, false),
                };
                ui.ctx().accesskit_node_builder(id, |node| {
                    node.set_label("输入行号和列号");
                    node.set_description(format!("{summary}。{label}"));
                });
                ui.add_space(4.);
                let feedback = ui
                    .add(egui::Label::new(RichText::new(&label).size(13.).color(color)).truncate());
                ui.ctx().accesskit_node_builder(feedback.id, |node| {
                    node.set_role(egui::accesskit::Role::Status);
                    node.set_label(label.clone());
                    node.set_live(egui::accesskit::Live::Polite);
                });
                feedback.on_hover_text(label);
                ui.add_space(6.);
                let enter = response.has_focus()
                    && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter));
                ui.horizontal(|ui| {
                    ui.weak(if source_only {
                        "将切换至源码"
                    } else {
                        "Esc 取消"
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let action = if source_only {
                            "转到源码"
                        } else {
                            "转到"
                        };
                        let go = ui.add_enabled(
                            valid && !fields::busy(ui.ctx()),
                            Button::new(RichText::new(action).color(palette.accent))
                                .fill(palette.accent_soft)
                                .min_size(egui::vec2(78., 30.))
                                .shortcut_text("Enter"),
                        );
                        ui.ctx()
                            .accesskit_node_builder(go.id, |node| node.set_label(action));
                        submit = valid && (enter || go.command_clicked());
                    });
                });
            });
        if !open || submit {
            self.close_command_palette();
            if open && let Some(Ok(target)) = state.destination {
                self.editor_surface.cancel_focus_request();
                self.navigate(|app| {
                    if target.source_only {
                        app.execute(AppCommand::SetView(ViewMode::Edit));
                    }
                    app.queue_editor_selection(target.at..target.at);
                });
                self.status = format!(
                    "已转到第 {} 行，第 {} 列",
                    target.position.line, target.position.column
                );
            }
        } else {
            self.line_jump = Some(state);
        }
    }
}
