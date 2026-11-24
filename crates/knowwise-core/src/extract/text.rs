//! Plain text, Markdown, CSV, and TSV. Positions are source lines.

use std::path::Path;

use encoding_rs::Encoding;
use unicode_normalization::UnicodeNormalization;

use crate::model::{Block, BlockKind, DocType, Document, Locator, ReasonCode};
use crate::normalize::normalize_text;

use super::Extraction;

pub fn extract_text_file(path: &Path, kind: DocType) -> Extraction {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Extraction::skipped(kind, ReasonCode::PermissionDenied, err.to_string());
        }
        Err(err) => return Extraction::skipped(kind, ReasonCode::IoError, err.to_string()),
    };
    let (decoded, _, _) = decode(&bytes);
    let mut doc = Document::new(kind);
    if kind == DocType::Markdown {
        doc.title = markdown_title(&decoded);
    }
    let outline = if kind == DocType::Markdown {
        markdown_outline(&decoded)
    } else {
        std::collections::BTreeMap::new()
    };
    let mut heading: Vec<String> = Vec::new();
    let mut line_no = 1u32;
    for line in split_lines(&decoded) {
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        let text = normalize_text(trimmed_end);
        if kind == DocType::Markdown {
            if let Some((level, title)) = outline.get(&line_no).cloned() {
                heading.truncate(level.saturating_sub(1) as usize);
                heading.push(title.clone());
                let heading_path = heading.clone();
                doc.blocks.push(Block {
                    text: normalize_text(&title),
                    locator: Locator::Markdown {
                        line_start: line_no,
                        line_end: line_no,
                        heading_path: heading_path.clone(),
                    },
                    kind: BlockKind::Heading { level },
                    heading_path: heading_path.clone(),
                    container: format!("md:{}", heading_path.join(" / ")),
                });
                line_no += 1;
                continue;
            }
        }
        if !text.trim().is_empty() {
            let locator = if kind == DocType::Markdown {
                Locator::Markdown {
                    line_start: line_no,
                    line_end: line_no,
                    heading_path: heading.clone(),
                }
            } else {
                Locator::Text {
                    line_start: line_no,
                    line_end: line_no,
                }
            };
            let container = if kind == DocType::Markdown {
                format!("md:{}", heading.join(" / "))
            } else {
                "text".to_string()
            };
            doc.blocks.push(Block {
                text,
                locator,
                kind: BlockKind::Paragraph,
                heading_path: heading.clone(),
                container,
            });
        }
        line_no += 1;
    }
    Extraction::ok(doc)
}

fn decode(bytes: &[u8]) -> (String, usize, bool) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (cow, _, _) = encoding_rs::UTF_8.decode(&bytes[3..]);
        return (cow.into_owned(), 3, true);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return (cow.into_owned(), 2, false);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return (cow.into_owned(), 2, false);
    }
    if std::str::from_utf8(bytes).is_ok() {
        return (String::from_utf8_lossy(bytes).into_owned(), 0, true);
    }
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    (cow.into_owned(), 0, false)
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\n' {
            lines.push(&text[start..i + 1]);
            start = i + 1;
            i += 1;
            continue;
        }
        if b[i] == b'\r' {
            let end = if i + 1 < b.len() && b[i + 1] == b'\n' {
                i + 2
            } else {
                i + 1
            };
            lines.push(&text[start..end]);
            start = end;
            i = end;
            continue;
        }
        i += 1;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn markdown_outline(text: &str) -> std::collections::BTreeMap<u32, (u8, String)> {
    use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
    let mut out = std::collections::BTreeMap::new();
    let mut open: Option<(u8, std::ops::Range<usize>)> = None;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                open = Some((heading_level(level), range));
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, range)) = open.take() {
                    let line =
                        text[..range.start].bytes().filter(|b| *b == b'\n').count() as u32 + 1;
                    let raw = text.get(range).unwrap_or("").trim();
                    let title = raw.trim_start_matches('#').trim().to_string();
                    if !title.is_empty() {
                        out.insert(line, (level, title));
                    }
                }
            }
            _ => {}
        }
    }
    let _ = HeadingLevel::H1;
    out
}

fn heading_level(level: pulldown_cmark::HeadingLevel) -> u8 {
    use pulldown_cmark::HeadingLevel::*;
    match level {
        H1 => 1,
        H2 => 2,
        H3 => 3,
        H4 => 4,
        H5 => 5,
        H6 => 6,
    }
}

fn markdown_heading(line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim();
    if !trimmed.starts_with('#') {
        return None;
    }
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].trim();
    if rest.is_empty() {
        return None;
    }
    Some((hashes as u8, rest.to_string()))
}

fn markdown_title(text: &str) -> String {
    for line in text.lines() {
        if let Some((1, title)) = markdown_heading(line) {
            return normalize_text(&title);
        }
    }
    String::new()
}

/// Used by the HTML charset path. `label` is an encoding name such as `windows-1252`.
pub fn decode_with_label(bytes: &[u8], label: Option<&str>) -> String {
    if let Some(label) = label {
        if let Some(enc) = Encoding::for_label(label.as_bytes()) {
            let (cow, _, _) = enc.decode(bytes);
            return cow.into_owned().nfc().collect();
        }
    }
    decode(bytes).0
}
