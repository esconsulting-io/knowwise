//! Pack blocks into retrieval chunks and remember which source lines they cover.

use serde::{Deserialize, Serialize};

use crate::model::{Block, BlockKind, Locator, CHUNK_MAX_TOKENS};
use crate::normalize::token_count;

/// Where a run of chunk lines came from. A chunk joins several blocks, and
/// the extractors skip blank lines and empty paragraphs, so chunk line `k` is
/// not source line `start + k`. Narrowing a hit maps through these spans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineSpan {
    /// First chunk-local line of this span, 0-based.
    pub first: u32,
    /// Number of chunk lines in this span (at least 1).
    pub lines: u32,
    pub locator: Locator,
}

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
    pub line_map: Vec<LineSpan>,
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
    chunk_document_with(blocks, doc_title, 0)
}

/// Like [`chunk_document`], and when `page_overlap_tokens` is greater than
/// zero, also indexes a stitch of the end of each PDF page with the start of
/// the next page. Existing per-page chunks are unchanged. `0` is the default.
pub fn chunk_document_with(
    blocks: &[Block],
    doc_title: &str,
    page_overlap_tokens: u32,
) -> (String, Vec<ChunkDraft>) {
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
        // Pack greedily up to CHUNK_MAX_TOKENS. A chunk never crosses a
        // container (page, slide, part, heading).
        if !current.is_empty() && (!same || tokens + t > CHUNK_MAX_TOKENS) {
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
        chunks.push(chunk_from_pieces(
            &pieces,
            &line_of_piece,
            &group,
            ordinal as u32,
            doc_title,
        ));
    }
    if page_overlap_tokens > 0 {
        let side = page_overlap_tokens.min(CHUNK_MAX_TOKENS / 2).max(1);
        let extra = page_boundary_chunks(&pieces, &line_of_piece, doc_title, side, chunks.len() as u32);
        chunks.extend(extra);
    }
    (extracted, chunks)
}

fn chunk_from_pieces(
    pieces: &[Piece],
    line_of_piece: &[(u32, u32)],
    group: &[usize],
    ordinal: u32,
    doc_title: &str,
) -> ChunkDraft {
    let start_piece = *group.first().expect("chunk group is not empty");
    let end_piece = *group.last().expect("chunk group is not empty");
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
    let first_line = line_of_piece[start_piece].0;
    let line_map = group
        .iter()
        .map(|i| LineSpan {
            first: line_of_piece[*i].0 - first_line,
            lines: line_of_piece[*i].1 - line_of_piece[*i].0 + 1,
            locator: pieces[*i].locator.clone(),
        })
        .collect();
    ChunkDraft {
        ordinal,
        text,
        text_line_start: line_of_piece[start_piece].0,
        text_line_end: line_of_piece[end_piece].1,
        block_start: pieces[start_piece].source_index,
        block_end: pieces[end_piece].source_index,
        title,
        locator,
        line_map,
    }
}

fn pdf_page(container: &str) -> Option<u32> {
    container.strip_prefix("page:")?.parse().ok()
}

/// Tail of page N and head of page N+1, each up to `side` tokens.
fn page_boundary_chunks(
    pieces: &[Piece],
    line_of_piece: &[(u32, u32)],
    doc_title: &str,
    side: u32,
    start_ord: u32,
) -> Vec<ChunkDraft> {
    let mut pages: Vec<(u32, Vec<usize>)> = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let Some(page) = pdf_page(&piece.container) else {
            continue;
        };
        if pages.last().is_some_and(|(prev, _)| *prev == page) {
            pages.last_mut().expect("page just pushed").1.push(i);
        } else {
            pages.push((page, vec![i]));
        }
    }
    let mut out = Vec::new();
    for pair in pages.windows(2) {
        let (left_page, left) = &pair[0];
        let (right_page, right) = &pair[1];
        if *right_page != left_page.saturating_add(1) {
            continue;
        }
        let tail = take_edge(pieces, left, side, true);
        let head = take_edge(pieces, right, side, false);
        if tail.is_empty() || head.is_empty() {
            continue;
        }
        let mut group = tail;
        group.extend(head);
        out.push(chunk_from_pieces(
            pieces,
            line_of_piece,
            &group,
            start_ord + out.len() as u32,
            doc_title,
        ));
    }
    out
}

