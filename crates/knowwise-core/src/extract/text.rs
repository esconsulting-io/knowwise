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
    let (outline, underlines) = if kind == DocType::Markdown {
        markdown_outline(&decoded)
    } else {
        Default::default()
    };
    if kind == DocType::Markdown {
        // The first level-1 heading the parser saw (so `# x` inside a code
        // fence is not a title).
        doc.title = outline
            .values()
            .find(|(level, _)| *level == 1)
            .map(|(_, title)| normalize_text(title))
            .unwrap_or_default();
    }
    let mut heading: Vec<String> = Vec::new();
    let mut heading_levels: Vec<u8> = Vec::new();
    let mut line_no = 1u32;
    for line in split_lines(&decoded) {
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        let text = normalize_text(trimmed_end);
        if kind == DocType::Markdown {
            // The `====` / `----` line under a setext heading is not text.
            if underlines.contains(&line_no) {
                line_no += 1;
                continue;
            }
            if let Some((level, title)) = outline.get(&line_no).cloned() {
                while heading_levels.last().is_some_and(|old| *old >= level) {
                    heading_levels.pop();
                    heading.pop();
                }
                heading_levels.push(level);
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

type Outline = (
    std::collections::BTreeMap<u32, (u8, String)>,
    std::collections::HashSet<u32>,
);

/// Headings by 1-based line, plus the underline lines of setext headings.
/// Line numbers follow `split_lines` (`\n`, `\r\n`, or a lone `\r`) and are
/// counted incrementally, so the cost is linear in the file size.
fn markdown_outline(text: &str) -> Outline {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = std::collections::BTreeMap::new();
    let mut underlines = std::collections::HashSet::new();
    let mut open: Option<(u8, std::ops::Range<usize>)> = None;
    let mut counted_to = 0usize;
    let mut line = 1u32;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                open = Some((heading_level(level), range));
            }
            Event::End(TagEnd::Heading(_)) => {
                let Some((level, range)) = open.take() else {
                    continue;
                };
                if range.start >= counted_to {
                    line += count_breaks(&text.as_bytes()[counted_to..range.start]);
                    counted_to = range.start;
                }
                let raw = text.get(range).unwrap_or("");
                let mut raw_lines = raw.lines();
                let first = raw_lines.next().unwrap_or("").trim();
                let extra = raw_lines.filter(|l| !l.trim().is_empty()).count() as u32;
                let title = strip_atx(first);
                if !title.is_empty() {
                    out.insert(line, (level, title));
                    if extra > 0 {
                        underlines.insert(line + extra);
                    }
                }
            }
            _ => {}
        }
    }
    (out, underlines)
}

fn count_breaks(bytes: &[u8]) -> u32 {
    let mut n = 0u32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => n += 1,
            b'\r' if bytes.get(i + 1) != Some(&b'\n') => n += 1,
            _ => {}
        }
        i += 1;
    }
    n
}

/// `## Title ##` -> `Title`. A closing run of `#` counts only after a space.
fn strip_atx(line: &str) -> String {
    let rest = line.trim_start_matches('#').trim();
    let without_close = rest.trim_end_matches('#');
    if without_close.len() != rest.len()
        && (without_close.is_empty() || without_close.ends_with(char::is_whitespace))
    {
        without_close.trim().to_string()
    } else {
        rest.to_string()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_handles_setext_closing_hashes_and_cr_only_files() {
        let (outline, underlines) =
            markdown_outline("Intro\n=====\n\ntext\n\n## Usage ##\n\n```\n# not a heading\n```\n");
        assert_eq!(outline.get(&1), Some(&(1, "Intro".to_string())));
        assert!(underlines.contains(&2));
        assert_eq!(outline.get(&6), Some(&(2, "Usage".to_string())));
        assert_eq!(outline.len(), 2);
        let (outline, _) = markdown_outline("# One\rbody\r## Two\r");
        assert_eq!(outline.get(&3), Some(&(2, "Two".to_string())));
    }
}
