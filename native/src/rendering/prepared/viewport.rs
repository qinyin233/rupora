//! Skip offscreen paragraphs without parsing them or allocating egui widgets.
//! Keep just the most recent arrangement of heights for each document revision.
use super::*;
use std::{cell::Cell, path::PathBuf};

pub(super) struct PageMeasurements {
    layout: PageLayoutKey,
    base_directory: PathBuf,
    heights: Vec<Cell<f32>>,
    first_visible: Cell<Option<ReadingPosition>>,
    visible_count: Cell<usize>,
    restore: Cell<Option<(ReadingPosition, u8)>>,
}

// The index is valid for this document context only. A resize changes the
// heights but preserves block order, unlike a change to the Markdown.
#[derive(Clone, Copy)]
pub(crate) struct ReadingPosition {
    index: usize,
    pub(crate) source_byte: usize,
    end: usize,
    fraction: f32,
    inset: f32,
}

// A block index is only meaningful for the current parse. Keep the byte
// offset and relative position across sessions, never the original text.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct ReadingBookmark {
    pub(crate) source_byte: usize,
    fraction: f32,
    inset: f32,
    sample: u64,
}

impl ReadingBookmark {
    pub(crate) fn resolve(
        self,
        view: crate::document::DocumentRenderView<'_>,
    ) -> Option<ReadingPosition> {
        if !(0.0..=1.0).contains(&self.fraction) || !(0.0..=4096.0).contains(&self.inset) {
            return None;
        }
        let at = ReadingPosition::at(view.blocks, self.source_byte, self.fraction, self.inset)?;
        (at.sample(view.source)? == self.sample).then_some(at)
    }
}

impl ReadingPosition {
    // Check both ends, including the content behind common fence openers.
    // Work is bounded even for a multi-megabyte paragraph.
    fn sample(self, source: &str) -> Option<u64> {
        let bytes = source.get(self.source_byte..self.end)?.as_bytes();
        let mut hasher = DefaultHasher::new();
        bytes.len().hash(&mut hasher);
        bytes[..bytes.len().min(128)].hash(&mut hasher);
        bytes[bytes.len().saturating_sub(128)..].hash(&mut hasher);
        Some(hasher.finish())
    }

    pub(crate) fn bookmark(self, source: &str) -> Option<ReadingBookmark> {
        Some(ReadingBookmark {
            source_byte: self.source_byte,
            fraction: self.fraction,
            inset: self.inset,
            sample: self.sample(source)?,
        })
    }

    /// Carry the vertical position to an intact block after a file reload.
    pub(crate) fn relocated(
        self,
        blocks: &[markdown::MarkdownBlock],
        source_byte: usize,
    ) -> Option<Self> {
        Self::at(blocks, source_byte, self.fraction, self.inset)
    }

    fn at(
        blocks: &[markdown::MarkdownBlock],
        source_byte: usize,
        fraction: f32,
        inset: f32,
    ) -> Option<Self> {
        let index = blocks
            .binary_search_by_key(&source_byte, |block| block.range.start)
            .ok()?;
        Some(Self {
            index,
            source_byte,
            end: blocks[index].range.end,
            fraction,
            inset,
        })
    }
}

pub(crate) struct BlockViewport<'view, 'a> {
    document: &'view PreparedDocument<'a, 'view>,
    base_directory: &'a Path,
    page: Rc<PageMeasurements>,
    pinned: Option<BlockId>,
    clip: egui::Rect,
    previous: Option<std::ops::Range<usize>>,
    measure_before: std::ops::Range<usize>,
    index: usize,
}

