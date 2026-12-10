//! Turn a file into a [`Document`](crate::Document).

#[cfg(feature = "html")]
mod html;
mod ooxml;
#[cfg(feature = "pdf")]
mod pdf;
mod text;

pub(crate) use text::decode_with_label;

use std::path::Path;

use crate::model::{DocType, Document, ReasonCode};
use crate::options::ExtractOptions;
use crate::sniff::{self, Detected};

#[derive(Debug)]
pub struct Extraction {
    pub document: Document,
    pub reason: ReasonCode,
    pub detail: Option<String>,
}

impl Extraction {
    fn ok(document: Document) -> Self {
        let reason = if !document.no_text_pages.is_empty() {
            ReasonCode::NoTextLayer
        } else if document.best_effort {
            ReasonCode::OkBestEffort
        } else {
            ReasonCode::Ok
        };
        let detail = if document.no_text_pages.is_empty() {
            None
        } else {
            Some(format!(
                "{} page(s) without a text layer",
                document.no_text_pages.len()
            ))
        };
        Self {
            document,
            reason,
            detail,
        }
    }

    pub(crate) fn skipped(
        doc_type: DocType,
        reason: ReasonCode,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            document: Document::new(doc_type),
            reason,
            detail: Some(detail.into()),
        }
    }
}

pub fn extract_path(path: &Path, opts: &ExtractOptions) -> Extraction {
    if path.is_dir() {
        return dispatch(path, opts);
    }
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) => return io_failure(&err),
    };
    // FIFOs, sockets and devices are never read: a FIFO or /dev/zero would
    // block or stream forever.
    if !meta.is_file() {
        return Extraction::skipped(DocType::Text, ReasonCode::Unsupported, "not a regular file");
    }
    // Opened once here so an unreadable file is a permission failure, not an
    // "unsupported" result from the sniffer.
    if let Err(err) = std::fs::File::open(path) {
        return io_failure(&err);
    }
    dispatch(path, opts)
}

fn io_failure(err: &std::io::Error) -> Extraction {
    let reason = if err.kind() == std::io::ErrorKind::PermissionDenied {
        ReasonCode::PermissionDenied
    } else {
        ReasonCode::IoError
    };
    Extraction::skipped(DocType::Text, reason, err.to_string())
}

fn dispatch(path: &Path, opts: &ExtractOptions) -> Extraction {
    match sniff::detect(path) {
        Detected::Text(kind) => text::extract_text_file(path, kind),
        Detected::Html => {
            #[cfg(feature = "html")]
            {
                html::extract_html_file(path)
            }
            #[cfg(not(feature = "html"))]
            {
                Extraction::skipped(
                    DocType::Html,
                    ReasonCode::Unsupported,
                    "html feature disabled",
                )
            }
        }
        Detected::Pdf => {
            #[cfg(feature = "pdf")]
            {
                pdf::extract_pdf(path)
            }
            #[cfg(not(feature = "pdf"))]
            {
                Extraction::skipped(
                    DocType::Pdf,
                    ReasonCode::Unsupported,
                    "pdf feature disabled",
                )
            }
        }
        Detected::Docx => {
            if cfg!(feature = "office") {
                ooxml::extract_docx(path, opts)
            } else {
                Extraction::skipped(
                    DocType::Docx,
                    ReasonCode::Unsupported,
                    "office feature disabled",
                )
            }
        }
        Detected::Pptx => {
            if cfg!(feature = "office") {
                ooxml::extract_pptx(path, opts)
            } else {
                Extraction::skipped(
                    DocType::Pptx,
                    ReasonCode::Unsupported,
                    "office feature disabled",
                )
            }
        }
        Detected::LegacyDoc => {
            Extraction::skipped(DocType::Docx, ReasonCode::LegacyUnsupported, "doc")
        }
        Detected::LegacyPpt => {
            Extraction::skipped(DocType::Pptx, ReasonCode::LegacyUnsupported, "ppt")
        }
        Detected::Encrypted => {
            Extraction::skipped(DocType::Docx, ReasonCode::Encrypted, "encrypted")
        }
        Detected::Iwork { kind, detail } => {
            if cfg!(feature = "iwork") {
                Extraction::skipped(kind, ReasonCode::Unsupported, detail)
            } else {
                Extraction::skipped(kind, ReasonCode::Unsupported, "iwork feature disabled")
            }
        }
        Detected::Unsupported { detail } => {
            let doc_type = DocType::Text;
            let reason = if detail == "corrupt" {
                ReasonCode::Corrupt
            } else {
                ReasonCode::Unsupported
            };
            Extraction::skipped(doc_type, reason, detail)
        }
    }
}

