//! DOCX and PPTX. XML is read with quick-xml and external entities are never resolved.

use std::io::{Read, Seek};
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;
use zip::ZipArchive;

use crate::model::{Block, BlockKind, DocType, Document, Locator, PageHint, ReasonCode, TablePos};
use crate::normalize::normalize_text;
use crate::options::ExtractOptions;

use super::Extraction;

const MAX_ENTRIES: usize = 10_000;
const MAX_ENTRY: u64 = 64 * 1024 * 1024;
const MAX_RATIO: u64 = 100;
const MAX_DEPTH: u32 = 80;

pub fn extract_docx(path: &Path, opts: &ExtractOptions) -> Extraction {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Extraction::skipped(
                DocType::Docx,
                ReasonCode::PermissionDenied,
                err.to_string(),
            );
        }
        Err(err) => {
            return Extraction::skipped(DocType::Docx, ReasonCode::IoError, err.to_string())
        }
    };
    let mut archive = match ZipArchive::new(file) {
        Ok(a) => a,
        Err(err) => {
            return Extraction::skipped(DocType::Docx, ReasonCode::Corrupt, err.to_string())
        }
    };
    if let Some(err) = check_archive(&mut archive, opts, DocType::Docx) {
        return err;
    }
    let names = names_of(&mut archive);
    let mut doc = Document::new(DocType::Docx);
    if let Some(bytes) = read_named(&mut archive, "docProps/core.xml", opts) {
        doc.title = core_title(&bytes);
    }
    let Some(body) = read_named(&mut archive, "word/document.xml", opts) else {
        return Extraction::skipped(
            DocType::Docx,
            ReasonCode::Corrupt,
            "missing word/document.xml",
        );
    };
    let mut saw_break = false;
    parse_word_part(&body, "body", opts, &mut doc, &mut saw_break);
    for name in names
        .iter()
        .filter(|n| n.starts_with("word/header") && n.ends_with(".xml"))
    {
        if let Some(bytes) = read_named(&mut archive, name, opts) {
            parse_word_part(&bytes, "header", opts, &mut doc, &mut saw_break);
        }
    }
    for name in names
        .iter()
        .filter(|n| n.starts_with("word/footer") && n.ends_with(".xml"))
    {
        if let Some(bytes) = read_named(&mut archive, name, opts) {
            parse_word_part(&bytes, "footer", opts, &mut doc, &mut saw_break);
        }
    }
    if let Some(bytes) = read_named(&mut archive, "word/footnotes.xml", opts) {
        parse_word_part(&bytes, "footnotes", opts, &mut doc, &mut saw_break);
    }
    if opts.include_comments {
        if let Some(bytes) = read_named(&mut archive, "word/comments.xml", opts) {
            parse_word_part(&bytes, "comment", opts, &mut doc, &mut saw_break);
        }
    }
    if saw_break {
        for block in &mut doc.blocks {
            if let Locator::Docx {
                paragraph_start,
                paragraph_end,
                part,
                table,
                ..
            } = &block.locator
            {
                let page = block
                    .container
                    .rsplit(':')
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                block.locator = Locator::Docx {
                    paragraph_start: *paragraph_start,
                    paragraph_end: *paragraph_end,
                    part: part.clone(),
                    table: table.clone(),
                    page_hint: Some(PageHint {
                        page,
                        approximate: true,
                    }),
                };
            }
        }
    }
    if doc.title.is_empty() {
        if let Some(first) = doc.blocks.first() {
            if matches!(first.kind, BlockKind::Heading { .. }) {
                doc.title = first.text.clone();
            }
        }
    }
    Extraction::ok(doc)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WordText {
    None,
    /// `w:t`: visible run text.
    Run,
    /// `w:delText`: tracked deletion, indexed with `--include deletions`.
    Deleted,
    /// `w:instrText`: field code (`HYPERLINK ...`, `PAGE`), never indexed.
    Instr,
}

