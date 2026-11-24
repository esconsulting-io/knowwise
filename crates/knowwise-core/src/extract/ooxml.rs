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
    if let Some(err) = check_archive(&mut archive, opts) {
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
    let mut page = 1u32;
    let mut para_index = 0u32;
    let mut in_para = false;
    let mut para_text = String::new();
    let mut para_page = 1u32;
    let mut saw_text = false;
    let mut bump_after = false;
    let mut broke_before_text = false;
    let mut del_depth = 0u32;
    let mut table_depth = 0u32;
    let mut table_index = 0u32;
    let mut row = 0u32;
    let mut col = 0u32;
    let mut in_cell = false;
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
                handle_word_start(
                    &name,
                    &attr_map(&e),
                    opts,
                    &mut in_para,
                    &mut para_index,
                    &mut para_text,
                    &mut para_page,
                    &mut saw_text,
                    &mut page,
                    &mut bump_after,
                    &mut broke_before_text,
                    &mut del_depth,
                    &mut table_depth,
                    &mut table_index,
                    &mut row,
                    &mut col,
                    &mut in_cell,
                    saw_break,
                );
            }
            Event::Empty(e) => {
                let name = local_name(e.local_name().as_ref());
                handle_word_start(
                    &name,
                    &attr_map(&e),
                    opts,
                    &mut in_para,
                    &mut para_index,
                    &mut para_text,
                    &mut para_page,
                    &mut saw_text,
                    &mut page,
                    &mut bump_after,
                    &mut broke_before_text,
                    &mut del_depth,
                    &mut table_depth,
                    &mut table_index,
                    &mut row,
                    &mut col,
                    &mut in_cell,
                    saw_break,
                );
            }
            Event::Text(e) => {
                if in_para && (del_depth == 0 || opts.include_deletions) {
                    let text = e.unescape().unwrap_or_default();
                    if !text.trim().is_empty() {
                        para_text.push_str(&text);
                        saw_text = true;
                    }
                }
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                let name = local_name(e.local_name().as_ref());
                match name.as_str() {
                    "p" if in_para => {
                        let text = normalize_text(para_text.trim());
                        if !text.is_empty() {
                            let table = if in_cell && table_index > 0 {
                                Some(TablePos {
                                    index: table_index,
                                    row: row.max(1),
                                    col: col.max(1),
                                })
                            } else {
                                None
                            };
                            let use_part = if table.is_some() { "table" } else { part };
                            doc.blocks.push(Block {
                                text,
                                locator: Locator::Docx {
                                    paragraph_start: para_index,
                                    paragraph_end: para_index,
                                    part: Some(use_part.to_string()),
                                    page_hint: None,
                                    table,
                                },
                                kind: BlockKind::Paragraph,
                                heading_path: Vec::new(),
                                container: format!("{use_part}:{para_page}"),
                            });
                        }
                        in_para = false;
                        para_text.clear();
                        saw_text = false;
                        if bump_after {
                            page += 1;
                            bump_after = false;
                        }
                    }
                    "del" => del_depth = del_depth.saturating_sub(1),
                    "tbl" => table_depth = table_depth.saturating_sub(1),
                    "tc" => in_cell = false,
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_word_start(
    name: &str,
    attrs: &[(String, String)],
    _opts: &ExtractOptions,
    in_para: &mut bool,
    para_index: &mut u32,
    para_text: &mut String,
    para_page: &mut u32,
    saw_text: &mut bool,
    page: &mut u32,
    bump_after: &mut bool,
    broke_before_text: &mut bool,
    del_depth: &mut u32,
    table_depth: &mut u32,
    table_index: &mut u32,
    row: &mut u32,
    col: &mut u32,
    in_cell: &mut bool,
    saw_break: &mut bool,
) {
    match name {
        "p" => {
            *in_para = true;
            *para_index += 1;
            para_text.clear();
            *saw_text = false;
            *para_page = *page;
            *broke_before_text = false;
        }
        "del" => {
            *del_depth += 1;
        }
        "tbl" => {
            *table_depth += 1;
            if *table_depth == 1 {
                *table_index += 1;
                *row = 0;
                *col = 0;
            }
        }
        "tr" if *table_depth > 0 => {
            *row += 1;
            *col = 0;
        }
        "tc" if *table_depth > 0 => {
            *col += 1;
            *in_cell = true;
        }
        "tab" | "br" if *in_para => {
            if name == "br" && attr(attrs, "type") == Some("page") {
                note_page_break(
                    saw_text,
                    page,
                    para_page,
                    bump_after,
                    saw_break,
                    broke_before_text,
                );
            } else if *in_para {
                para_text.push(' ');
            }
        }
        "lastRenderedPageBreak" => {
            note_page_break(
                saw_text,
                page,
                para_page,
                bump_after,
                saw_break,
                broke_before_text,
            );
        }
        _ => {}
    }
}

fn note_page_break(
    saw_text: &bool,
    page: &mut u32,
    para_page: &mut u32,
    bump_after: &mut bool,
    saw_break: &mut bool,
    broke_before_text: &mut bool,
) {
    *saw_break = true;
    if *saw_text {
        *bump_after = true;
    } else if !*broke_before_text {
        *page += 1;
        *para_page = *page;
        *broke_before_text = true;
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
    if let Some(err) = check_archive(&mut archive, opts) {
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
        let mut shapes = parse_slide_shapes(&xml);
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
                    let notes_shapes = parse_slide_shapes(&notes_xml);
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
    placed: bool,
}

fn parse_slide_shapes(xml: &[u8]) -> Vec<ShapeAcc> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut stack: Vec<ShapeAcc> = Vec::new();
    let mut done: Vec<ShapeAcc> = Vec::new();
    let mut depth = 0u32;
    loop {
        if depth > MAX_DEPTH {
            break;
        }
        let event = match reader.read_event_into(&mut buf) {
            Ok(ev) => ev,
            Err(_) => break,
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
                if name == "br" {
                    if let Some(shape) = stack.last_mut() {
                        if shape.in_para {
                            shape.current.push(' ');
                        }
                    }
                }
            }
            Event::Text(e) => {
                if let Some(shape) = stack.last_mut() {
                    if shape.in_para {
                        shape.current.push_str(&e.unescape().unwrap_or_default());
                    }
                }
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                let name = local_name(e.local_name().as_ref());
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
    done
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
        _ => {}
    }
}

fn slide_order(presentation: &[u8], rels: &[u8]) -> Vec<String> {
    let ids = attr_values(presentation, "sldId", "r:id");
    let map = rel_targets(rels);
    if ids.is_empty() {
        return map.into_values().filter(|t| t.contains("slide")).collect();
    }
    ids.into_iter()
        .filter_map(|id| map.get(&id).cloned())
        .collect()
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
                title.push_str(&e.unescape().unwrap_or_default());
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

fn check_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    opts: &ExtractOptions,
) -> Option<Extraction> {
    if archive.len() > MAX_ENTRIES {
        return Some(Extraction::skipped(
            DocType::Docx,
            ReasonCode::ResourceLimit,
            "zip entry count",
        ));
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(err) => {
                return Some(Extraction::skipped(
                    DocType::Docx,
                    ReasonCode::Corrupt,
                    err.to_string(),
                ));
            }
        };
        let name = match entry.name() {
            Ok(name) => name,
            Err(err) => {
                return Some(Extraction::skipped(
                    DocType::Docx,
                    ReasonCode::Corrupt,
                    err.to_string(),
                ));
            }
        };
        if name.split('/').any(|p| p == "..") {
            return Some(Extraction::skipped(
                DocType::Docx,
                ReasonCode::Corrupt,
                "zip path",
            ));
        }
        let size = entry.size();
        let compressed = entry.compressed_size().max(1);
        if size > MAX_ENTRY || (size > 1_048_576 && size / compressed > MAX_RATIO) {
            return Some(Extraction::skipped(
                DocType::Docx,
                ReasonCode::ResourceLimit,
                "zip entry size",
            ));
        }
        total = total.saturating_add(size);
        if total > opts.memory_limit.max(MAX_ENTRY) {
            return Some(Extraction::skipped(
                DocType::Docx,
                ReasonCode::ResourceLimit,
                "zip total size",
            ));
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

fn local_name(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.rsplit(':').next().unwrap_or("").to_string()
}

fn attr_map(e: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    e.attributes()
        .flatten()
        .map(|a| {
            let local = local_name(a.key.local_name().as_ref());
            let key = match a.key.prefix() {
                Some(prefix) => format!("{}:{local}", String::from_utf8_lossy(prefix.as_ref())),
                None => local,
            };
            let val = a.unescape_value().unwrap_or_default().into_owned();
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
