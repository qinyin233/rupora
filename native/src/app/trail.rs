//! Ephemeral, bounded navigation between open tabs and source locations.
//! Navigation never reopens a file, mutates text or consumes undo history.
use super::*;
use crate::{
    document::{SnapshotToken, TextMark},
    editor::OutlinePosition,
};

const LIMIT: usize = 64;

#[derive(Clone, Copy)]
pub(super) struct Position {
    token: SnapshotToken,
    cursor: CCursorRange,
    mode: ViewMode,
    column: Option<usize>,
    reading: Option<crate::rendering::ReadingPosition>,
}

impl Position {
    fn same_place(&self, other: &Self) -> bool {
        self.token == other.token
            && self.mode == other.mode
            && self.cursor.primary.index == other.cursor.primary.index
            && self.cursor.secondary.index == other.cursor.secondary.index
            && self.column == other.column
    }

    fn save(self, session: &mut DocumentSession) -> Option<Visit> {
        let doc = session.get_mut(self.token.document_id())?;
        if doc.snapshot_token() != self.token {
            return None;
        }
        Some(Visit {
            mark: doc.mark(cursor_range_to_char_range(self.cursor)),
            position: self,
        })
    }
}

struct Visit {
    mark: TextMark,
    position: Position,
}

impl Visit {
    fn resolve(&self, session: &DocumentSession) -> Option<Position> {
        let doc = session.get(self.mark.document_id())?;
        let mut pos = self.position;
        if pos.token != doc.snapshot_token() {
            let range = self.mark.resolve(doc)?;
            let cursor = &mut pos.cursor;
            if cursor.primary.index <= cursor.secondary.index {
                cursor.primary.index.0 = range.start;
                cursor.secondary.index.0 = range.end;
            } else {
                cursor.primary.index.0 = range.end;
                cursor.secondary.index.0 = range.start;
            }
            pos.token = doc.snapshot_token();
            // An omitted table column is meaningful only in that snapshot.
            pos.column = None;
            pos.reading = None;
        }
        Some(pos)
    }
}

#[derive(Default)]
pub(super) struct Trail {
    back: VecDeque<Visit>,
    forward: VecDeque<Visit>,
}

impl Trail {
    pub(super) fn forget(&mut self, id: u64) {
        self.back.retain(|entry| entry.mark.document_id() != id);
        self.forward.retain(|entry| entry.mark.document_id() != id);
    }

    pub(super) fn destination(&self, forward: bool) -> Option<u64> {
        let stack = if forward { &self.forward } else { &self.back };
        stack.back().map(|visit| visit.mark.document_id())
    }

    fn side(&mut self, forward: bool) -> &mut VecDeque<Visit> {
        if forward {
            &mut self.forward
        } else {
            &mut self.back
        }
    }

    fn push(&mut self, forward: bool, visit: Visit) {
        let side = self.side(forward);
        if side.len() == LIMIT {
            side.pop_front();
        }
        side.push_back(visit);
    }
}

impl RuporaApp {
    pub(super) fn navigation_position(&self) -> Option<Position> {
        let doc = self.session.active()?;
        let mode = self.state.view_mode;
        let view = &self.editor_surface;
        let visible = view.outline_position(mode);
        let cursor = match view.cursor() {
            Some(cursor)
                if mode != ViewMode::Preview
                    && (!cursor.is_empty()
                        || visible == OutlinePosition::Character(cursor.primary.index.0)) =>
            {
                cursor
            }
            _ => {
                let at = match visible {
                    OutlinePosition::Character(at) => at,
                    OutlinePosition::Line(line) => editing::char_index_for_line(&doc.content, line),
                };
                CCursorRange::one(CCursor::new(at))
            }
        };
        Some(Position {
            token: doc.snapshot_token(),
            cursor,
            mode,
            column: view.omitted_column(doc, cursor.primary.index.0),
            reading: view.reading_position(doc.snapshot_token()),
        })
    }

    /// Commit only a completed jump. Cancelled commands, failed reads,
    /// duplicate clicks and stale destinations leave both stacks alone.
    pub(super) fn record_jump(&mut self, from: Option<Position>) {
        if let (Some(origin), Some(target)) = (from, self.navigation_position())
            && !origin.same_place(&target)
            && let Some(visit) = origin.save(&mut self.session)
        {
            self.trail.forward.clear();
            self.trail.push(false, visit);
        }
    }

    pub(super) fn navigate<T>(&mut self, jump: impl FnOnce(&mut Self) -> T) -> T {
        let origin = self.navigation_position();
        let result = jump(self);
        self.record_jump(origin);
        result
    }

    pub(super) fn visit_document(&mut self, index: usize) {
        self.navigate(|app| app.select_document(index));
    }

    pub(super) fn follow_history(&mut self, forward: bool) {
        if self.dialog_open() || self.editor_surface.composing() {
            return;
        }
        let current = self.navigation_position();
        while let Some(entry) = self.trail.side(forward).pop_back() {
            let Some(target) = entry.resolve(&self.session) else {
                continue;
            };
            if current.is_some_and(|here| here.same_place(&target)) {
                continue;
            }
            let Some(index) = self.session.index_of(target.token.document_id()) else {
                continue;
            };
            if let Some(visit) = current.and_then(|here| here.save(&mut self.session)) {
                self.trail.push(!forward, visit);
            }
            self.activate_document(index);
            self.execute(AppCommand::SetView(target.mode));
            self.editor_surface.restore_position(
                target.cursor,
                target.token,
                target.column,
                target.reading,
            );
            let line = editing::location::Position::at(
                &self.session[index].content,
                target.cursor.primary.index.0,
            )
            .line;
            self.status = format!(
                "{} · {} · 第 {line} 行",
                if forward { "前进" } else { "返回" },
                self.session[index].title(),
            );
            return;
        }
        self.status = if forward {
            "没有可前进的位置"
        } else {
            "没有可返回的位置"
        }
        .into();
    }
}