fn consider_edge(pieces: &[Piece], i: usize, chosen: &mut Vec<usize>, tokens: &mut u32, budget: u32) -> bool {
    let t = token_count(&pieces[i].text).max(1);
    if (!chosen.is_empty() && *tokens + t > budget) || (chosen.is_empty() && t > budget) {
        return false;
    }
    chosen.push(i);
    *tokens += t;
    *tokens < budget
}

fn take_edge(pieces: &[Piece], idxs: &[usize], budget: u32, from_end: bool) -> Vec<usize> {
    let mut chosen = Vec::new();
    let mut tokens = 0u32;
    if from_end {
        for &i in idxs.iter().rev() {
            if !consider_edge(pieces, i, &mut chosen, &mut tokens, budget) {
                break;
            }
        }
        chosen.reverse();
    } else {
        for &i in idxs {
            if !consider_edge(pieces, i, &mut chosen, &mut tokens, budget) {
                break;
            }
        }
    }
    chosen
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
        // Block-local line offsets of the buffered lines.
        let mut buf_first = 0u32;
        let mut buf_last = 0u32;
        let flush = |buf: &mut String, first: u32, last: u32, out: &mut Vec<Piece>| {
            if buf.is_empty() {
                return;
            }
            let mut cloned = block.clone();
            cloned.text = std::mem::take(buf);
            cloned.locator = sub_locator(&block.locator, first, last);
            out.push(piece_from(&cloned, idx as u32));
        };
        for (offset, line) in block.text.split('\n').enumerate() {
            let offset = offset as u32;
            let line_tokens = token_count(line).max(1);
            if line_tokens > CHUNK_MAX_TOKENS {
                flush(&mut buf, buf_first, buf_last, &mut out);
                buf_tokens = 0;
                for word_chunk in split_words(line, CHUNK_MAX_TOKENS) {
                    let mut cloned = block.clone();
                    cloned.text = word_chunk;
                    cloned.locator = sub_locator(&block.locator, offset, offset);
                    out.push(piece_from(&cloned, idx as u32));
                }
                continue;
            }
            if buf_tokens + line_tokens > CHUNK_MAX_TOKENS && !buf.is_empty() {
                flush(&mut buf, buf_first, buf_last, &mut out);
                buf_tokens = 0;
            }
            if buf.is_empty() {
                buf_first = offset;
            } else {
                buf.push('\n');
            }
            buf.push_str(line);
            buf_last = offset;
            buf_tokens += line_tokens;
        }
        flush(&mut buf, buf_first, buf_last, &mut out);
    }
    out
}

/// Split one over-long line into pieces of at most `max_tokens` tokens,
/// counting tokens the way the tokenizer does (UAX #29 words with a letter or
/// digit). Cuts fall on word boundaries and keep the original text, so a
/// CJK line or a long `a,b,c,...` run is split too.
fn split_words(line: &str, max_tokens: u32) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut n = 0u32;
    for (offset, segment) in line.split_word_bound_indices() {
        if !segment.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        if n >= max_tokens {
            let piece = line[start..offset].trim();
            if !piece.is_empty() {
                out.push(piece.to_string());
            }
            start = offset;
            n = 0;
        }
        n += 1;
    }
    let rest = line[start..].trim();
    if !rest.is_empty() {
        out.push(rest.to_string());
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

/// The part of a block's locator covering block-local lines `first..=last`
/// (0-based). Line-addressed locators (text, Markdown, HTML, PDF) are shifted
/// and clamped to the block. A DOCX or PPTX paragraph is atomic, so a line
/// inside it keeps the paragraph's locator.
pub fn sub_locator(locator: &Locator, first: u32, last: u32) -> Locator {
    let mut out = locator.clone();
    let narrowed = match &mut out {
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
        }
        | Locator::Pdf {
            line_start,
            line_end,
            ..
        } => {
            let block_end = (*line_end).max(*line_start);
            let s = line_start.saturating_add(first).min(block_end);
            let e = line_start.saturating_add(last).clamp(s, block_end);
            let narrowed = s != *line_start || e != block_end;
            *line_start = s;
            *line_end = e;
            narrowed
        }
        _ => false,
    };
    // Byte offsets describe the whole block, not a narrowed part of it.
    if narrowed {
        if let Locator::Html {
            byte_start,
            byte_end,
            ..
        } = &mut out
        {
            *byte_start = None;
            *byte_end = None;
        }
    }
    out
}

