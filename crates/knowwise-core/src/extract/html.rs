//! HTML visible text. Tokenizer is html5gum, which reports byte spans.
//!
//! html5ever's token sink only exposes a line number. Byte offsets on a
//! minified document need a span, so this crate uses html5gum. Line numbers
//! are derived from those spans. Non-UTF-8 files are decoded first and do
//! not carry file byte offsets.

use std::path::Path;

use html5gum::{DefaultEmitter, Token, Tokenizer};

use crate::model::{Block, BlockKind, DocType, Document, Locator, ReasonCode};
use crate::normalize::normalize_text;

use super::text::decode_with_label;
use super::Extraction;

pub fn extract_html_file(path: &Path) -> Extraction {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Extraction::skipped(
                DocType::Html,
                ReasonCode::PermissionDenied,
                err.to_string(),
            );
        }
        Err(err) => {
            return Extraction::skipped(DocType::Html, ReasonCode::IoError, err.to_string())
        }
    };
    extract_html_bytes(&bytes)
}

pub fn extract_html_bytes(bytes: &[u8]) -> Extraction {
    let (input, offsets_ok, line_base) = prepare(bytes);
    let line_starts = line_starts(&input);
    let mut doc = Document::new(DocType::Html);
    let mut skip: Vec<String> = Vec::new();
    let mut heading: Vec<String> = Vec::new();
    let mut in_title = false;
    let mut title_buf = String::new();
    let mut acc = LineAcc::default();
    let mut table_index = 0u32;
    let mut table_depth = 0u32;
    let mut row = 0u32;
    let mut col = 0u32;
    let mut in_cell = false;
    let mut list_depth = 0u32;
    let mut heading_level: Option<u8> = None;

    let emitter = DefaultEmitter::<usize>::new_with_span();
    let tokenizer = Tokenizer::new_with_emitter(input.as_slice(), emitter);
    for token in tokenizer {
        let token = match token {
            Ok(token) => token,
            Err(err) => match err {},
        };
        match token {
            Token::StartTag(tag) => {
                let name = lossy(&tag.name).to_ascii_lowercase();
                if !skip.is_empty() {
                    // Track every open element inside a hidden subtree, so a
                    // nested element of the same name cannot end the hiding.
                    if !tag.self_closing && !is_void_element(&name) {
                        skip.push(name);
                    }
                    continue;
                }
                if should_skip(&name, &tag.attributes)
                    && !tag.self_closing
                    && !is_void_element(&name)
                {
                    flush(
                        &mut acc,
                        &mut doc,
                        &heading,
                        in_cell,
                        table_index,
                        row,
                        col,
                        list_depth,
                        heading_level,
                        offsets_ok,
                    );
                    skip.push(name);
                    continue;
                }
                // A hidden void element (`<img aria-hidden="true">`) has no
                // end tag. It is dropped by itself and hides nothing after it.
                if should_skip(&name, &tag.attributes) {
                    continue;
                }
                if !is_inline_text_element(&name) {
                    acc.separate_next = true;
                }
                match name.as_str() {
                    "title" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        in_title = true;
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        heading_level = Some(name.as_bytes()[1] - b'0');
                    }
                    "p" | "div" | "section" | "article" | "header" | "footer" | "li" | "br"
                    | "tr" | "blockquote" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        if name == "li" {
                            list_depth += 1;
                        }
                        if name == "tr" && table_depth > 0 {
                            row += 1;
                            col = 0;
                        }
                    }
                    "table" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        table_depth += 1;
                        if table_depth == 1 {
                            table_index += 1;
                            row = 0;
                            col = 0;
                        }
                    }
                    "td" | "th" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        col += 1;
                        if row == 0 {
                            row = 1;
                        }
                        in_cell = true;
                    }
                    "ul" | "ol" => list_depth += 1,
                    _ => {}
                }
            }
            Token::EndTag(tag) => {
                let name = lossy(&tag.name).to_ascii_lowercase();
                if !skip.is_empty() {
                    // An end tag closes the nearest open element of that name
                    // and any unclosed elements inside it (`<p>` without `</p>`).
                    if let Some(pos) = skip.iter().rposition(|s| s == &name) {
                        skip.truncate(pos);
                    }
                    continue;
                }
                if !is_inline_text_element(&name) {
                    acc.separate_next = true;
                }
                match name.as_str() {
                    "title" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            false,
                            table_index,
                            row,
                            col,
                            list_depth,
                            None,
                            offsets_ok,
                        );
                        doc.title = normalize_text(title_buf.trim());
                        // The title text was also accumulated if we didn't skip it.
                        in_title = false;
                        title_buf.clear();
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let level = name.as_bytes()[1] - b'0';
                        flush_heading(&mut acc, &mut doc, &mut heading, level, offsets_ok);
                        heading_level = None;
                    }
                    "td" | "th" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            true,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        in_cell = false;
                    }
                    "table" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        table_depth = table_depth.saturating_sub(1);
                        in_cell = false;
                    }
                    "ul" | "ol" | "li" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                        list_depth = list_depth.saturating_sub(1);
                    }
                    "p" | "div" | "section" | "article" | "tr" => {
                        flush(
                            &mut acc,
                            &mut doc,
                            &heading,
                            in_cell,
                            table_index,
                            row,
                            col,
                            list_depth,
                            heading_level,
                            offsets_ok,
                        );
                    }
                    _ => {}
                }
            }
            Token::String(spanned) => {
                if !skip.is_empty() {
                    continue;
                }
                let raw = lossy(&spanned.value);
                if in_title {
                    title_buf.push_str(&raw);
                }
                let line = line_of(&line_starts, spanned.span.start).saturating_add(line_base);
                acc.push(line, &raw, spanned.span.start, spanned.span.end, offsets_ok);
            }
            Token::Comment(_)
            | Token::Doctype(_)
            | Token::Error(_)
            | Token::ProcessingInstruction(_) => {}
        }
    }
    flush(
        &mut acc,
        &mut doc,
        &heading,
        in_cell,
        table_index,
        row,
        col,
        list_depth,
        heading_level,
        offsets_ok,
    );
    if doc.title.is_empty() {
        if let Some(block) = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 1 }))
        {
            doc.title = block.text.clone();
        }
    }
    let _ = line_base;
    Extraction::ok(doc)
}

