//! Distinguish same-named open documents without repeating full paths.
use super::*;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Default)]
struct CachedNames {
    documents: Vec<(u64, Option<PathBuf>)>,
    names: Arc<[DocumentTabLabel]>,
}

pub(super) fn document_names(ui: &Ui, docs: &[Document]) -> Arc<[DocumentTabLabel]> {
    // Typing, switching tabs and repainting do not change a tab's name.
    // Recompute on membership changes, reordering and Save As.
    ui.data_mut(|data| {
        let cache =
            data.get_temp_mut_or_default::<CachedNames>(egui::Id::new("open-document-labels"));
        if !cache
            .documents
            .iter()
            .map(|(id, path)| (*id, path.as_ref()))
            .eq(docs.iter().map(|doc| (doc.id(), doc.path.as_ref())))
        {
            cache.documents = docs
                .iter()
                .map(|doc| (doc.id(), doc.path.clone()))
                .collect();
            cache.names = labels(docs).into();
        }
        cache.names.clone()
    })
}

fn folders(doc: &Document) -> impl Iterator<Item = std::path::Component<'_>> {
    doc.path
        .as_deref()
        .and_then(Path::parent)
        .into_iter()
        .flat_map(|parent| parent.components().rev())
}

fn folder_hint(doc: &Document, depth: usize) -> String {
    let Some(parent) = doc.path.as_deref().and_then(Path::parent) else {
        return "尚未保存到磁盘".to_owned();
    };
    let Some(base) = parent.ancestors().nth(depth) else {
        return parent.display().to_string();
    };
    let suffix = parent.strip_prefix(base).unwrap_or(parent);
    suffix
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join(" / ")
}

fn labels(docs: &[Document]) -> Vec<DocumentTabLabel> {
    let titles: Vec<_> = docs.iter().map(Document::title).collect();
    let mut order: Vec<_> = (0..docs.len()).collect();
    // In reverse directory order, the longest common suffix for any
    // document is shared with one of its two immediate neighbors.
    order.sort_unstable_by(|&a, &b| {
        titles[a]
            .cmp(&titles[b])
            .then_with(|| folders(&docs[a]).cmp(folders(&docs[b])))
    });
    let mut depths = vec![0; docs.len()];
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if titles[a] != titles[b] {
            continue;
        }
        let common = folders(&docs[a])
            .zip(folders(&docs[b]))
            .take_while(|(x, y)| x == y)
            .count();
        depths[a] = depths[a].max(common + 1);
        depths[b] = depths[b].max(common + 1);
    }
    let mut labels: Vec<_> = titles
        .into_iter()
        .enumerate()
        .map(|(i, title)| DocumentTabLabel {
            title,
            folder: (depths[i] > 0).then(|| folder_hint(&docs[i], depths[i])),
            shared_prefix: 0,
        })
        .collect();

    // Different folders can still start with the same long project name.
    // Record a safe break before the first distinct grapheme in each label.
    order.retain(|&i| labels[i].folder.is_some());
    order.sort_unstable_by_key(|&i| (&labels[i].title, &labels[i].folder));
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if labels[a].title != labels[b].title {
            continue;
        }
        let left = labels[a].folder.as_deref().unwrap_or_default();
        let right = labels[b].folder.as_deref().unwrap_or_default();
        let shared = left
            .graphemes(true)
            .zip(right.graphemes(true))
            .take_while(|(x, y)| x == y)
            .map(|(g, _)| g.len())
            .sum::<usize>();
        for i in [a, b] {
            if let Some(path) = labels[i].folder.as_deref() {
                let at = if shared == path.len() {
                    path.grapheme_indices(true)
                        .next_back()
                        .map_or(0, |(byte, _)| byte)
                } else {
                    shared
                };
                labels[i].shared_prefix = labels[i].shared_prefix.max(at);
            }
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_names_notice_save_as_but_ignore_content_changes() {
        let mut docs = [Document::untitled(1), Document::untitled(2)];
        docs[0].path = Some("甲/记录.md".into());
        docs[1].path = Some("乙/记录.md".into());
        let ctx = Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let before = document_names(ui, &docs);
            assert_eq!(before[0].full_name(), "记录.md · 甲");
            docs[0].content.push('字');
            docs[0].update_after_edit();
            assert!(Arc::ptr_eq(&before, &document_names(ui, &docs)));
            docs[1].path = Some("乙/日记.md".into());
            let after = document_names(ui, &docs);
            assert_eq!(after[0].full_name(), "记录.md");
            assert_eq!(after[1].full_name(), "日记.md");
            docs.swap(0, 1);
            assert_eq!(document_names(ui, &docs)[0].full_name(), "日记.md");
        });
    }

    #[test]
    fn folder_abbreviation_keeps_the_distinguishing_grapheme_intact() {
        for pair in [["e\u{301}", "e\u{302}"], ["👩‍🔬", "👩‍💻"], ["南", "北"]] {
            let prefix = "重复的长目录/野外考察项目 · 观察站";
            let docs = pair.map(|g| {
                let mut doc = Document::untitled(1);
                doc.path = Some(format!("{prefix}{g}区/记录/README.md").into());
                doc
            });
            for (name, distinct) in labels(&docs).iter().zip(pair) {
                let suffix = &name.folder.as_ref().unwrap()[name.shared_prefix..];
                assert_eq!(suffix, format!("{distinct}区 / 记录"));
            }
        }
    }

    #[test]
    fn long_folder_names_remain_distinguishable_at_the_narrowest_width() {
        let docs = ["南", "北"].map(|area| {
            let mut doc = Document::untitled(1);
            doc.path = Some(format!("野外考察项目 · 观察站{area}区/记录/README.md").into());
            doc
        });
        let ctx = Context::default();
        install_fonts(&ctx);
        let names = labels(&docs);
        for (doc, name) in docs.iter().zip(&names) {
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                document_tab(
                    ui,
                    name,
                    doc.path.as_deref(),
                    true,
                    true,
                    app_palette(false),
                    116.,
                );
            });
            let shown = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(
                        t.galley
                            .rows
                            .iter()
                            .flat_map(|r| r.glyphs.iter().map(|g| g.chr))
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect::<String>();
            assert!(
                shown.contains(if name.full_name().contains('南') {
                    '南'
                } else {
                    '北'
                }),
                "{shown}"
            );
        }
    }

    #[test]
    fn names_use_only_as_many_parent_directories_as_each_document_needs() {
        let paths = [
            "项目/南区/记录/README.md",
            "项目/唯一.md",
            "项目/北区/记录/README.md",
            "其他/北区/记录/README.md",
            "项目/归档/README.md",
            "项目/归档/未命名.md",
        ];
        let mut docs: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let mut doc = Document::untitled(1);
                doc.path = Some(path.into());
                doc
            })
            .collect();
        docs.push(Document::untitled(1));
        let labels = labels(&docs);
        assert_eq!(
            labels
                .iter()
                .map(|label| label.folder.as_deref())
                .collect::<Vec<_>>(),
            [
                Some("南区 / 记录"),
                None,
                Some("项目 / 北区 / 记录"),
                Some("其他 / 北区 / 记录"),
                Some("归档"),
                Some("归档"),
                Some("尚未保存到磁盘")
            ]
        );
    }
}
