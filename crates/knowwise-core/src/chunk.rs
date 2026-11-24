//! Pack blocks into retrieval chunks and remember which source lines they cover.

use crate::model::{Block, BlockKind, Locator, CHUNK_MAX_TOKENS, CHUNK_MIN_TOKENS};
use crate::normalize::token_count;

#[derive(Debug, Clone)]
pub struct ChunkDraft {
    pub ordinal: u32,
    pub text: String,
    pub text_line_start: u32,
    pub text_line_end: u32,
    pub block_start: u32,
    pub block_end: u32,
    pub title: String,
    pub locator: Locator,
}

#[derive(Debug, Clone)]
struct Piece {
    text: String,
    locator: Locator,
    heading_path: Vec<String>,
    kind: BlockKind,
    container: String,
    /// Index into the original block list after large-block splits.
    source_index: u32,
}

pub fn chunk_document(blocks: &[Block], doc_title: &str) -> (String, Vec<ChunkDraft>) {
    let pieces = split_large(blocks);
    let mut lines: Vec<String> = Vec::new();
    let mut line_of_piece: Vec<(u32, u32)> = Vec::new();
    for piece in &pieces {
        let start = lines.len() as u32 + 1;
        if piece.text.is_empty() {
            lines.push(String::new());
        } else {
            for line in piece.text.split('\n') {
                lines.push(line.to_string());
            }
        }
        let end = lines.len() as u32;
        line_of_piece.push((start, end.max(start)));
    }
    let extracted = lines.join("\n");

    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut tokens = 0u32;
    for (i, piece) in pieces.iter().enumerate() {
        let t = token_count(&piece.text).max(1);
        let same = current
            .last()
            .map(|j| pieces[*j].container == piece.container)
            .unwrap_or(false);
        if !current.is_empty()
            && (!same || tokens >= CHUNK_MIN_TOKENS || tokens + t > CHUNK_MAX_TOKENS)
        {
            groups.push(std::mem::take(&mut current));
            tokens = 0;
        }
        current.push(i);
        tokens += t;
    }
    if !current.is_empty() {
        groups.push(current);
    }

    let mut chunks = Vec::new();
    for (ordinal, group) in groups.into_iter().enumerate() {
        let start_piece = *group.first().unwrap();
        let end_piece = *group.last().unwrap();
        let text = group
            .iter()
            .map(|i| pieces[*i].text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let title = group
            .iter()
            .rev()
            .find_map(|i| heading_title(&pieces[*i]))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| doc_title.to_string());
        let locator = merge_range(&pieces[start_piece].locator, &pieces[end_piece].locator);
        chunks.push(ChunkDraft {
            ordinal: ordinal as u32,
            text,
            text_line_start: line_of_piece[start_piece].0,
            text_line_end: line_of_piece[end_piece].1,
            block_start: pieces[start_piece].source_index,
            block_end: pieces[end_piece].source_index,
            title,
            locator,
        });
    }
    (extracted, chunks)
}

fn heading_title(piece: &Piece) -> Option<String> {
    match &piece.kind {
        BlockKind::Heading { .. } if !piece.text.is_empty() => Some(piece.text.clone()),
        _ => piece.heading_path.last().cloned(),
    }
}

fn split_large(blocks: &[Block]) -> Vec<Piece> {
    let mut out = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
        if token_count(&block.text) <= CHUNK_MAX_TOKENS {
            out.push(piece_from(block, idx as u32));
            continue;
        }
        let mut buf = String::new();
        let mut buf_tokens = 0u32;
        let flush = |buf: &mut String, out: &mut Vec<Piece>| {
            if buf.is_empty() {
                return;
            }
            let mut cloned = block.clone();
            cloned.text = std::mem::take(buf);
            out.push(piece_from(&cloned, idx as u32));
        };
        for line in block.text.split('\n') {
            let line_tokens = token_count(line).max(1);
            if line_tokens > CHUNK_MAX_TOKENS {
                flush(&mut buf, &mut out);
                buf_tokens = 0;
                for word_chunk in split_words(line, CHUNK_MAX_TOKENS) {
                    let mut cloned = block.clone();
                    cloned.text = word_chunk;
                    out.push(piece_from(&cloned, idx as u32));
                }
                continue;
            }
            if buf_tokens + line_tokens > CHUNK_MAX_TOKENS && !buf.is_empty() {
                flush(&mut buf, &mut out);
                buf_tokens = 0;
            }
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(line);
            buf_tokens += line_tokens;
        }
        flush(&mut buf, &mut out);
    }
    out
}