#[derive(Default)]
struct LineAcc {
    line: u32,
    text: String,
    byte_start: Option<u64>,
    byte_end: Option<u64>,
    // Unknown/control elements retain their existing separating behavior.
    separate_next: bool,
}

impl LineAcc {
    fn push(&mut self, line: u32, raw: &str, start: usize, end: usize, offsets_ok: bool) {
        if raw.chars().all(|c| c.is_whitespace()) && self.text.is_empty() {
            return;
        }
        if self.line != 0 && line != self.line && !self.text.trim().is_empty() {
            // Caller flushes on tags. A newline inside a text node starts a new line.
        }
        if self.line != 0 && line != self.line {
            // Keep the previous line by signaling the caller... we flush here via a sentinel
            // stored by splitting. Simpler: if the line changed, the previous text stays and
            // we let flush happen from the caller only when tags change. For a newline in
            // one text node, split below.
        }
        let mut first = true;
        for piece in raw.split('\n') {
            if !first {
                // newline: the accumulator is flushed by the caller after we return a flag.
                // Encode the break by inserting a marker the flush function splits on.
                self.text.push('\n');
            }
            first = false;
            let piece = piece.replace('\r', "");
            if piece.is_empty() {
                continue;
            }
            if self.line == 0 {
                self.line = line;
            }
            if self.separate_next
                && !self.text.is_empty()
                && !self.text.ends_with([' ', '\n'])
                && !piece.starts_with(|c: char| c.is_whitespace())
            {
                self.text.push(' ');
            }
            self.text.push_str(&piece);
            if offsets_ok {
                if self.byte_start.is_none() {
                    self.byte_start = Some(start as u64);
                }
                self.byte_end = Some(end as u64);
            }
        }
        self.separate_next = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn flush(
    acc: &mut LineAcc,
    doc: &mut Document,
    heading: &[String],
    in_cell: bool,
    table: u32,
    row: u32,
    col: u32,
    list_depth: u32,
    heading_level: Option<u8>,
    offsets_ok: bool,
) {
    let raw = std::mem::take(&mut acc.text);
    let line = acc.line;
    let byte_start = acc.byte_start.take();
    let byte_end = acc.byte_end.take();
    acc.line = 0;
    acc.separate_next = false;
    if raw.trim().is_empty() {
        return;
    }
    let mut line_no = line.max(1);
    for piece in raw.split('\n') {
        let text = normalize_text(&collapse_ws(piece));
        if text.is_empty() {
            line_no += 1;
            continue;
        }
        let kind = if in_cell && table > 0 {
            BlockKind::TableCell {
                table,
                row: row.max(1),
                col: col.max(1),
            }
        } else if let Some(level) = heading_level {
            BlockKind::Heading { level }
        } else if list_depth > 0 {
            BlockKind::ListItem
        } else {
            BlockKind::Paragraph
        };
        doc.blocks.push(Block {
            text,
            locator: Locator::Html {
                line_start: line_no,
                line_end: line_no,
                byte_start: if offsets_ok { byte_start } else { None },
                byte_end: if offsets_ok { byte_end } else { None },
                heading_path: heading.to_vec(),
                title: None,
            },
            kind,
            heading_path: heading.to_vec(),
            container: format!("html:{}", heading.join(" / ")),
        });
        line_no += 1;
    }
}

fn flush_heading(
    acc: &mut LineAcc,
    doc: &mut Document,
    heading: &mut Vec<String>,
    level: u8,
    offsets_ok: bool,
) {
    let raw = std::mem::take(&mut acc.text);
    let line = acc.line.max(1);
    let byte_start = acc.byte_start.take();
    let byte_end = acc.byte_end.take();
    acc.line = 0;
    acc.separate_next = false;
    let text = normalize_text(&collapse_ws(&raw));
    if text.is_empty() {
        return;
    }
    heading.truncate(level.saturating_sub(1) as usize);
    heading.push(text.clone());
    doc.blocks.push(Block {
        text,
        locator: Locator::Html {
            line_start: line,
            line_end: line,
            byte_start: if offsets_ok { byte_start } else { None },
            byte_end: if offsets_ok { byte_end } else { None },
            heading_path: heading.clone(),
            title: None,
        },
        kind: BlockKind::Heading { level },
        heading_path: heading.clone(),
        container: format!("html:{}", heading.join(" / ")),
    });
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    out
}

fn should_skip(
    name: &str,
    attrs: &std::collections::BTreeMap<
        html5gum::HtmlString,
        html5gum::Spanned<html5gum::HtmlString, usize>,
    >,
) -> bool {
    if is_skipped_element(name) {
        return true;
    }
    for (k, v) in attrs {
        let key = lossy(k).to_ascii_lowercase();
        let val = lossy(&v.value).to_ascii_lowercase();
        if key == "hidden" {
            return true;
        }
        if key == "aria-hidden" && (val == "true" || val.is_empty()) {
            return true;
        }
        if key == "style" && style_hides(&val) {
            return true;
        }
    }
    false
}

// These elements format inline text without creating a text boundary. Keep the
// existing separator fallback for other elements instead of inferring layout.
fn is_inline_text_element(name: &str) -> bool {
    matches!(
        name,
        "a" | "abbr"
            | "b"
            | "bdi"
            | "bdo"
            | "cite"
            | "code"
            | "data"
            | "del"
            | "dfn"
            | "em"
            | "i"
            | "ins"
            | "kbd"
            | "mark"
            | "s"
            | "samp"
            | "small"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "time"
            | "u"
            | "var"
            | "wbr"
    )
}

fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_skipped_element(name: &str) -> bool {
    matches!(name, "script" | "style" | "template" | "noscript")
}

fn style_hides(style: &str) -> bool {
    let compact = style.split_whitespace().collect::<String>();
    compact.contains("display:none") || compact.contains("visibility:hidden")
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn prepare(bytes: &[u8]) -> (Vec<u8>, bool, u32) {
    let (body, bom) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (&bytes[3..], true)
    } else {
        (bytes, false)
    };
    if std::str::from_utf8(body).is_ok() && !looks_declared_non_utf8(body) && !bom {
        return (body.to_vec(), true, 0);
    }
    if std::str::from_utf8(body).is_ok() && !looks_declared_non_utf8(body) && bom {
        return (body.to_vec(), false, 0);
    }
    let label = charset_label(body);
    let decoded = decode_with_label(body, label.as_deref());
    let _ = bom;
    (decoded.into_bytes(), false, 0)
}

fn looks_declared_non_utf8(bytes: &[u8]) -> bool {
    charset_label(bytes).is_some_and(|c| {
        let c = c.to_ascii_lowercase();
        c != "utf-8" && c != "utf8"
    })
}

fn charset_label(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(4096)];
    let lower = String::from_utf8_lossy(head).to_ascii_lowercase();
    let key = "charset=";
    let idx = lower.find(key)?;
    let rest = lower[idx + key.len()..].trim_start_matches(['"', '\'', ' ']);
    let end = rest.find(['"', '\'', ';', ' ', '>'])?;
    let label = rest[..end].trim().to_string();
    if label.is_empty() {
        None
    } else {
        Some(label)
    }
}

fn line_starts(bytes: &[u8]) -> Vec<usize> {
    let mut starts = vec![0];
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' && i + 1 < bytes.len() {
            starts.push(i + 1);
        }
    }
    starts
}