impl<'a> PreparedDocument<'a, '_> {
    pub(crate) fn viewport(
        &self,
        ui: &Ui,
        viewport_height: f32,
        pane: BlockPane,
        pinned: Option<BlockId>,
        dark: bool,
        base_directory: &'a Path,
    ) -> BlockViewport<'_, 'a> {
        let layout = PageLayoutKey {
            width: ui.available_width().to_bits(),
            pixels_per_point: ui.ctx().pixels_per_point().to_bits(),
            dark,
            pane,
        };
        let mut current = self.context.measurements.borrow_mut();
        let page = if let Some(page) = current.as_ref()
            && page.layout == layout
            && page.base_directory == base_directory
        {
            page.clone()
        } else {
            let heights = self
                .blocks
                .iter()
                .map(|block| {
                    let key = BlockLayoutKey {
                        document_id: self.document_id,
                        block_id: block.id,
                        page: layout,
                    };
                    // Revalidate actual measurements against the full rendering
                    // dependencies. Unvisited blocks need only a rough extent.
                    let height = if self.cache.state.borrow().block_heights.contains_key(&key) {
                        self.prepare_block(ui.ctx(), block, key, base_directory)
                            .estimated_height()
                    } else {
                        let source = &self.source[block.range.clone()];
                        estimated_hybrid_block_height(
                            source,
                            f32::from_bits(layout.width),
                            is_fenced_code_block(source),
                        )
                    };
                    Cell::new(height)
                })
                .collect();
            let position = current
                .as_ref()
                .filter(|old| old.layout.pane == pane)
                .and_then(|old| {
                    old.restore
                        .get()
                        .map(|(at, _)| at)
                        .or(old.first_visible.get())
                });
            let page = Rc::new(PageMeasurements {
                layout,
                base_directory: base_directory.to_owned(),
                heights,
                first_visible: Cell::new(None),
                visible_count: Cell::new(0),
                restore: Cell::new(position.map(|at| (at, 4))),
            });
            *current = Some(page.clone());
            page
        };
        let count = page.visible_count.take();
        let previous = page
            .first_visible
            .take()
            .map(|at| at.index..at.index + count);
        if ui.input(|input| {
            input.smooth_scroll_delta().y != 0.0 && input.time_since_last_scroll() == 0.0
        }) {
            page.restore.set(None);
        }
        let clip = if ui.ctx().options(|options| options.screen_reader) {
            egui::Rect::EVERYTHING
        } else {
            ui.clip_rect()
                .expand2(egui::vec2(0.0, viewport_height.max(200.0)))
        };
        BlockViewport {
            document: self,
            base_directory,
            page,
            pinned,
            clip,
            previous,
            measure_before: 0..0,
            index: 0,
        }
    }
}

impl<'view, 'a> BlockViewport<'view, 'a> {
    pub(crate) fn reading_position(&self) -> Option<ReadingPosition> {
        self.page
            .restore
            .get()
            .map(|(at, _)| at)
            .or(self.page.first_visible.get())
    }

    /// A history jump can return to the middle of a tall block. Reuse
    /// the same fractional correction as a resize, including when widths
    /// changed while a different tab was active.
    pub(crate) fn restore_position(&mut self, at: ReadingPosition) {
        self.reveal(at.index);
        self.page.restore.set(Some((at, 4)));
    }

    /// An explicit navigation request takes precedence over resize recovery.
    pub(crate) fn cancel_restore(&self) {
        self.page.restore.set(None);
    }

    /// After a jump the blocks just above the destination enter the overscan
    /// window. Measure a bounded strip now so discovering their real heights
    /// does not push the target out of view again on successive frames.
    pub(crate) fn reveal(&mut self, index: usize) {
        self.cancel_restore();
        // A screen of plain prose can contain far more blocks than a screen
        // of tables. Limit speculative work to what was actually visible.
        let Some(previous) = &self.previous else {
            return;
        };
        if previous.contains(&index) {
            return;
        }
        let count = (previous.len() + previous.len().div_ceil(2) + 2).min(96);
        let mut start = index;
        let mut bytes = 0;
        while start > 0 && index - start < count {
            let range = &self.document.blocks[start - 1].range;
            bytes += range.len();
            if bytes > 128 * 1024 {
                break;
            }
            start -= 1;
        }
        self.measure_before = start..index;
    }

    /// Account for skipped space in one step. Re-read the actual position after
    /// each painted block, whose height may differ from the initial estimate.
    pub(crate) fn next(
        &mut self,
        ui: &mut Ui,
    ) -> Option<(usize, &'view markdown::MarkdownBlock, PreparedBlock<'a>)> {
        let start = f64::from(ui.next_widget_position().y);
        let mut y = start;
        while let Some(block) = self.document.blocks.get(self.index) {
            let height = f64::from(self.page.heights[self.index].get());
            if Some(block.id) == self.pinned
                || self.measure_before.contains(&self.index)
                || self
                    .page
                    .restore
                    .get()
                    .is_some_and(|(at, _)| at.index == self.index)
                || (y + height >= f64::from(self.clip.top()) && y <= f64::from(self.clip.bottom()))
            {
                break;
            }
            y += height;
            self.index += 1;
        }
        if y > start {
            ui.add_space((y - start) as f32);
        }
        let index = self.index;
        let block = self.document.blocks.get(index)?;
        self.index += 1;
        let key = BlockLayoutKey {
            document_id: self.document.document_id,
            block_id: block.id,
            page: self.page.layout,
        };
        let prepared = self
            .document
            .prepare_block(ui.ctx(), block, key, self.base_directory);
        Some((index, block, prepared))
    }