/// Parser state for one Word part (body, header, footer, footnotes, comments).
struct WordState<'a> {
    part: &'a str,
    opts: &'a ExtractOptions,
    page: u32,
    para_index: u32,
    in_para: bool,
    para_text: String,
    para_page: u32,
    para_heading: Option<u8>,
    saw_text: bool,
    bump_after: bool,
    broke_before_text: bool,
    del_depth: u32,
    text: WordText,
    /// Open tables, outermost first: (row, col). Nested tables keep the
    /// outer position so a nested row does not bump the outer counter.
    tables: Vec<(u32, u32)>,
    table_index: u32,
    cell_depth: u32,
    heading_seq: u32,
    heading_path: Vec<String>,
}

impl<'a> WordState<'a> {
    fn new(part: &'a str, opts: &'a ExtractOptions) -> Self {
        Self {
            part,
            opts,
            page: 1,
            para_index: 0,
            in_para: false,
            para_text: String::new(),
            para_page: 1,
            para_heading: None,
            saw_text: false,
            bump_after: false,
            broke_before_text: false,
            del_depth: 0,
            text: WordText::None,
            tables: Vec::new(),
            table_index: 0,
            cell_depth: 0,
            heading_seq: 0,
            heading_path: Vec::new(),
        }
    }

    fn accepts_text(&self) -> bool {
        self.in_para
            && match self.text {
                WordText::Run => self.del_depth == 0 || self.opts.include_deletions,
                WordText::Deleted => self.opts.include_deletions,
                WordText::None | WordText::Instr => false,
            }
    }

    fn push_text(&mut self, text: &str) {
        if !self.accepts_text() {
            return;
        }
        // Whitespace-only runs are kept: Word often stores the space between
        // two words as its own run.
        if !text.trim().is_empty() {
            self.saw_text = true;
        }
        self.para_text.push_str(text);
    }

    fn start(&mut self, name: &str, attrs: &[(String, String)], saw_break: &mut bool) {
        match name {
            "p" => {
                self.in_para = true;
                self.para_index += 1;
                self.para_text.clear();
                self.saw_text = false;
                self.para_page = self.page;
                self.para_heading = None;
                self.broke_before_text = false;
            }
            "t" => self.text = WordText::Run,
            "delText" => self.text = WordText::Deleted,
            "instrText" => self.text = WordText::Instr,
            "del" => self.del_depth += 1,
            "pStyle" if self.in_para => {
                if let Some(level) = attr(attrs, "val").and_then(heading_level_of_style) {
                    self.para_heading = Some(level);
                }
            }
            "outlineLvl" if self.in_para => {
                if let Some(level) = attr(attrs, "val").and_then(|v| v.parse::<u8>().ok()) {
                    // 0-8 are outline levels; 9 is body text.
                    if level < 9 {
                        self.para_heading = Some(level + 1);
                    }
                }
            }
            "tbl" => {
                if self.tables.is_empty() {
                    self.table_index += 1;
                    self.tables.push((0, 0));
                } else {
                    let outer = *self.tables.last().unwrap();
                    self.tables.push(outer);
                }
            }
            "tr" => {
                if self.tables.len() == 1 {
                    if let Some(top) = self.tables.last_mut() {
                        top.0 += 1;
                        top.1 = 0;
                    }
                }
            }
            "tc" => {
                if self.tables.len() == 1 {
                    if let Some(top) = self.tables.last_mut() {
                        top.1 += 1;
                    }
                }
                if !self.tables.is_empty() {
                    self.cell_depth += 1;
                }
            }
            "tab" | "br" | "cr" if self.in_para => {
                if name == "br" && attr(attrs, "type") == Some("page") {
                    self.page_break(saw_break);
                } else if self.text != WordText::Instr {
                    self.para_text.push(' ');
                }
            }
            "lastRenderedPageBreak" => self.page_break(saw_break),
            _ => {}
        }
    }

    fn page_break(&mut self, saw_break: &mut bool) {
        *saw_break = true;
        if self.saw_text {
            self.bump_after = true;
        } else if !self.broke_before_text {
            self.page += 1;
            self.para_page = self.page;
            self.broke_before_text = true;
        }
    }

