//! One owned document snapshot per export. Cancellation is cooperative up
//! to (but never after) the transition to disk or to the system printer.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

use super::target::OutputFile;
use crate::{
    document::{DocumentSnapshot, SnapshotToken},
    markdown,
};

#[derive(Clone, Debug)]
pub(crate) enum Destination {
    Html(PathBuf),
    Pdf(PathBuf),
    Print,
}

impl Destination {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Html(_) => "导出 HTML",
            Self::Pdf(_) => "导出 PDF",
            Self::Print => "打印",
        }
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Html(p) | Self::Pdf(p) => Some(p),
            Self::Print => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Preparing,
    Images,
    Layout,
    Writing,
    Printing,
    Cancelling,
}

impl Phase {
    pub(crate) fn can_cancel(self) -> bool {
        matches!(self, Self::Preparing | Self::Images | Self::Layout)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Preparing => "准备文稿",
            Self::Images => "读取图片",
            Self::Layout => "生成页面",
            Self::Writing => "写入文件",
            Self::Printing => "提交打印",
            Self::Cancelling => "正在取消",
        }
    }
}

#[derive(Clone)]
struct Progress(Arc<Mutex<Phase>>);

impl Progress {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Phase::Preparing)))
    }

    fn phase(&self) -> Phase {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Never hold this lock across an I/O operation or a rendering call.
    fn advance(&self, next: Phase) -> bool {
        let mut phase = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !phase.can_cancel() {
            return false;
        }
        *phase = next;
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Finished(PathBuf),
    Cancelled,
}

pub(crate) struct Job {
    pub(crate) token: SnapshotToken,
    pub(crate) title: String,
    pub(crate) destination: Destination,
    progress: Progress,
    worker: JoinHandle<Result<Outcome, String>>,
}

impl Job {
    pub(crate) fn start(
        snapshot: DocumentSnapshot,
        title: String,
        base: PathBuf,
        dark: bool,
        destination: Destination,
    ) -> Result<Self, String> {
        let token = snapshot.token();
        let progress = Progress::new();
        let state = progress.clone();
        let name = title.clone();
        let output = destination.clone();
        let worker = thread::Builder::new()
            .name("rupora-export".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                run(
                    &snapshot,
                    &name,
                    &base,
                    dark,
                    &output,
                    &state,
                    super::submit_print,
                )
            })
            .map_err(|e| format!("无法启动导出任务：{e}"))?;
        Ok(Self {
            token,
            title,
            destination,
            progress,
            worker,
        })
    }

    pub(crate) fn phase(&self) -> Phase {
        self.progress.phase()
    }

    pub(crate) fn cancel(&self) -> bool {
        !self.ready() && self.progress.advance(Phase::Cancelling)
    }

    pub(crate) fn ready(&self) -> bool {
        self.worker.is_finished()
    }

    pub(crate) fn finish(self) -> Result<Outcome, String> {
        let result = self
            .worker
            .join()
            .map_err(|_| "导出线程异常结束，请检查目标文件。".to_owned())?;
        if self.progress.phase() == Phase::Cancelling {
            return Ok(Outcome::Cancelled);
        }
        result
    }
}

fn run(
    snapshot: &DocumentSnapshot,
    title: &str,
    base: &Path,
    dark: bool,
    destination: &Destination,
    progress: &Progress,
    submit: impl FnOnce(&[u8]) -> Result<PathBuf, String>,
) -> Result<Outcome, String> {
    let file = destination.path().map(OutputFile::capture).transpose()?;
    if !progress.advance(Phase::Images) {
        return Ok(Outcome::Cancelled);
    }
    let images = super::load_local_images(snapshot.text(), Some(base))?;
    if !progress.advance(Phase::Layout) {
        return Ok(Outcome::Cancelled);
    }
    // Keep the chosen theme for file exports. Paper is always light.
    let dark = dark && !matches!(destination, Destination::Print);
    let html = markdown::render_html_document(snapshot.text(), title, dark);
    if progress.phase() == Phase::Cancelling {
        return Ok(Outcome::Cancelled);
    }
    let bytes = match destination {
        Destination::Html(_) => super::embed_local_images(&html, &images)?.into_bytes(),
        Destination::Pdf(_) | Destination::Print => super::render_pdf_with_images(&html, &images)?,
    };
    drop(html);
    drop(images);
    if let Some((file, path)) = file.zip(destination.path()) {
        if !progress.advance(Phase::Writing) {
            return Ok(Outcome::Cancelled);
        }
        file.write(&bytes)?;
        Ok(Outcome::Finished(path.to_owned()))
    } else {
        if !progress.advance(Phase::Printing) {
            return Ok(Outcome::Cancelled);
        }
        submit(&bytes).map(Outcome::Finished)
    }
}