    /// An active editor reveals Markdown markers, so it can anchor a resize
    /// but its height cannot be cached as a reading-mode measurement.
    pub(crate) fn finish_block(&self, ui: &Ui, top: f32, inactive: Option<&PreparedBlock<'_>>) {
        let index = self.index - 1;
        let bottom = ui.next_widget_position().y;
        let height = (bottom - top).max(1.0);
        if let Some(prepared) = inactive {
            prepared.remember_height(height);
            self.page.heights[index].set(height);
        }
        let clip = ui.clip_rect();
        if bottom > clip.top() && top < clip.bottom() {
            self.page
                .visible_count
                .set(self.page.visible_count.get() + 1);
            if self.page.first_visible.get().is_none() {
                self.page.first_visible.set(Some(ReadingPosition {
                    index,
                    source_byte: self.document.blocks[index].range.start,
                    end: self.document.blocks[index].range.end,
                    fraction: ((clip.top() - top) / height).clamp(0.0, 1.0),
                    inset: (top - clip.top()).max(0.0),
                }));
            }
        }
        if let Some((at, attempts)) = self.page.restore.get()
            && at.index == index
        {
            let delta = clip.top() + at.inset - (top + at.fraction * height);
            self.page.restore.set(None);
            if delta.abs() > 1.0 {
                ui.scroll_with_delta_animation(
                    egui::vec2(0.0, delta),
                    egui::style::ScrollAnimation::none(),
                );
                // Neighbors acquire measured heights on the next pass. Stop
                // retrying near the end, where the offset can be clamped.
                if attempts > 1 {
                    self.page.restore.set(Some((at, attempts - 1)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_unvisited_blocks_keeps_the_active_editor_and_exposes_all_to_screen_readers() {
        let source = (0..2_000)
            .map(|i| format!("Paragraph {i}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let index = markdown::BlockIndex::new(&source);
        let cache = RenderCache::default();
        let document = cache.prepare_document(1, &source, index.blocks(), index.references());
        let ctx = egui::Context::default();
        let pinned = index.blocks()[1800].id;
        for accessible in [false, true] {
            ctx.options_mut(|options| options.screen_reader = accessible);
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(740., 400.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let start = ui.next_widget_position().y;
                    let mut viewport = document.viewport(
                        ui,
                        400.0,
                        BlockPane::Writing,
                        Some(pinned),
                        false,
                        Path::new("."),
                    );
                    let mut visited = Vec::new();
                    while let Some((i, _, block)) = viewport.next(ui) {
                        visited.push(i);
                        ui.add_space(block.estimated_height());
                    }
                    let extent = ui.next_widget_position().y - start;
                    let expected =
                        estimated_hybrid_block_height("Paragraph 0", ui.available_width(), false)
                            * 2_000.0;
                    assert!((extent - expected).abs() < 1.0, "{extent} vs {expected}");
                    assert!(visited.contains(&1800));
                    if accessible {
                        assert_eq!(visited.len(), 2000);
                    } else {
                        assert!(visited.len() < 80);
                        assert_eq!(
                            cache.state.borrow().documents[&1].blocks.len(),
                            visited.len()
                        );
                    }
                },
            );
        }
    }

    #[test]
    fn separates_writing_and_preview_heights_and_reuses_them_after_a_resize() {
        let source = "~~~rust\nlet x = 1;\n~~~";
        let index = markdown::BlockIndex::new(source);
        let cache = RenderCache::default();
        let document = cache.prepare_document(1, source, index.blocks(), index.references());
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut measure = |pane, width, height| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                let mut viewport =
                    document.viewport(&child, 400., pane, None, false, Path::new("."));
                let initial = viewport.page.heights[0].get();
                let (_, _, block) = viewport.next(&mut child).unwrap();
                let top = child.next_widget_position().y;
                child.add_space(height);
                viewport.finish_block(&child, top, Some(&block));
                assert_eq!(viewport.page.heights[0].get(), height);
                initial
            };
            measure(BlockPane::Writing, 400.0, 111.);
            assert_ne!(measure(BlockPane::Preview, 400., 71.), 111.);
            assert_eq!(measure(BlockPane::Preview, 400., 75.), 71.);
            assert_ne!(measure(BlockPane::Preview, 500., 90.), 75.);
            assert_eq!(measure(BlockPane::Writing, 400., 120.), 111.);
            assert_eq!(measure(BlockPane::Preview, 400., 79.), 75.);
        });
    }
}
