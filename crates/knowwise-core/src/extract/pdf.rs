//! PDF text layer via pdf_oxide. No OCR.

use std::path::Path;

use pdf_oxide::extractors::auto::PageKind;
use pdf_oxide::extractors::page_labels::PageLabelExtractor;
use pdf_oxide::layout::TextSpan;
use pdf_oxide::{PdfDocument, ReadingOrder};

use crate::model::{Block, BlockKind, DocType, Document, Locator, ReasonCode};
use crate::normalize::normalize_text;

use super::Extraction;

pub fn extract_pdf(path: &Path) -> Extraction {
    let doc = match PdfDocument::open(path) {
        Ok(doc) => doc,
        Err(err) => {
            let msg = err.to_string();
            let reason = if msg.to_lowercase().contains("encrypt") {
                ReasonCode::Encrypted
            } else {
                ReasonCode::Corrupt
            };
            return Extraction::skipped(DocType::Pdf, reason, msg);
        }
    };
    if doc.is_encrypted() && !doc.is_authenticated() {
        return Extraction::skipped(DocType::Pdf, ReasonCode::Encrypted, "encrypted");
    }
    let count = match doc.page_count() {
        Ok(n) => n,
        Err(err) => {
            let msg = err.to_string();
            let reason = if msg.to_lowercase().contains("encrypt") {
                ReasonCode::Encrypted
            } else {
                ReasonCode::Corrupt
            };
            return Extraction::skipped(DocType::Pdf, reason, msg);
        }
    };
    let labels = PageLabelExtractor::extract(&doc).ok();
    let mut out = Document::new(DocType::Pdf);
    for page_index in 0..count {
        let page_no = (page_index + 1) as u32;
        let spans =
            match doc.extract_spans_with_reading_order(page_index, ReadingOrder::ColumnAware) {
                Ok(spans) => spans,
                Err(err) => {
                    let msg = err.to_string();
                    if msg.to_lowercase().contains("encrypt") {
                        return Extraction::skipped(DocType::Pdf, ReasonCode::Encrypted, msg);
                    }
                    out.best_effort = true;
                    out.warnings.push(format!("page {page_no}: {msg}"));
                    Vec::new()
                }
            };
        let lines = lines_from_spans(spans);
        if lines.is_empty() {
            match doc.classify_page(page_index) {
                Ok(class) if matches!(class.kind, PageKind::Scanned) => {
                    out.no_text_pages.push(page_no);
                }
                Ok(_) => {}
                Err(err) => {
                    let msg = err.to_string();
                    if msg.to_lowercase().contains("encrypt") {
                        return Extraction::skipped(DocType::Pdf, ReasonCode::Encrypted, msg);
                    }
                    out.warnings.push(format!("page {page_no}: {msg}"));
                }
            }
            continue;
        }
        let page_label = labels.as_ref().and_then(|ranges| {
            let label = PageLabelExtractor::get_label(ranges, page_index);
            if label.is_empty() {
                None
            } else {
                Some(label)
            }
        });
        for (i, line) in lines.into_iter().enumerate() {
            let line_no = (i + 1) as u32;
            if out.title.is_empty() {
                out.title = line.clone();
            }
            out.blocks.push(Block {
                text: line,
                locator: Locator::Pdf {
                    page: page_no,
                    page_label: page_label.clone(),
                    line_start: line_no,
                    line_end: line_no,
                },
                kind: BlockKind::Paragraph,
                heading_path: Vec::new(),
                container: format!("page:{page_no}"),
            });
        }
    }
    Extraction::ok(out)
}

fn lines_from_spans(spans: Vec<TextSpan>) -> Vec<String> {
    let mut spans: Vec<TextSpan> = spans
        .into_iter()
        .filter(|span| !span.text.trim().is_empty())
        .collect();
    if spans.is_empty() {
        return Vec::new();
    }
    spans.sort_by(|a, b| a.bbox.x.total_cmp(&b.bbox.x));
    // The right edge of the open column is kept as a running maximum, so
    // grouping is linear in spans rather than quadratic.
    let mut columns: Vec<Vec<TextSpan>> = Vec::new();
    let mut right = f32::MIN;
    for span in spans {
        let span_right = span.bbox.x + span.bbox.width.max(0.0);
        if columns.is_empty() || span.bbox.x > right + 36.0 {
            columns.push(vec![span]);
            right = span_right;
        } else if let Some(col) = columns.last_mut() {
            col.push(span);
            right = right.max(span_right);
        }
    }
    let mut lines = Vec::new();
    for mut column in columns {
        // pdf_oxide reports PDF user space: larger y is higher on the page.
        column.sort_by(|a, b| {
            b.bbox
                .y
                .total_cmp(&a.bbox.y)
                .then(a.bbox.x.total_cmp(&b.bbox.x))
        });
        let mut current = String::new();
        let mut current_y = f32::NAN;
        let mut current_h = 8.0f32;
        for span in column {
            let text = span.text.trim();
            if text.is_empty() {
                continue;
            }
            let same = current_y.is_finite()
                && (span.bbox.y - current_y).abs()
                    <= current_h.max(span.bbox.height.abs()).max(1.0) * 0.6;
            if !same && !current.is_empty() {
                lines.push(normalize_text(current.trim()));
                current.clear();
            }
            if !current.is_empty() && !current.ends_with(' ') {
                current.push(' ');
            }
            current.push_str(text);
            current_y = span.bbox.y;
            current_h = span.bbox.height.abs().max(current_h);
        }
        if !current.trim().is_empty() {
            lines.push(normalize_text(current.trim()));
        }
    }
    lines.into_iter().filter(|s| !s.is_empty()).collect()
}