#[cfg(test)]
impl Job {
    /// Let UI tests exercise the exact completion and cancellation boundary
    /// without assuming a minimum rendering time or contacting a printer.
    pub(crate) fn pending(
        document: &crate::document::Document,
        destination: Destination,
    ) -> (Self, std::sync::mpsc::Sender<Result<Outcome, String>>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let progress = Progress::new();
        progress.advance(Phase::Layout);
        let worker =
            thread::spawn(move || rx.recv().unwrap_or_else(|_| Err("test stopped".to_owned())));
        (
            Self {
                token: document.snapshot_token(),
                title: document.title(),
                destination,
                progress,
                worker,
            },
            tx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;
    use std::fs;

    #[test]
    fn cancellation_stops_before_writing_and_never_submits_a_print_job() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("result.pdf");
        fs::write(&path, b"previous").unwrap();
        let snapshot = Document::untitled(1).snapshot();
        for output in [Destination::Pdf(path.clone()), Destination::Print] {
            let progress = Progress::new();
            assert!(progress.advance(Phase::Cancelling));
            let result = run(
                &snapshot,
                "Note",
                dir.path(),
                false,
                &output,
                &progress,
                |_| panic!("printer invoked"),
            )
            .unwrap();
            assert_eq!(result, Outcome::Cancelled);
            assert_eq!(fs::read(&path).unwrap(), b"previous");
        }
    }

    #[test]
    fn cancellation_and_publication_are_mutually_exclusive() {
        for stage in [Phase::Writing, Phase::Printing] {
            let progress = Progress::new();
            assert!(progress.advance(Phase::Images));
            assert!(progress.advance(Phase::Layout));
            assert!(progress.advance(stage));
            assert!(!progress.advance(Phase::Cancelling));
            assert_eq!(progress.phase(), stage);
            let cancelled = Progress::new();
            assert!(cancelled.advance(Phase::Cancelling));
            assert!(!cancelled.advance(stage));
        }
    }

    #[test]
    fn print_uses_a_light_page_even_for_a_dark_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mut doc = Document::untitled(1);
        doc.content = "# Field report\n\nPrint this version.\n".to_owned();
        let snapshot = doc.snapshot();
        doc.content = "New version".to_owned();
        let progress = Progress::new();
        let result=run(&snapshot,"Field report",dir.path(),true,&Destination::Print,&progress,|bytes|{
            assert_eq!(progress.phase(),Phase::Printing);
            assert!(!progress.advance(Phase::Cancelling));
            let parsed=printpdf::PdfDocument::parse(bytes,&printpdf::PdfParseOptions{fail_on_error:true}, &mut Vec::new()).unwrap();
            let text=parsed.extract_text().concat().join("").split_whitespace().collect::<String>();
            assert!(text.contains("Printthisversion.")&&!text.contains("Newversion"));
            let background=|col:&printpdf::Rgb| (col.r-17./255.).abs()<0.002 && (col.g-19./255.).abs()<0.002 && (col.b-24./255.).abs()<0.002;
            assert!(!parsed.pages[0].ops.iter().any(|op| matches!(op, printpdf::Op::SetFillColor{col:printpdf::Color::Rgb(col)} if background(col))));
            Ok(PathBuf::from("mock.pdf"))
        }).unwrap();
        assert_eq!(result, Outcome::Finished(PathBuf::from("mock.pdf")));
    }
}
