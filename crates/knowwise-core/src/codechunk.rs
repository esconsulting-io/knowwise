//! Symbol chunks for code-class files. Prose keeps the line packer.

use std::path::Path;

use crate::chunk::{chunk_document, ChunkDraft, LineSpan};
use crate::model::{Block, Document, Locator, CHUNK_MAX_TOKENS};
use crate::normalize::token_count;
use crate::route::{language_hint, DocClass};
use crate::symbols::{self, Symbol};

pub fn class_of(rel_path: &str, doc_type: crate::DocType) -> DocClass {
    match doc_type {
        crate::DocType::Markdown
        | crate::DocType::Html
        | crate::DocType::Pdf
        | crate::DocType::Docx
        | crate::DocType::Pptx
        | crate::DocType::Pages
        | crate::DocType::Key => DocClass::Prose,
        crate::DocType::Text | crate::DocType::Csv | crate::DocType::Tsv => {
            if crate::route::is_prose_path(Path::new(rel_path)) {
                DocClass::Prose
            } else {
                DocClass::Code
            }
        }
    }
}

/// The chunks written to the index and the chunks `cat` re-reads. Both call
/// this so a hit ordinal still points at the same span.
pub fn index_chunks(
    rel_path: &str,
    document: &Document,
) -> (DocClass, Option<String>, Vec<ChunkDraft>) {
    let class = class_of(rel_path, document.doc_type);
    if class == DocClass::Prose {
        let (_, mut chunks) = chunk_document(&document.blocks, &document.title);
        for chunk in &mut chunks {
            chunk.doc_class = "prose".into();
        }
        return (class, None, chunks);
    }
    let lang = language_hint(Path::new(rel_path)).map(str::to_string);
    let lines = lines_from_blocks(&document.blocks);
    let source = lines.join("\n");
    let symbols = symbols::scan(&source, lang.as_deref());
    if symbols.is_empty() {
        let (_, mut chunks) = chunk_document(&document.blocks, &document.title);
        for chunk in &mut chunks {
            chunk.doc_class = "code".into();
            chunk.language = lang.clone().unwrap_or_default();
        }
        return (class, lang, chunks);
    }
    let chunks = symbol_chunks(
        &lines,
        &symbols,
        lang.as_deref().unwrap_or(""),
        &document.title,
    );
    (class, lang, chunks)
}

fn lines_from_blocks(blocks: &[Block]) -> Vec<String> {
    let mut max_line = 0u32;
    for block in blocks {
        if let Some((_, end)) = line_bounds(&block.locator) {
            max_line = max_line.max(end);
        }
    }
    let mut lines = vec![String::new(); max_line as usize];
    for block in blocks {
        let Some((start, end)) = line_bounds(&block.locator) else {
            continue;
        };
        if start == 0 {
            continue;
        }
        let parts: Vec<&str> = block.text.split('\n').collect();
        for (offset, part) in parts.iter().enumerate() {
            let line_no = start as usize + offset;
            if line_no == 0 || line_no > lines.len() || line_no > end as usize {
                break;
            }
            if lines[line_no - 1].is_empty() {
                lines[line_no - 1] = (*part).to_string();
            }
        }
    }
    lines
}

fn line_bounds(locator: &Locator) -> Option<(u32, u32)> {
    match locator {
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
        | Locator::Code {
            line_start,
            line_end,
            ..
        } => Some((*line_start, *line_end)),
        _ => None,
    }
}

#[derive(Clone)]
struct Piece {
    text: String,
    line_start: u32,
    line_end: u32,
    symbol_path: String,
    // Original declaration start, unchanged when this definition is split.
    definition_start: u32,
    kind: String,
    signature: String,
    parent: String,
    name: String,
}