fn split_words(line: &str, max_tokens: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut n = 0u32;
    for word in line.split_whitespace() {
        if n >= max_tokens && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            n = 0;
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
        n += 1;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn piece_from(block: &Block, source_index: u32) -> Piece {
    Piece {
        text: block.text.clone(),
        locator: block.locator.clone(),
        heading_path: block.heading_path.clone(),
        kind: block.kind.clone(),
        container: block.container.clone(),
        source_index,
    }
}

fn merge_range(start: &Locator, end: &Locator) -> Locator {
    use Locator::*;
    match (start, end) {
        (
            Text { line_start, .. },
            Text {
                line_end: end_line, ..
            },
        ) => Text {
            line_start: *line_start,
            line_end: *end_line,
        },
        (
            Markdown {
                line_start,
                heading_path,
                ..
            },
            Markdown {
                line_end: end_line, ..
            },
        ) => Markdown {
            line_start: *line_start,
            line_end: *end_line,
            heading_path: heading_path.clone(),
        },
        (
            Html {
                line_start,
                byte_start,
                heading_path,
                title,
                ..
            },
            Html {
                line_end: end_line,
                byte_end,
                ..
            },
        ) => Html {
            line_start: *line_start,
            line_end: *end_line,
            byte_start: *byte_start,
            byte_end: *byte_end,
            heading_path: heading_path.clone(),
            title: title.clone(),
        },
        (
            Pdf {
                page,
                page_label,
                line_start,
                ..
            },
            Pdf {
                page: end_page,
                line_end,
                ..
            },
        ) if page == end_page => Pdf {
            page: *page,
            page_label: page_label.clone(),
            line_start: *line_start,
            line_end: *line_end,
        },
        (
            Docx {
                paragraph_start,
                part,
                table,
                page_hint,
                ..
            },
            Docx {
                paragraph_end: end_p,
                ..
            },
        ) => Docx {
            paragraph_start: *paragraph_start,
            paragraph_end: *end_p,
            part: part.clone(),
            table: table.clone(),
            page_hint: page_hint.clone(),
        },
        (
            Pptx {
                slide,
                shape,
                paragraph_start,
                notes,
                ..
            },
            Pptx {
                paragraph_end: end_p,
                ..
            },
        ) => Pptx {
            slide: *slide,
            shape: *shape,
            paragraph_start: *paragraph_start,
            paragraph_end: *end_p,
            notes: *notes,
        },
        _ => start.clone(),
    }
}

/// Narrow a locator to a 1-based line window inside a contiguous chunk.
pub fn narrow_locator(
    locator: &Locator,
    chunk_line_start: u32,
    window_start: u32,
    window_end: u32,
) -> Locator {
    let offset = window_start.saturating_sub(chunk_line_start);
    let span = window_end.saturating_sub(window_start);
    let mut narrowed = locator.clone();
    let shift = |start: u32| start.saturating_add(offset);
    match &mut narrowed {
        Locator::Text {
            line_start,
            line_end,
        }
        | Locator::Markdown {
            line_start,
            line_end,
            ..
        }
        | Locator::Html {
            line_start,
            line_end,
            ..
        } => {
            let s = shift(*line_start);
            *line_start = s;
            *line_end = s.saturating_add(span);
        }
        Locator::Pdf {
            line_start,
            line_end,
            ..
        } => {
            let s = shift(*line_start);
            *line_start = s;
            *line_end = s.saturating_add(span);
        }
        Locator::Docx {
            paragraph_start,
            paragraph_end,
            ..
        } => {
            let s = shift(*paragraph_start);
            *paragraph_start = s;
            *paragraph_end = s.saturating_add(span);
        }
        Locator::Pptx {
            paragraph_start,
            paragraph_end,
            ..
        } => {
            let s = shift(*paragraph_start);
            *paragraph_start = s;
            *paragraph_end = s.saturating_add(span);
        }
        Locator::Pages { .. } | Locator::Key { .. } => {}
    }
    // Byte offsets on a narrowed HTML window are no longer the whole chunk.
    if let Locator::Html {
        byte_start,
        byte_end,
        line_start,
        line_end,
        ..
    } = &mut narrowed
    {
        if offset > 0 || *line_end < locator_line_end(locator) {
            let _ = (*line_start, *line_end);
            *byte_start = None;
            *byte_end = None;
        }
    }
    narrowed
}

fn locator_line_end(locator: &Locator) -> u32 {
    match locator {
        Locator::Text { line_end, .. }
        | Locator::Markdown { line_end, .. }
        | Locator::Html { line_end, .. }
        | Locator::Pdf { line_end, .. } => *line_end,
        Locator::Docx { paragraph_end, .. } => *paragraph_end,
        Locator::Pptx { paragraph_end, .. } => *paragraph_end,
        _ => 0,
    }
}

/// Best inclusive line window inside `lines` (chunk-local, 0-based indexes returned as 1-based).
pub fn best_line_window(
    lines: &[&str],
    term_hits: &[Vec<bool>],
    max_lines: usize,
) -> (usize, usize) {
    if lines.is_empty() {
        return (1, 1);
    }
    let width = max_lines.max(1).min(lines.len());
    let mut best_score = -1i32;
    let mut best = (0usize, width - 1);
    for start in 0..=lines.len() - width {
        let end = start + width - 1;
        let mut score = 0i32;
        for row in &term_hits[start..=end] {
            score += row.iter().filter(|h| **h).count() as i32;
        }
        // Prefer earlier windows on ties so output is deterministic.
        if score > best_score {
            best_score = score;
            best = (start, end);
        }
    }
    // Shrink trailing/leading lines that add nothing, but keep at least one line.
    let (mut s, mut e) = best;
    while s < e && term_hits[s].iter().all(|h| !h) {
        s += 1;
    }
    while e > s && term_hits[e].iter().all(|h| !h) {
        e -= 1;
    }
    (s + 1, e + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BlockKind, Locator};

    fn para(text: &str, line: u32, container: &str) -> Block {
        Block {
            text: text.into(),
            locator: Locator::Text {
                line_start: line,
                line_end: line,
            },
            heading_path: Vec::new(),
            kind: BlockKind::Paragraph,
            container: container.into(),
        }
    }

    #[test]
    fn merges_small_blocks_and_stops_at_container() {
        let blocks = vec![
            para("short", 1, "a"),
            para("also short", 2, "a"),
            para("other section", 3, "b"),
        ];
        let (_text, chunks) = chunk_document(&blocks, "title");
        assert!(chunks.len() >= 2);
        assert_eq!(chunks[0].text_line_start, 1);
        assert!(chunks[0].text.contains("short"));
        assert!(chunks.iter().any(|c| c.text.contains("other section")));
    }
}