/// Narrow a chunk's locator to the chunk-local window `window_start..=window_end`
/// (1-based), mapping through the chunk's line spans. Without spans the
/// chunk locator is returned unchanged.
pub fn narrow_locator(
    locator: &Locator,
    line_map: &[LineSpan],
    window_start: u32,
    window_end: u32,
) -> Locator {
    let find = |line: u32| -> Option<(&LineSpan, u32)> {
        let line0 = line.saturating_sub(1);
        line_map
            .iter()
            .rev()
            .find(|span| span.first <= line0)
            .map(|span| (span, (line0 - span.first).min(span.lines.saturating_sub(1))))
    };
    let (Some((start_span, start_off)), Some((end_span, end_off))) =
        (find(window_start), find(window_end.max(window_start)))
    else {
        return locator.clone();
    };
    if std::ptr::eq(start_span, end_span) {
        return sub_locator(&start_span.locator, start_off, end_off);
    }
    let first = sub_locator(&start_span.locator, start_off, u32::MAX);
    let last = sub_locator(&end_span.locator, 0, end_off);
    // Byte offsets survive the merge only from whole blocks at either end.
    let mut merged = merge_range(&first, &last);
    if let Locator::Html {
        byte_start,
        byte_end,
        ..
    } = &mut merged
    {
        if byte_start.is_none() || byte_end.is_none() {
            *byte_start = None;
            *byte_end = None;
        }
    }
    merged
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
    fn long_lines_split_on_word_boundaries_by_token_count() {
        let cjk = "\u{6f22}".repeat(1200);
        let pieces = split_words(&cjk, 512);
        assert!(pieces.len() >= 3, "{}", pieces.len());
        assert!(pieces.iter().all(|p| token_count(p) <= 512));
        let csv = (0..1100)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let pieces = split_words(&csv, 512);
        assert_eq!(pieces.len(), 3);
        assert!(pieces.iter().all(|p| token_count(p) <= 512));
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

    fn pdf_line(text: &str, page: u32, line: u32) -> Block {
        Block {
            text: text.into(),
            locator: Locator::Pdf {
                page,
                page_label: None,
                line_start: line,
                line_end: line,
            },
            heading_path: Vec::new(),
            kind: BlockKind::Paragraph,
            container: format!("page:{page}"),
        }
    }

    #[test]
    fn page_overlap_adds_a_boundary_chunk_without_dropping_pages() {
        let blocks = vec![
            pdf_line("alpha beta", 1, 1),
            pdf_line("gamma delta", 1, 2),
            pdf_line("epsilon zeta", 2, 1),
            pdf_line("eta theta", 2, 2),
        ];
        let (_text, plain) = chunk_document(&blocks, "title");
        let (_text, overlapped) = chunk_document_with(&blocks, "title", 2);
        assert_eq!(plain.len() + 1, overlapped.len());
        let stitch = overlapped.last().expect("boundary chunk");
        assert!(stitch.text.contains("gamma delta"), "{}", stitch.text);
        assert!(stitch.text.contains("epsilon zeta"), "{}", stitch.text);
        assert!(!stitch.text.contains("alpha beta"), "{}", stitch.text);
        assert!(!stitch.text.contains("eta theta"), "{}", stitch.text);
    }
}
