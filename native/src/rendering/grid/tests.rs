use super::*;
use crate::presentation::{apply_theme, install_fonts};
use egui::{
    Context,
    accesskit::{Role, TreeUpdate},
};

struct Fixture {
    ctx: Context,
    source: String,
    owner: (u64, BlockId),
    grid: Box<Table>,
}

impl Fixture {
    fn new(source: &str) -> Self {
        let ctx = Context::default();
        install_fonts(&ctx);
        apply_theme(&ctx, false);
        ctx.enable_accesskit();
        let references = markdown::BlockIndex::new("[more]: https://example.com/").references();
        let grid = Table::parse(source, &references).unwrap();
        Self {
            ctx,
            source: source.to_owned(),
            owner: (1, markdown::blocks(source)[0].id),
            grid,
        }
    }

    fn paint(
        &self,
        width: f32,
        scroll: f32,
        target: Option<usize>,
    ) -> (Rc<TablePreview>, TreeUpdate) {
        let mut table = None;
        let output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width + 20., 370.))),
                ..Default::default()
            },
            |ui| {
                ui.set_width(width);
                ScrollArea::vertical()
                    .animated(false)
                    .vertical_scroll_offset(scroll)
                    .show(ui, |ui| {
                        let preview = self.grid.show(ui, self.owner, app_palette(false));
                        assert!(
                            preview.rect.width() <= width + 0.5,
                            "{:?} {width}",
                            preview.rect
                        );
                        let NativePointerMapping::Table(grid) = preview.mapping else {
                            panic!()
                        };
                        if let Some(at) = target {
                            grid.reveal(ui.ctx(), &self.source, at);
                        }
                        assert!((preview.rect.height() - grid.rect.height()).abs() < 1.);
                        table = Some(grid);
                    });
            },
        );
        (
            table.unwrap(),
            output.platform_output.accesskit_update.unwrap(),
        )
    }
}

fn painted(grid: &TablePreview, index: usize) -> &PaintedCell {
    grid.cells
        .iter()
        .find(|cell| cell.index == index)
        .unwrap_or_else(|| {
            panic!(
                "missing cell {index}, visible {:?}",
                grid.cells.iter().map(|item| item.index).collect::<Vec<_>>()
            )
        })
}

#[test]
fn accessible_cell_context_shares_the_unicode_character_budget() {
    let source = "| 名称 | 次数 |\n| --- | --- |\n| 湖🙂岸 | 7 |\n| 新🦆 | 3 |";
    let f = Fixture::new(source);
    let pos = source.find('7').unwrap();
    let cell =
        ActiveCell::at(&f.grid, source, pos..pos, None, f.owner, app_palette(false)).unwrap();
    let (before, after) = f.grid.model.projection.text().split_once('7').unwrap();
    let total = before.chars().count() + after.chars().count();
    for remaining in 0..=total + 1 {
        let (prefix, suffix) = cell.accessible_parts(remaining);
        assert!(before.ends_with(prefix) && after.starts_with(suffix));
        assert_eq!(
            prefix.chars().count() + suffix.chars().count(),
            total.min(remaining)
        );
    }
}

#[test]
fn aligned_cells_keep_links_and_unicode_hit_testing_at_their_painted_positions() {
    let fixture = Fixture::new(
        "| 名称 | 说明 | 数量 |\n| :--- | :---: | ---: |\n| **白鹭** | [中文🙂][more] | 1234 |\n| 甲\\|乙 | \x60code\x60 | 2 |",
    );
    let (grid, tree) = fixture.paint(520., 0., None);
    assert!(grid.scroll.is_none());
    assert_eq!(grid.cells.len(), 9);
    let nodes = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Cell)
        .count();
    assert_eq!(nodes, 6);
    assert!(tree.nodes.iter().any(|(_, node)| node.role() == Role::Table
        && node.row_count() == Some(3)
        && node.column_count() == Some(3)));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == Role::ColumnHeader
                && node.label() == Some("数量")
                && node.column_index() == Some(2))
    );
    for item in &grid.cells {
        let bounds = item.galley.rect.translate(item.position.to_vec2());
        assert!(
            item.rect.contains_rect(bounds),
            "{bounds:?} {:?}",
            item.rect
        );
        let error = match item.index % 3 {
            0 => bounds.left() - item.rect.left() - PAD_X,
            1 => bounds.center().x - item.rect.center().x,
            _ => bounds.right() - item.rect.right() + PAD_X,
        };
        assert!(error.abs() < 1., "{error} {:?}", item.index);
        for i in 0..item.galley.job.text.chars().count() {
            let point =
                item.galley.pos_from_cursor(CCursor::new(i)).center() + item.position.to_vec2();
            let byte = grid.source_byte(point);
            let expected = fixture
                .grid
                .model
                .source_byte(&grid.model.cells[item.index], i);
            assert_eq!(byte, expected, "cell {} character {i}", item.index);
            if item.index == 4 {
                let refs = markdown::BlockIndex::new("[more]: https://example.com/").references();
                assert_eq!(
                    markdown::link_destination_with_references(&fixture.source, byte, &refs)
                        .as_deref(),
                    Some("https://example.com/")
                );
            }
        }
    }
}

#[test]
fn wrap_rows_reflow_without_losing_text_or_caching_a_previous_width() {
    let source = format!(
        "| 说明 | 数量 |\n| --- | ---: |\n| {} | 42 |\n| 下一行 | 1 |",
        "多语言段落，含 **强调** 与 🎶 punctuation. ".repeat(3)
    );
    let fixture = Fixture::new(&source);
    let (wide, _) = fixture.paint(690., 0., None);
    let (same, _) = fixture.paint(690., 0., None);
    assert!(Rc::ptr_eq(&wide.metrics, &same.metrics));
    let (narrow, _) = fixture.paint(320., 0., None);
    assert!(!Rc::ptr_eq(&wide.metrics, &narrow.metrics));
    let text = painted(&narrow, 2);
    assert_eq!(text.galley.job.text, painted(&wide, 2).galley.job.text);
    assert!(text.rect.height() > painted(&wide, 2).rect.height());
    assert!(text.rect.bottom() <= painted(&narrow, 4).rect.top());
    assert!(text.galley.size().y + PAD_Y * 2. <= text.rect.height() + 0.5);
    assert_eq!(painted(&narrow, 3).rect.height(), text.rect.height());
}

#[test]
fn wide_tables_reveal_the_requested_column_and_tall_tables_only_paint_visible_rows() {
    let mut source = String::from("|a|b|c|d|e|f|g|h|\n|-|-|-|-|-|-|-|-|\n");
    source.push_str(&"|1|2|3|4|5|6|7|8|\n".repeat(1_500));
    source.push_str("|末|2|3|4|5|6|7|终点|");
    let fixture = Fixture::new(&source);
    let (first, tree) = fixture.paint(246., 0., None);
    assert!(first.scroll.is_some());
    assert!(first.cells.len() < 80);
    assert!(tree.nodes.len() < 160);
    let last = first.model.cells.len() - 1;
    let at = source[..source.find("终点").unwrap()].chars().count();
    let end = first.rect.height() - 300.;
    fixture.paint(246., end, Some(at));
    let (next, _) = fixture.paint(246., end, None);
    let goal = painted(&next, last);
    assert!(
        next.clip.expand(1.).contains_rect(goal.rect),
        "{:?} {:?}",
        next.clip,
        goal.rect
    );
    assert_eq!(goal.galley.job.text, "终点");
    assert!(next.cells.len() < 80);
    assert!(Rc::ptr_eq(&first.metrics, &next.metrics));
}