fn symbol_chunks(
    lines: &[String],
    symbols: &[Symbol],
    language: &str,
    title: &str,
) -> Vec<ChunkDraft> {
    let mut pieces = Vec::new();
    for sym in symbols {
        let start = sym.line_start.max(1);
        let end = sym.line_end.max(start);
        let body = if (start as usize) <= lines.len() {
            lines[(start as usize - 1)..(end as usize).min(lines.len())].join("\n")
        } else {
            String::new()
        };
        let text = if sym.doc.is_empty() {
            body
        } else {
            format!("{}\n{body}", sym.doc)
        };
        push_split(
            &mut pieces,
            &Piece {
                text,
                line_start: start,
                line_end: end,
                symbol_path: sym.path.clone(),
                definition_start: sym.line_start,
                kind: sym.kind.clone(),
                signature: sym.signature.clone(),
                parent: sym.parent.clone().unwrap_or_default(),
                name: sym.name.clone(),
            },
        );
    }
    merge_tiny(&mut pieces);
    pieces
        .into_iter()
        .enumerate()
        .map(|(ordinal, piece)| ChunkDraft {
            ordinal: ordinal as u32,
            text: piece.text,
            text_line_start: piece.line_start,
            text_line_end: piece.line_end,
            block_start: 0,
            block_end: 0,
            title: if piece.name.is_empty() {
                title.to_string()
            } else {
                piece.name
            },
            locator: Locator::Code {
                line_start: piece.line_start,
                line_end: piece.line_end,
                symbol_path: piece.symbol_path.clone(),
                kind_name: piece.kind.clone(),
                language: language.to_string(),
            },
            line_map: vec![LineSpan {
                first: 0,
                lines: piece
                    .line_end
                    .saturating_sub(piece.line_start)
                    .saturating_add(1),
                locator: Locator::Code {
                    line_start: piece.line_start,
                    line_end: piece.line_end,
                    symbol_path: piece.symbol_path.clone(),
                    kind_name: piece.kind.clone(),
                    language: language.to_string(),
                },
            }],
            doc_class: "code".into(),
            symbol_path: piece.symbol_path,
            kind: piece.kind,
            language: language.to_string(),
            signature: piece.signature,
            parent: piece.parent,
        })
        .collect()
}

fn push_split(out: &mut Vec<Piece>, template: &Piece) {
    if token_count(&template.text) <= CHUNK_MAX_TOKENS {
        out.push(template.clone());
        return;
    }
    let mut buf = String::new();
    let mut buf_start = template.line_start;
    let mut line_no = template.line_start;
    for line in template.text.split('\n') {
        let next = if buf.is_empty() {
            line.to_string()
        } else {
            format!("{buf}\n{line}")
        };
        if !buf.is_empty() && token_count(&next) > CHUNK_MAX_TOKENS {
            out.push(template.with_text(buf, buf_start, line_no.saturating_sub(1).max(buf_start)));
            buf = line.to_string();
            buf_start = line_no;
        } else {
            buf = next;
        }
        line_no += 1;
        if line_no > template.line_end.saturating_add(8) {
            break;
        }
    }
    if !buf.is_empty() {
        out.push(template.with_text(buf, buf_start, template.line_end));
    }
}

impl Piece {
    fn with_text(&self, text: String, start: u32, end: u32) -> Self {
        Self {
            text,
            line_start: start,
            line_end: end.max(start),
            ..self.clone()
        }
    }
}

fn merge_tiny(pieces: &mut Vec<Piece>) {
    if pieces.len() < 2 {
        return;
    }
    let mut merged = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        let mut cur = pieces[i].clone();
        while i + 1 < pieces.len()
            && cur.definition_start == pieces[i + 1].definition_start
            && cur.symbol_path == pieces[i + 1].symbol_path
            && cur.kind == pieces[i + 1].kind
            && token_count(&cur.text) < 8
            && token_count(&pieces[i + 1].text) < 8
            && token_count(&cur.text) + token_count(&pieces[i + 1].text) <= CHUNK_MAX_TOKENS
        {
            let next = &pieces[i + 1];
            cur.text = format!("{}\n{}", cur.text, next.text);
            cur.line_end = next.line_end;
            i += 1;
        }
        merged.push(cur);
        i += 1;
    }
    *pieces = merged;
}