    fn end(&mut self, name: &str, doc: &mut Document) {
        match name {
            "p" if self.in_para => self.finish_paragraph(doc),
            "t" | "delText" | "instrText" => self.text = WordText::None,
            "del" => self.del_depth = self.del_depth.saturating_sub(1),
            "tbl" => {
                self.tables.pop();
            }
            "tc" => self.cell_depth = self.cell_depth.saturating_sub(1),
            _ => {}
        }
    }

    fn finish_paragraph(&mut self, doc: &mut Document) {
        let text = normalize_text(self.para_text.trim());
        if !text.is_empty() {
            let table = match self.tables.first() {
                Some(&(row, col)) if self.cell_depth > 0 && self.table_index > 0 => {
                    Some(TablePos {
                        index: self.table_index,
                        row: row.max(1),
                        col: col.max(1),
                    })
                }
                _ => None,
            };
            let use_part = if table.is_some() { "table" } else { self.part };
            let heading = self
                .para_heading
                .filter(|_| table.is_none() && self.part == "body");
            let kind = if let Some(level) = heading {
                self.heading_seq += 1;
                self.heading_path
                    .truncate(usize::from(level.saturating_sub(1)));
                self.heading_path.push(text.clone());
                BlockKind::Heading { level }
            } else {
                BlockKind::Paragraph
            };
            let heading_path = if self.part == "body" {
                self.heading_path.clone()
            } else {
                Vec::new()
            };
            doc.blocks.push(Block {
                text,
                locator: Locator::Docx {
                    paragraph_start: self.para_index,
                    paragraph_end: self.para_index,
                    part: Some(use_part.to_string()),
                    page_hint: None,
                    table,
                },
                kind,
                heading_path,
                // The page stays the last segment: page hints parse it back.
                container: format!("{use_part}:{}:{}", self.heading_seq, self.para_page),
            });
        }
        self.in_para = false;
        self.para_text.clear();
        self.saw_text = false;
        if self.bump_after {
            self.page += 1;
            self.bump_after = false;
        }
    }
}

/// `Heading1`..`Heading9`, `heading 2`, and `Title` style ids.
fn heading_level_of_style(style: &str) -> Option<u8> {
    let compact: String = style
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if compact == "title" {
        return Some(1);
    }
    let digits = compact.strip_prefix("heading")?;
    match digits.parse::<u8>() {
        Ok(n @ 1..=9) => Some(n),
        _ => None,
    }
}

/// The text of `&amp;`, `&#8217;` and the other predefined or character
/// references, which quick-xml delivers as separate events.
fn resolve_ref(reference: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        return Some(ch.to_string());
    }
    let name = reference.xml10_content();
    quick_xml::escape::resolve_predefined_entity(&name).map(str::to_string)
}