fn line_of(starts: &[usize], offset: usize) -> u32 {
    match starts.binary_search(&offset) {
        Ok(i) => i as u32 + 1,
        Err(i) => i.max(1) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(html: &str) -> Vec<String> {
        extract_html_bytes(html.as_bytes())
            .document
            .blocks
            .into_iter()
            .map(|b| b.text)
            .collect()
    }

    #[test]
    fn a_hidden_void_element_hides_only_itself() {
        let found = texts(
            r#"<p><img aria-hidden="true" src="icon.svg"> Visible after icon</p><p>Second <br hidden> line</p>"#,
        );
        let joined = found.join(" | ");
        assert!(joined.contains("Visible after icon"), "{joined}");
        assert!(joined.contains("Second"), "{joined}");
        assert!(joined.contains("line"), "{joined}");
    }

    #[test]
    fn nested_elements_do_not_end_a_hidden_subtree() {
        let found = texts(r#"<div hidden><div>inner</div>SECRET</div><p>shown</p>"#);
        let joined = found.join(" | ");
        assert!(!joined.contains("SECRET"), "{joined}");
        assert!(!joined.contains("inner"), "{joined}");
        assert!(joined.contains("shown"), "{joined}");
    }

    #[test]
    fn an_unclosed_element_inside_a_hidden_subtree_is_closed_with_it() {
        let found =
            texts(r#"<section style="display: none"><p>gone<li>also gone</section><p>kept</p>"#);
        let joined = found.join(" | ");
        assert!(!joined.contains("gone"), "{joined}");
        assert!(joined.contains("kept"), "{joined}");
    }
}