pub fn render_markdown(doc: &Document) -> String {
    let mut out = String::new();
    if !doc.title.is_empty() && !matches!(doc.doc_type, DocType::Markdown | DocType::Pptx) {
        out.push_str("# ");
        out.push_str(&doc.title);
        out.push_str("\n\n");
    }
    let mut last_slide = 0u32;
    let mut row: Vec<(u32, String)> = Vec::new();
    let mut row_id: Option<(u32, u32)> = None;
    let flush_row = |row: &mut Vec<(u32, String)>, out: &mut String| {
        if row.is_empty() {
            return;
        }
        row.sort_by_key(|(c, _)| *c);
        out.push('|');
        for (_, cell) in row.iter() {
            out.push(' ');
            out.push_str(&cell.replace('|', "\\|"));
            out.push_str(" |");
        }
        out.push('\n');
        row.clear();
    };
    for block in &doc.blocks {
        if let crate::model::Locator::Pptx { slide, notes, .. } = &block.locator {
            if *slide != last_slide && !notes {
                if last_slide != 0 {
                    out.push_str("\n---\n\n");
                }
                out.push_str(&format!("## Slide {slide}\n\n"));
                last_slide = *slide;
            }
        }
        match &block.kind {
            crate::model::BlockKind::TableCell { table, row: r, col } => {
                if row_id != Some((*table, *r)) {
                    if row_id.is_some() {
                        flush_row(&mut row, &mut out);
                        out.push('\n');
                    }
                    row_id = Some((*table, *r));
                }
                row.push((*col, block.text.clone()));
                continue;
            }
            _ => {
                if row_id.is_some() {
                    flush_row(&mut row, &mut out);
                    out.push('\n');
                    row_id = None;
                }
            }
        }
        match &block.kind {
            crate::model::BlockKind::Heading { level } => {
                let level = (*level).clamp(1, 6);
                for _ in 0..level {
                    out.push('#');
                }
                out.push(' ');
                out.push_str(block.text.trim());
                out.push_str("\n\n");
            }
            crate::model::BlockKind::ListItem => {
                out.push_str("- ");
                out.push_str(block.text.trim());
                out.push('\n');
            }
            crate::model::BlockKind::Code => {
                out.push_str("```\n");
                out.push_str(&block.text);
                out.push_str("\n```\n\n");
            }
            crate::model::BlockKind::Note => {
                out.push_str("> **Notes:** ");
                out.push_str(block.text.trim());
                out.push_str("\n\n");
            }
            crate::model::BlockKind::Paragraph | crate::model::BlockKind::TableCell { .. } => {
                out.push_str(block.text.trim());
                out.push_str("\n\n");
            }
        }
    }
    if row_id.is_some() {
        flush_row(&mut row, &mut out);
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Fuzz entry. Never panics; extraction failures are discarded.
#[cfg(feature = "fuzzing")]
pub fn fuzz_input(label: &str, bytes: &[u8]) {
    // No catch_unwind here: a panic in an extractor is exactly what the
    // fuzzer must report. (The indexer catches panics in `extract_bounded`.)
    let _ = sniff::detect_bytes(label, bytes);
    let dir = std::env::temp_dir().join(format!("kw-fuzz-{}-{}", std::process::id(), label));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(label);
    if std::fs::write(&path, bytes).is_ok() {
        let _ = extract_path(&path, &ExtractOptions::default());
        let _ = std::fs::remove_file(&path);
    }
}