fn parse_word_part(
    bytes: &[u8],
    part: &str,
    opts: &ExtractOptions,
    doc: &mut Document,
    saw_break: &mut bool,
) {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut depth = 0u32;
    let mut state = WordState::new(part, opts);
    loop {
        if depth > MAX_DEPTH {
            doc.best_effort = true;
            break;
        }
        let event = match reader.read_event_into(&mut buf) {
            Ok(ev) => ev,
            Err(_) => {
                doc.best_effort = true;
                break;
            }
        };
        match event {
            Event::Start(e) => {
                depth += 1;
                let name = local_name(e.local_name().as_ref());
                state.start(&name, &attr_map(&e), saw_break);
            }
            Event::Empty(e) => {
                let name = local_name(e.local_name().as_ref());
                state.start(&name, &attr_map(&e), saw_break);
                // An empty element opens and closes at once.
                if matches!(name.as_str(), "t" | "delText" | "instrText" | "p") {
                    state.end(&name, doc);
                }
            }
            Event::Text(e) => state.push_text(&e.xml10_content()),
            Event::GeneralRef(r) => {
                if let Some(text) = resolve_ref(&r) {
                    state.push_text(&text);
                }
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                let name = local_name(e.local_name().as_ref());
                state.end(&name, doc);
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
}

pub fn extract_pptx(path: &Path, opts: &ExtractOptions) -> Extraction {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Extraction::skipped(
                DocType::Pptx,
                ReasonCode::PermissionDenied,
                err.to_string(),
            );
        }
        Err(err) => {
            return Extraction::skipped(DocType::Pptx, ReasonCode::IoError, err.to_string())
        }
    };
    let mut archive = match ZipArchive::new(file) {
        Ok(a) => a,
        Err(err) => {
            return Extraction::skipped(DocType::Pptx, ReasonCode::Corrupt, err.to_string())
        }
    };
    if let Some(err) = check_archive(&mut archive, opts, DocType::Pptx) {
        return err;
    }
    let Some(pres) = read_named(&mut archive, "ppt/presentation.xml", opts) else {
        return Extraction::skipped(
            DocType::Pptx,
            ReasonCode::Corrupt,
            "missing presentation.xml",
        );
    };
    let rels =
        read_named(&mut archive, "ppt/_rels/presentation.xml.rels", opts).unwrap_or_default();
    let order = slide_order(&pres, &rels);
    let mut doc = Document::new(DocType::Pptx);
    if let Some(bytes) = read_named(&mut archive, "docProps/core.xml", opts) {
        doc.title = core_title(&bytes);
    }
    for (idx, target) in order.iter().enumerate() {
        let slide_no = (idx + 1) as u32;
        let path = if target.starts_with('/') {
            target.trim_start_matches('/').to_string()
        } else if target.starts_with("ppt/") {
            target.clone()
        } else {
            format!("ppt/{target}")
        };
        let Some(xml) = read_named(&mut archive, &path, opts) else {
            doc.best_effort = true;
            continue;
        };
        let (mut shapes, truncated) = parse_slide_shapes(&xml);
        doc.best_effort |= truncated;
        shapes.sort_by(|a, b| a.rank.cmp(&b.rank).then(a.y.cmp(&b.y)).then(a.x.cmp(&b.x)));
        let slide_title = shapes
            .iter()
            .find(|s| s.rank == 0)
            .and_then(|s| s.paras.first())
            .cloned()
            .unwrap_or_default();
        if doc.title.is_empty() && !slide_title.is_empty() {
            doc.title = slide_title.clone();
        }
        let mut para = 0u32;
        let mut shape_i = 0u32;
        for shape in &shapes {
            shape_i += 1;
            for text in &shape.paras {
                let text = normalize_text(text.trim());
                if text.is_empty() {
                    continue;
                }
                para += 1;
                doc.blocks.push(Block {
                    text,
                    locator: Locator::Pptx {
                        slide: slide_no,
                        shape: Some(shape_i),
                        paragraph_start: para,
                        paragraph_end: para,
                        notes: false,
                    },
                    kind: if shape.rank == 0 && para == 1 {
                        BlockKind::Heading { level: 1 }
                    } else {
                        BlockKind::Paragraph
                    },
                    heading_path: if slide_title.is_empty() {
                        Vec::new()
                    } else {
                        vec![slide_title.clone()]
                    },
                    container: format!("slide:{slide_no}"),
                });
            }
        }
        let rel_path = notes_rel_path(&path);
        if let Some(rel_bytes) = read_named(&mut archive, &rel_path, opts) {
            if let Some(notes_target) = notes_target(&rel_bytes) {
                let notes_path = join_rel(&path, &notes_target);
                if let Some(notes_xml) = read_named(&mut archive, &notes_path, opts) {
                    let (notes_shapes, truncated) = parse_slide_shapes(&notes_xml);
                    doc.best_effort |= truncated;
                    let mut npara = 0u32;
                    for shape in &notes_shapes {
                        for text in &shape.paras {
                            let text = normalize_text(text.trim());
                            if text.is_empty() {
                                continue;
                            }
                            npara += 1;
                            doc.blocks.push(Block {
                                text,
                                locator: Locator::Pptx {
                                    slide: slide_no,
                                    shape: None,
                                    paragraph_start: npara,
                                    paragraph_end: npara,
                                    notes: true,
                                },
                                kind: BlockKind::Note,
                                heading_path: if slide_title.is_empty() {
                                    Vec::new()
                                } else {
                                    vec![slide_title.clone()]
                                },
                                container: format!("slide:{slide_no}:notes"),
                            });
                        }
                    }
                }
            }
        }
    }
    if doc.blocks.is_empty() {
        doc.best_effort = true;
    }
    Extraction::ok(doc)
}

struct ShapeAcc {
    rank: u8,
    x: i64,
    y: i64,
    paras: Vec<String>,
    current: String,
    in_para: bool,
    /// Inside `a:t`, the only element whose text is slide text.
    in_text: bool,
    placed: bool,
}

/// Shapes with text, and whether parsing stopped early (depth limit or a
/// malformed part), which makes the document best effort.
fn parse_slide_shapes(xml: &[u8]) -> (Vec<ShapeAcc>, bool) {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut stack: Vec<ShapeAcc> = Vec::new();
    let mut done: Vec<ShapeAcc> = Vec::new();
    let mut depth = 0u32;
    let mut truncated = false;
    loop {
        if depth > MAX_DEPTH {
            truncated = true;
            break;
        }
        let event = match reader.read_event_into(&mut buf) {
            Ok(ev) => ev,
            Err(_) => {
                truncated = true;
                break;
            }
        };
        match event {
            Event::Start(e) => {
                depth += 1;
                let name = local_name(e.local_name().as_ref());
                let attrs = attr_map(&e);
                on_shape_start(&name, &attrs, &mut stack);
            }
            Event::Empty(e) => {
                let name = local_name(e.local_name().as_ref());
                let attrs = attr_map(&e);
                on_shape_start(&name, &attrs, &mut stack);
                if name == "t" {
                    if let Some(shape) = stack.last_mut() {
                        shape.in_text = false;
                    }
                }
            }
            Event::Text(e) => {
                if let Some(shape) = stack.last_mut() {
                    if shape.in_para && shape.in_text {
                        shape.current.push_str(&e.xml10_content());
                    }
                }
            }
            Event::GeneralRef(r) => {
                if let Some(shape) = stack.last_mut() {
                    if shape.in_para && shape.in_text {
                        if let Some(text) = resolve_ref(&r) {
                            shape.current.push_str(&text);
                        }
                    }
                }
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                let name = local_name(e.local_name().as_ref());
                if name == "t" {
                    if let Some(shape) = stack.last_mut() {
                        shape.in_text = false;
                    }
                }
                if name == "p" {
                    if let Some(shape) = stack.last_mut() {
                        if shape.in_para {
                            let text = shape.current.trim().to_string();
                            if !text.is_empty() {
                                shape.paras.push(text);
                            }
                            shape.current.clear();
                            shape.in_para = false;
                        }
                    }
                }
                if matches!(name.as_str(), "sp" | "pic" | "cxnSp" | "graphicFrame") {
                    if let Some(shape) = stack.pop() {
                        if !shape.paras.is_empty() {
                            done.push(shape);
                        }
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    (done, truncated)
}

fn on_shape_start(name: &str, attrs: &[(String, String)], stack: &mut Vec<ShapeAcc>) {
    if matches!(name, "sp" | "pic" | "cxnSp" | "graphicFrame") {
        stack.push(ShapeAcc {
            rank: 2,
            x: 0,
            y: 0,
            paras: Vec::new(),
            current: String::new(),
            in_para: false,
            in_text: false,
            placed: false,
        });
        return;
    }
    let Some(shape) = stack.last_mut() else {
        return;
    };
    match name {
        "off" if !shape.placed => {
            shape.x = attr(attrs, "x").and_then(|s| s.parse().ok()).unwrap_or(0);
            shape.y = attr(attrs, "y").and_then(|s| s.parse().ok()).unwrap_or(0);
            shape.placed = true;
        }
        "ph" => {
            shape.rank = match attr(attrs, "type").unwrap_or("") {
                "title" | "ctrTitle" => 0,
                "subTitle" => 1,
                _ => 2,
            };
        }
        "p" => {
            shape.in_para = true;
            shape.current.clear();
        }
        "t" => shape.in_text = true,
        "br" if shape.in_para => shape.current.push(' '),
        _ => {}
    }
}

fn slide_order(presentation: &[u8], rels: &[u8]) -> Vec<String> {
    let ids = attr_values(presentation, "sldId", "r:id");
    let map = rel_targets(rels);
    if ids.is_empty() {
        // No sldIdLst: take the slide parts only (not masters or layouts),
        // ordered by their number so slide10 follows slide9.
        let mut slides: Vec<(u32, String)> = map
            .into_values()
            .filter_map(|target| slide_number(&target).map(|n| (n, target)))
            .collect();
        slides.sort();
        return slides.into_iter().map(|(_, target)| target).collect();
    }
    ids.into_iter()
        .filter_map(|id| map.get(&id).cloned())
        .collect()
}

/// `slides/slide12.xml` -> 12. Masters, layouts and notes are `None`.
fn slide_number(target: &str) -> Option<u32> {
    let file = target.rsplit('/').next()?;
    let dir_ok = target.contains("slides/") || !target.contains('/');
    let n = file.strip_prefix("slide")?.strip_suffix(".xml")?;
    if !dir_ok {
        return None;
    }
    n.parse().ok()
}

fn notes_target(rels: &[u8]) -> Option<String> {
    let mut reader = Reader::from_reader(rels);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e) | Event::Start(e)) => {
                let attrs = attr_map(&e);
                let ty = attr(&attrs, "Type").unwrap_or("");
                if ty.ends_with("/notesSlide") {
                    return attr(&attrs, "Target").map(|s| s.to_string());
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

fn notes_rel_path(slide_path: &str) -> String {
    // ppt/slides/slide1.xml -> ppt/slides/_rels/slide1.xml.rels
    if let Some((dir, file)) = slide_path.rsplit_once('/') {
        format!("{dir}/_rels/{file}.rels")
    } else {
        format!("_rels/{slide_path}.rels")
    }
}

fn join_rel(slide_path: &str, target: &str) -> String {
    if target.starts_with('/') {
        return target.trim_start_matches('/').to_string();
    }
    let base = slide_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        if seg == ".." {
            parts.pop();
        } else if seg != "." && !seg.is_empty() {
            parts.push(seg);
        }
    }
    parts.join("/")
}

fn rel_targets(rels: &[u8]) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let mut reader = Reader::from_reader(rels);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e) | Event::Start(e)) => {
                let attrs = attr_map(&e);
                if let (Some(id), Some(target)) = (attr(&attrs, "Id"), attr(&attrs, "Target")) {
                    out.insert(id.to_string(), target.to_string());
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn attr_values(xml: &[u8], element: &str, attr_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e) | Event::Start(e)) => {
                if local_name(e.local_name().as_ref()) == element {
                    let attrs = attr_map(&e);
                    if let Some(v) = attr(&attrs, attr_name) {
                        out.push(v.to_string());
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn core_title(xml: &[u8]) -> String {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut in_title = false;
    let mut title = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                if local_name(e.local_name().as_ref()) == "title" {
                    in_title = true;
                }
            }
            Ok(Event::Text(e)) if in_title => {
                title.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(r)) if in_title => {
                if let Some(text) = resolve_ref(&r) {
                    title.push_str(&text);
                }
            }
            Ok(Event::End(e)) => {
                if local_name(e.local_name().as_ref()) == "title" {
                    break;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    normalize_text(title.trim())
}

/// Archive limits. Every entry is checked for path traversal, its declared
/// size, and its compression ratio. Only XML and relationship parts count
/// toward the total, because those are the only parts read: a deck full of
/// photos is not a resource problem.
fn check_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    opts: &ExtractOptions,
    doc_type: DocType,
) -> Option<Extraction> {
    let fail =
        |reason: ReasonCode, detail: String| Some(Extraction::skipped(doc_type, reason, detail));
    if archive.len() > MAX_ENTRIES {
        return fail(ReasonCode::ResourceLimit, "zip entry count".into());
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(err) => return fail(ReasonCode::Corrupt, err.to_string()),
        };
        let name = match entry.name() {
            Ok(name) => name.to_string(),
            Err(err) => return fail(ReasonCode::Corrupt, err.to_string()),
        };
        if name.split(['/', '\\']).any(|p| p == "..") {
            return fail(ReasonCode::Corrupt, "zip path".into());
        }
        let size = entry.size();
        let compressed = entry.compressed_size().max(1);
        if size > MAX_ENTRY || (size > 1_048_576 && size / compressed > MAX_RATIO) {
            return fail(ReasonCode::ResourceLimit, "zip entry size".into());
        }
        let read_part = name.ends_with(".xml") || name.ends_with(".rels");
        if read_part {
            total = total.saturating_add(size);
            if total > opts.memory_limit.max(MAX_ENTRY) {
                return fail(ReasonCode::ResourceLimit, "zip total size".into());
            }
        }
    }
    None
}

fn names_of<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Vec<String> {
    let mut names = Vec::new();
    for i in 0..archive.len() {
        if let Ok(e) = archive.by_index(i) {
            if let Ok(name) = e.name() {
                names.push(name.replace('\\', "/"));
            }
        }
    }
    names
}

fn read_named<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    _opts: &ExtractOptions,
) -> Option<Vec<u8>> {
    let mut file = archive.by_name(name).ok()?;
    if file.size() > MAX_ENTRY {
        return None;
    }
    let mut buf = Vec::new();
    let mut limited = file.by_ref().take(MAX_ENTRY);
    limited.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

fn attr_map(e: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    e.attributes()
        .flatten()
        .map(|a| {
            let local = local_name(a.key.local_name().as_ref());
            let key = match a.key.prefix() {
                Some(prefix) => format!("{}:{local}", prefix.as_ref()),
                None => local,
            };
            let val = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .unwrap_or_default()
                .into_owned();
            (key, val)
        })
        .collect()
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let prefixed = format!(":{name}");
    attrs
        .iter()
        .find(|(k, _)| k == name || k.ends_with(&prefixed))
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(parts: &[(&str, &str)]) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kw-ooxml-{}-{n}.zip", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in parts {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    fn docx_blocks(body: &str, opts: &ExtractOptions) -> Vec<Block> {
        let xml =
            format!(r#"<?xml version="1.0"?><w:document {W}><w:body>{body}</w:body></w:document>"#);
        let path = package(&[("word/document.xml", &xml)]);
        let extraction = extract_docx(&path, opts);
        let _ = std::fs::remove_file(&path);
        extraction.document.blocks
    }

    #[test]
    fn docx_keeps_entities_split_runs_and_drops_field_codes() {
        let blocks = docx_blocks(
            r#"<w:p><w:r><w:t>AT&amp;T &lt;3 caf&#233;</w:t></w:r></w:p>
               <w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r><w:r><w:t>world</w:t></w:r></w:p>
               <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> HYPERLINK "http://x" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>link text</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
            &ExtractOptions::default(),
        );
        let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, vec!["AT&T <3 caf\u{e9}", "Hello world", "link text"]);
    }

    #[test]
    fn docx_headings_set_kind_path_and_container() {
        let blocks = docx_blocks(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Scope</w:t></w:r></w:p>
               <w:p><w:r><w:t>Body one</w:t></w:r></w:p>
               <w:p><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:r><w:t>Detail</w:t></w:r></w:p>
               <w:p><w:r><w:t>Body two</w:t></w:r></w:p>"#,
            &ExtractOptions::default(),
        );
        assert_eq!(blocks[0].kind, BlockKind::Heading { level: 1 });
        assert_eq!(blocks[2].kind, BlockKind::Heading { level: 2 });
        assert_eq!(
            blocks[3].heading_path,
            vec!["Scope".to_string(), "Detail".to_string()]
        );
        assert_ne!(blocks[1].container, blocks[3].container);
    }

    #[test]
    fn docx_deleted_text_needs_the_include_flag() {
        let body = r#"<w:p><w:r><w:t>kept</w:t></w:r><w:del><w:r><w:delText> removed</w:delText></w:r></w:del></w:p>"#;
        let plain = docx_blocks(body, &ExtractOptions::default());
        assert_eq!(plain[0].text, "kept");
        let with = docx_blocks(
            body,
            &ExtractOptions {
                include_deletions: true,
                ..ExtractOptions::default()
            },
        );
        assert_eq!(with[0].text, "kept removed");
    }

    #[test]
    fn nested_tables_keep_the_outer_cell_position() {
        let blocks = docx_blocks(
            r#"<w:tbl><w:tr><w:tc><w:tbl><w:tr><w:tc><w:p><w:r><w:t>inner</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>after inner</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>second</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            &ExtractOptions::default(),
        );
        let pos = |text: &str| match &blocks.iter().find(|b| b.text == text).unwrap().locator {
            Locator::Docx { table, .. } => table.clone().unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!((pos("inner").row, pos("inner").col), (1, 1));
        assert_eq!((pos("after inner").row, pos("after inner").col), (1, 1));
        assert_eq!((pos("second").row, pos("second").col), (1, 2));
    }

    #[test]
    fn pptx_resolves_entities() {
        let pres = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/></Relationships>"#;
        let slide = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>R&amp;D budget</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let path = package(&[
            ("ppt/presentation.xml", pres),
            ("ppt/_rels/presentation.xml.rels", rels),
            ("ppt/slides/slide1.xml", slide),
        ]);
        let extraction = extract_pptx(&path, &ExtractOptions::default());
        let _ = std::fs::remove_file(&path);
        assert_eq!(extraction.document.blocks[0].text, "R&D budget");
    }

    #[test]
    fn pptx_line_breaks_keep_separating_runs_with_or_without_properties() {
        let pres = r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId r:id="rId1"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Target="slides/slide1.xml"/></Relationships>"#;
        for (line_break, expected) in [
            ("<a:br/>", "Annual revenue Ω"),
            ("<a:br></a:br>", "Annual revenue Ω"),
            (
                r#"<a:br><a:rPr lang="en-US" sz="1800"/></a:br>"#,
                "Annual revenue Ω",
            ),
            ("", "Annualrevenue Ω"),
            (
                r#"<a:r><a:t xml:space="preserve"> </a:t></a:r>"#,
                "Annual revenue Ω",
            ),
            ("<a:br/><a:br/>", "Annual  revenue Ω"),
            (
                r#"<a:br><a:rPr lang="en-US"/></a:br><a:br><a:rPr lang="en-US"/></a:br>"#,
                "Annual  revenue Ω",
            ),
        ] {
            let slide = format!(
                r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Annual</a:t></a:r>{line_break}<a:r><a:t>revenue Ω</a:t></a:r></a:p><a:p><a:r><a:t>Closing summary</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#,
            );
            let path = package(&[
                ("ppt/presentation.xml", pres),
                ("ppt/_rels/presentation.xml.rels", rels),
                ("ppt/slides/slide1.xml", &slide),
            ]);
            let extraction = extract_pptx(&path, &ExtractOptions::default());
            std::fs::remove_file(path).unwrap();
            assert_eq!(extraction.reason, ReasonCode::Ok);
            let blocks = extraction.document.blocks;
            assert_eq!(blocks.len(), 2, "{line_break}");
            assert_eq!(blocks[0].text, expected, "{line_break}");
            assert_eq!(blocks[1].text, "Closing summary");
            for (index, block) in blocks.iter().enumerate() {
                assert_eq!(
                    block.locator,
                    Locator::Pptx {
                        slide: 1,
                        shape: Some(1),
                        paragraph_start: index as u32 + 1,
                        paragraph_end: index as u32 + 1,
                        notes: false,
                    }
                );
            }
        }
    }

    #[test]
    fn fallback_slide_order_is_numeric_and_skips_layouts() {
        let rels = r#"<Relationships>
            <Relationship Id="rId1" Target="slideMasters/slideMaster1.xml"/>
            <Relationship Id="rId10" Target="slides/slide10.xml"/>
            <Relationship Id="rId2" Target="slides/slide2.xml"/>
            <Relationship Id="rId3" Target="slideLayouts/slideLayout1.xml"/>
        </Relationships>"#;
        let order = slide_order(b"<p:presentation/>", rels.as_bytes());
        assert_eq!(order, vec!["slides/slide2.xml", "slides/slide10.xml"]);
    }
}
