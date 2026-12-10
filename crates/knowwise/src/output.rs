//! Renderings of command results other than JSON.
//!
//! `human` is the terminal layout. `text` is tab-separated records, or the
//! plain passage for `cat` and `extract`. `md` is Markdown. `json` is one
//! document and `jsonl` is one JSON value per line.

use std::fmt::Write;
use std::io::{self, Write as IoWrite};
use std::path::Path;

use knowwise_core::{
    CatResult, Document, FileOutcome, FindSymbolResponse, FormatsReport, FreshnessReport, Hit,
    Locator, OutlineReport, PageHint, RouteReport, SearchResponse, StatusReport, TypeCount,
    UpdateReport,
};

use super::OutFormat;

pub(crate) fn emit_search(
    out: &mut impl IoWrite,
    response: &SearchResponse,
    offset: usize,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json => emit_json(out, response),
        OutFormat::Jsonl => {
            for hit in &response.hits {
                emit_json(out, hit)?;
            }
            Ok(())
        }
        OutFormat::Human | OutFormat::Text if response.hits.is_empty() => {
            eprintln!("no hits");
            Ok(())
        }
        OutFormat::Human => emit_rendered(out, &search_human(response)),
        OutFormat::Text => emit_rendered(out, &search_text(response)),
        OutFormat::Md => emit_rendered(out, &search_md(response, offset)),
    }
}

pub(crate) fn emit_update(
    out: &mut impl IoWrite,
    report: &UpdateReport,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, report),
        OutFormat::Human => emit_rendered(out, &update_human(report)),
        OutFormat::Text => emit_rendered(out, &update_text(report)),
        OutFormat::Md => emit_rendered(out, &update_md(report)),
    }
}

pub(crate) fn emit_status(
    out: &mut impl IoWrite,
    report: &StatusReport,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, report),
        OutFormat::Human => emit_rendered(out, &status_human(report)),
        OutFormat::Text => emit_rendered(out, &status_text(report)),
        OutFormat::Md => emit_rendered(out, &status_md(report)),
    }
}

pub(crate) fn emit_formats(
    out: &mut impl IoWrite,
    report: &FormatsReport,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, report),
        OutFormat::Human => emit_rendered(out, &formats_human(report)),
        OutFormat::Text => emit_rendered(out, &formats_text(report)),
        OutFormat::Md => emit_rendered(out, &formats_md(report)),
    }
}

/// One cat result is a single JSON object. Several results are one JSON
/// array, so `--format json` stays one document. `jsonl` is one object per line.
pub(crate) fn emit_cats(
    out: &mut impl IoWrite,
    results: &[CatResult],
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json if results.len() == 1 => emit_json(out, &results[0]),
        OutFormat::Json => emit_json(out, &results),
        OutFormat::Jsonl => {
            for result in results {
                emit_json(out, result)?;
            }
            Ok(())
        }
        OutFormat::Human | OutFormat::Text | OutFormat::Md => {
            for (i, result) in results.iter().enumerate() {
                if i > 0 {
                    writeln!(out)?;
                }
                let text = match format {
                    OutFormat::Text => cat_body(&result.markdown).to_string(),
                    OutFormat::Md => cat_md(result),
                    OutFormat::Human | OutFormat::Json | OutFormat::Jsonl => cat_human(result),
                };
                emit_rendered(out, &text)?;
            }
            Ok(())
        }
    }
}

pub(crate) fn emit_document(
    out: &mut impl IoWrite,
    path: &Path,
    document: &Document,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, document),
        OutFormat::Text => emit_rendered(out, &document_text(document)),
        OutFormat::Md => emit_rendered(out, &knowwise_core::to_markdown(document)),
        OutFormat::Human => emit_rendered(out, &document_human(path, document)),
    }
}

fn emit_json(out: &mut impl IoWrite, value: &impl serde::Serialize) -> io::Result<()> {
    writeln!(
        out,
        "{}",
        serde_json::to_string(value).unwrap_or_else(|_| "{}".into())
    )
}

fn emit_rendered(out: &mut impl IoWrite, text: &str) -> io::Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    if text.ends_with('\n') {
        write!(out, "{text}")
    } else {
        writeln!(out, "{text}")
    }
}

fn hit_label(hit: &Hit) -> String {
    match &hit.symbol {
        Some(symbol) => {
            let kind = hit.kind.as_deref().unwrap_or("");
            let (start, end) = match &hit.locator {
                Locator::Code {
                    line_start,
                    line_end,
                    ..
                }
                | Locator::Text {
                    line_start,
                    line_end,
                } => (*line_start, *line_end),
                _ => (hit.text_lines.start, hit.text_lines.end),
            };
            format!("{}:{start}-{end} {kind} {symbol}", hit.path)
        }
        None => hit.path.clone(),
    }
}

pub(crate) fn emit_find(
    out: &mut impl IoWrite,
    response: &FindSymbolResponse,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, response),
        _ => {
            let mut text = String::new();
            for hit in &response.hits {
                let _ = writeln!(
                    text,
                    "{:.3}\t{}:{}-{}\t{}\t{}",
                    hit.score,
                    one_line(&hit.path),
                    hit.line_start,
                    hit.line_end,
                    one_line(&hit.kind),
                    one_line(&hit.symbol)
                );
            }
            emit_rendered(out, &text)
        }
    }
}

pub(crate) fn emit_outline(
    out: &mut impl IoWrite,
    report: &OutlineReport,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, report),
        _ => {
            let mut text = String::new();
            for sym in &report.symbols {
                let _ = writeln!(
                    text,
                    "{}:{}\t{}\t{}",
                    sym.line_start,
                    sym.line_end,
                    one_line(&sym.kind),
                    one_line(&sym.symbol)
                );
            }
            emit_rendered(out, &text)
        }
    }
}

pub(crate) fn emit_route(
    out: &mut impl IoWrite,
    report: &RouteReport,
    format: OutFormat,
) -> io::Result<()> {
    match format {
        OutFormat::Json | OutFormat::Jsonl => emit_json(out, report),
        _ => emit_rendered(
            out,
            &format!(
                "{}\t{}\t{}\t{}\t{}\n",
                report.class,
                report.chunker,
                report.analyzer,
                report.language.as_deref().unwrap_or(""),
                report.why
            ),
        ),
    }
}

fn search_human(response: &SearchResponse) -> String {
    let mut out = String::new();
    for hit in &response.hits {
        // One score line and one snippet line. Tabs and breaks in the
        // path or snippet would add a third line or an extra column.
        let _ = writeln!(out, "{:.3}\t{}", hit.score, one_line(&hit_label(hit)));
        let _ = writeln!(out, "  {}", one_line(&hit.snippet));
    }
    out
}

fn search_text(response: &SearchResponse) -> String {
    let mut out = String::new();
    for hit in &response.hits {
        let _ = writeln!(
            out,
            "{:.3}\t{}\t{}\t{}\t{}",
            hit.score,
            one_line(&hit.path),
            one_line(&locator_text(&hit.locator)),
            one_line(&hit.hit_id),
            one_line(&hit.snippet),
        );
    }
    out
}

fn search_md(response: &SearchResponse, offset: usize) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Search");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "{} · {} · {}",
        one_line(&response.query),
        hit_count(response, offset),
        ms(response.took_ms)
    );
    if response.stale == Some(true) {
        let _ = writeln!(out, "stale index");
    }
    if response.hits.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "No hits.");
        return out;
    }
    for hit in &response.hits {
        let _ = writeln!(out);
        let _ = writeln!(out, "## {}", one_line(&hit.path));
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", hit_meta(hit));
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", with_bold(&hit.snippet, &hit.highlights));
        if hit.more_hits_in_doc > 0 {
            let label = if hit.more_hits_in_doc == 1 {
                "hit"
            } else {
                "hits"
            };
            let _ = writeln!(out);
            let _ = writeln!(out, "{} more {label} in this file.", hit.more_hits_in_doc);
        }
        if let Some(explain) = &hit.explain {
            let _ = writeln!(out);
            let _ = writeln!(out, "explain: {explain}");
        }
    }
    out
}

fn hit_count(response: &SearchResponse, offset: usize) -> String {
    let shown = response.hits.len() as u64;
    let total = response.total_hits;
    let start = offset as u64;
    if shown == 0 {
        return if total == 0 {
            "0 hits".to_string()
        } else {
            format!("0 of {total} hits")
        };
    }
    if offset == 0 && shown == total {
        return if total == 1 {
            "1 hit".to_string()
        } else {
            format!("{total} hits")
        };
    }
    let first = start + 1;
    let last = start + shown;
    if first == last {
        format!("{first} of {total} hits")
    } else {
        format!("{first}-{last} of {total} hits")
    }
}

fn hit_meta(hit: &Hit) -> String {
    let locator = locator_text(&hit.locator);
    let mut parts = vec![
        format!("score {:.3}", hit.score),
        hit.doc_type.clone(),
        locator.clone(),
    ];
    if !hit.title.is_empty() && !locator.contains(&hit.title) {
        parts.push(hit.title.clone());
    }
    if hit.best_effort {
        parts.push("best effort".to_string());
    }
    parts.push(format!("`{}`", hit.hit_id));
    parts.join(" · ")
}

fn update_human(report: &UpdateReport) -> String {
    let mut out = String::new();
    let mut line = format!(
        "seen {}, indexed {}, unchanged {}, skipped {}, failed {}, {}, {}",
        report.files_seen,
        report.files_indexed,
        report.files_unchanged,
        report.files_skipped,
        report.files_failed,
        counted(report.chunks, "chunk", "chunks"),
        ms(report.took_ms),
    );
    if report.rebuilt {
        line.push_str(", rebuilt");
    }
    if report.dry_run {
        line.push_str(", dry run");
    }
    let _ = writeln!(out, "{line}");
    for (kind, counts) in &report.by_type {
        if let Some(row) = type_summary(kind, counts) {
            let _ = writeln!(out, "{row}");
        }
    }
    for outcome in &report.outcomes {
        let _ = writeln!(out, "{}", outcome_line(outcome));
    }
    out
}

fn update_text(report: &UpdateReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "index_root\t{}", one_line(&report.index_root));
    let _ = writeln!(out, "index_dir\t{}", one_line(&report.index_dir));
    let _ = writeln!(out, "files_seen\t{}", report.files_seen);
    let _ = writeln!(out, "files_indexed\t{}", report.files_indexed);
    let _ = writeln!(out, "files_unchanged\t{}", report.files_unchanged);
    let _ = writeln!(out, "files_skipped\t{}", report.files_skipped);
    let _ = writeln!(out, "files_failed\t{}", report.files_failed);
    let _ = writeln!(out, "chunks\t{}", report.chunks);
    let _ = writeln!(out, "took_ms\t{:.3}", report.took_ms);
    let _ = writeln!(out, "rebuilt\t{}", report.rebuilt);
    let _ = writeln!(out, "dry_run\t{}", report.dry_run);
    for (kind, counts) in &report.by_type {
        let _ = writeln!(
            out,
            "type\t{kind}\t{}\t{}\t{}",
            counts.indexed, counts.skipped, counts.failed
        );
    }
    for outcome in &report.outcomes {
        let detail = outcome.detail.as_deref().map(one_line).unwrap_or_default();
        let _ = writeln!(
            out,
            "outcome\t{}\t{}\t{}\t{detail}",
            outcome.reason.as_str(),
            one_line(&outcome.path),
            outcome.doc_type.as_deref().unwrap_or(""),
        );
    }
    out
}

fn update_md(report: &UpdateReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Update");
    let _ = writeln!(out);
    let _ = writeln!(out, "- seen: {}", report.files_seen);
    let _ = writeln!(out, "- indexed: {}", report.files_indexed);
    let _ = writeln!(out, "- unchanged: {}", report.files_unchanged);
    let _ = writeln!(out, "- skipped: {}", report.files_skipped);
    let _ = writeln!(out, "- failed: {}", report.files_failed);
    let _ = writeln!(out, "- chunks: {}", report.chunks);
    let _ = writeln!(out, "- took: {}", ms(report.took_ms));
    if report.rebuilt {
        let _ = writeln!(out, "- rebuilt: yes");
    }
    if report.dry_run {
        let _ = writeln!(out, "- dry run: yes");
    }
    let types: Vec<_> = report
        .by_type
        .iter()
        .filter(|(_, counts)| counts.indexed + counts.skipped + counts.failed > 0)
        .collect();
    if !types.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "## Types");
        let _ = writeln!(out);
        let _ = writeln!(out, "| type | indexed | skipped | failed |");
        let _ = writeln!(out, "| --- | --- | --- | --- |");
        for (kind, counts) in types {
            let _ = writeln!(
                out,
                "| {kind} | {} | {} | {} |",
                counts.indexed, counts.skipped, counts.failed
            );
        }
    }
    if !report.outcomes.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "## Outcomes");
        let _ = writeln!(out);
        for outcome in &report.outcomes {
            let mut line = format!("`{}` — {}", outcome.path, outcome.reason.as_str());
            if let Some(detail) = &outcome.detail {
                let _ = write!(line, " ({})", one_line(detail));
            }
            let _ = writeln!(out, "- {line}");
        }
    }
    out
}

fn type_summary(kind: &str, counts: &TypeCount) -> Option<String> {
    let mut parts = Vec::new();
    if counts.indexed > 0 {
        parts.push(format!("{} indexed", counts.indexed));
    }
    if counts.skipped > 0 {
        parts.push(format!("{} skipped", counts.skipped));
    }
    if counts.failed > 0 {
        parts.push(format!("{} failed", counts.failed));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{kind} {}", parts.join(", ")))
    }
}

fn outcome_line(outcome: &FileOutcome) -> String {
    let mut line = format!("{}\t{}", outcome.reason.as_str(), outcome.path);
    if let Some(detail) = &outcome.detail {
        line.push('\t');
        line.push_str(&one_line(detail));
    } else if let Some(doc_type) = &outcome.doc_type {
        line.push('\t');
        line.push_str(doc_type);
    }
    line
}

fn status_human(report: &StatusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}, {}, {}, {}",
        counted(report.documents, "document", "documents"),
        counted(report.chunks, "chunk", "chunks"),
        bytes(report.size_bytes),
        report.tokenizer,
    );
    for (kind, count) in &report.by_type {
        let _ = writeln!(out, "{kind} {count}");
    }
    for (reason, count) in &report.skip_counts {
        if *count > 0 {
            let _ = writeln!(out, "{reason} {count}");
        }
    }
    let _ = writeln!(out, "{}", freshness_human(&report.freshness));
    if let Some(run) = &report.last_run {
        let _ = writeln!(
            out,
            "last run indexed {}, failed {}",
            run.files_indexed, run.files_failed
        );
    }
    out
}

fn status_text(report: &StatusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "index_root\t{}", one_line(&report.index_root));
    let _ = writeln!(out, "index_dir\t{}", one_line(&report.index_dir));
    let _ = writeln!(out, "index_format\t{}", report.index_format);
    let _ = writeln!(out, "tokenizer\t{}", report.tokenizer);
    let _ = writeln!(out, "documents\t{}", report.documents);
    let _ = writeln!(out, "chunks\t{}", report.chunks);
    let _ = writeln!(out, "size_bytes\t{}", report.size_bytes);
    for (kind, count) in &report.by_type {
        let _ = writeln!(out, "type\t{kind}\t{count}");
    }
    for (reason, count) in &report.skip_counts {
        let _ = writeln!(out, "skip\t{reason}\t{count}");
    }
    let fresh = &report.freshness;
    let _ = writeln!(out, "stale\t{}", fresh.stale);
    let _ = writeln!(out, "files_added\t{}", fresh.files_added);
    let _ = writeln!(out, "files_changed\t{}", fresh.files_changed);
    let _ = writeln!(out, "files_deleted\t{}", fresh.files_deleted);
    if let Some(run) = &report.last_run {
        let _ = writeln!(out, "last_indexed\t{}", run.files_indexed);
        let _ = writeln!(out, "last_failed\t{}", run.files_failed);
        let _ = writeln!(out, "last_took_ms\t{:.3}", run.took_ms);
    }
    out
}

fn status_md(report: &StatusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Status");
    let _ = writeln!(out);
    let _ = writeln!(out, "- documents: {}", report.documents);
    let _ = writeln!(out, "- chunks: {}", report.chunks);
    let _ = writeln!(out, "- size: {}", bytes(report.size_bytes));
    let _ = writeln!(out, "- tokenizer: {}", report.tokenizer);
    let _ = writeln!(out, "- format: {}", report.index_format);
    let _ = writeln!(out, "- root: `{}`", report.index_root);
    if !report.by_type.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "## Types");
        let _ = writeln!(out);
        let _ = writeln!(out, "| type | documents |");
        let _ = writeln!(out, "| --- | --- |");
        for (kind, count) in &report.by_type {
            let _ = writeln!(out, "| {kind} | {count} |");
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", freshness_md(&report.freshness));
    if let Some(run) = &report.last_run {
        let _ = writeln!(
            out,
            "Last run indexed {}, failed {}, in {}.",
            run.files_indexed,
            run.files_failed,
            ms(run.took_ms)
        );
    }
    out
}

fn freshness_human(fresh: &FreshnessReport) -> String {
    if fresh.stale {
        format!(
            "stale, {} added, {} changed, {} deleted",
            fresh.files_added, fresh.files_changed, fresh.files_deleted
        )
    } else {
        "fresh".to_string()
    }
}

fn freshness_md(fresh: &FreshnessReport) -> String {
    if fresh.stale {
        format!(
            "Stale: {} added, {} changed, {} deleted.",
            fresh.files_added, fresh.files_changed, fresh.files_deleted
        )
    } else {
        "Fresh.".to_string()
    }
}

fn formats_human(report: &FormatsReport) -> String {
    let mut out = String::new();
    let rows: Vec<(&str, String, String)> = report
        .formats
        .iter()
        .map(|row| {
            let status = match row.reason_if_skipped {
                Some(reason) => format!("{} ({reason})", row.status),
                None => row.status.to_string(),
            };
            (row.id, status, row.extensions.join(", "))
        })
        .collect();
    let id_w = rows.iter().map(|(id, _, _)| id.len()).max().unwrap_or(0);
    let status_w = rows
        .iter()
        .map(|(_, status, _)| status.len())
        .max()
        .unwrap_or(0);
    for (id, status, extensions) in &rows {
        let _ = writeln!(
            out,
            "{id:<id_w$}  {status:<status_w$}  {extensions}",
            id_w = id_w,
            status_w = status_w,
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "routing");
    let _ = writeln!(
        out,
        "  prose  txt, md, markdown, mdx, rst, adoc, org, html, htm, xhtml, pdf, docx, docm, pptx, pptm"
    );
    let _ = writeln!(
        out,
        "  prose  README, LICENSE, COPYING, NOTICE, AUTHORS, CHANGELOG, CONTRIBUTING"
    );
    let _ = writeln!(
        out,
        "  code   every other text file, including logs, json, yaml, toml, csv, and tsv"
    );
    let ignores = &report.default_ignores;
    let _ = writeln!(out);
    let _ = writeln!(out, "ignores");
    let _ = writeln!(out, "  directories  {}", ignores.directories.join(", "));
    let _ = writeln!(out, "  junk         {}", ignores.junk_files.join(", "));
    let _ = writeln!(out, "  secrets      {}", ignores.secret_patterns.join(", "));
    let _ = writeln!(out, "{}", ignores.keynote_exception);
    out
}

fn formats_text(report: &FormatsReport) -> String {
    let mut out = String::new();
    for row in &report.formats {
        let _ = writeln!(
            out,
            "format\t{}\t{}\t{}\t{}\t{}",
            row.id,
            row.status,
            row.extensions.join(","),
            row.fidelity,
            row.reason_if_skipped.unwrap_or(""),
        );
    }
    let ignores = &report.default_ignores;
    for dir in ignores.directories {
        let _ = writeln!(out, "ignore\tdirectory\t{dir}");
    }
    for junk in ignores.junk_files {
        let _ = writeln!(out, "ignore\tjunk\t{junk}");
    }
    for secret in ignores.secret_patterns {
        let _ = writeln!(out, "ignore\tsecret\t{secret}");
    }
    let _ = writeln!(
        out,
        "route\tprose\textensions\ttxt,md,markdown,mdx,rst,adoc,org,html,htm,xhtml,pdf,docx,docm,pptx,pptm"
    );
    let _ = writeln!(
        out,
        "route\tprose\tnames\tREADME,LICENSE,COPYING,NOTICE,AUTHORS,CHANGELOG,CONTRIBUTING"
    );
    let _ = writeln!(
        out,
        "route\tcode\tother text, including logs, json, yaml, toml, csv, and tsv"
    );
    let _ = writeln!(out, "ignore\tnote\t{}", one_line(ignores.keynote_exception));
    out
}

fn formats_md(report: &FormatsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Formats");
    let _ = writeln!(out);
    let _ = writeln!(out, "| id | status | extensions | fidelity |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    for row in &report.formats {
        let status = match row.reason_if_skipped {
            Some(reason) => format!("{} ({reason})", row.status),
            None => row.status.to_string(),
        };
        let _ = writeln!(
            out,
            "| {} | {status} | {} | {} |",
            row.id,
            row.extensions.join(", "),
            row.fidelity,
        );
    }
    let ignores = &report.default_ignores;
    let _ = writeln!(out);
    let _ = writeln!(out, "## Default ignores");
    let _ = writeln!(out);
    let _ = writeln!(out, "- directories: {}", code_list(ignores.directories));
    let _ = writeln!(out, "- junk: {}", code_list(ignores.junk_files));
    let _ = writeln!(out, "- secrets: {}", code_list(ignores.secret_patterns));
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", ignores.keynote_exception);
    out
}

fn cat_human(result: &CatResult) -> String {
    let mut out = String::new();
    let mut header = format!("{}\t{}", result.path, locator_text(&result.locator));
    if let Some(hit_id) = &result.hit_id {
        header.push('\t');
        header.push_str(hit_id);
    }
    let _ = writeln!(out, "{header}");
    let body = cat_body(&result.markdown);
    if !body.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "{body}");
    }
    out
}

fn cat_md(result: &CatResult) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}", result.path);
    let _ = writeln!(out);
    let mut meta = format!("`{}`", locator_text(&result.locator));
    if let Some(hit_id) = &result.hit_id {
        let _ = write!(meta, " · `{hit_id}`");
    }
    let _ = writeln!(out, "{meta}");
    let body = cat_body(&result.markdown);
    if !body.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "{body}");
    }
    out
}

/// Drop the HTML comment `render_chunk_markdown` puts in front of the passage.
fn cat_body(markdown: &str) -> &str {
    let rest = markdown
        .strip_prefix("<!--")
        .and_then(|rest| rest.find("-->").map(|end| &rest[end + 3..]))
        .unwrap_or(markdown);
    rest.trim_start_matches(['\n', '\r'])
        .trim_end_matches(['\n', '\r'])
}

fn document_text(document: &Document) -> String {
    let mut out = String::new();
    for block in &document.blocks {
        let _ = writeln!(out, "{}", block.text);
    }
    out
}

fn document_human(path: &Path, document: &Document) -> String {
    let mut out = String::new();
    let mut header = vec![path.display().to_string(), document.doc_type.to_string()];
    if !document.title.is_empty() {
        header.push(one_line(&document.title));
    }
    header.push(counted(document.blocks.len() as u64, "block", "blocks"));
    if document.best_effort {
        header.push("best effort".to_string());
    }
    let _ = writeln!(out, "{}", header.join("\t"));
    if !document.blocks.is_empty() {
        let _ = writeln!(out);
    }
    for block in &document.blocks {
        let _ = writeln!(
            out,
            "{}\t{}",
            locator_text(&block.locator),
            one_line(&block.text)
        );
    }
    for warning in &document.warnings {
        let _ = writeln!(out, "warning: {warning}");
    }
    if !document.no_text_pages.is_empty() {
        let pages = document
            .no_text_pages
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "no text on pages {pages}");
    }
    out
}

/// Compact locator used by `text`, `md`, and the human layouts that cite a place.
///
/// `line:3`, `line:3-5 Policies › Liability`, `page:1 line:4`, `paragraph:3`,
/// `slide:2`, `slide:2 notes`. An approximate page hint is `page:~2`.
fn locator_text(locator: &Locator) -> String {
    match locator {
        Locator::Text {
            line_start,
            line_end,
        } => line_span(*line_start, *line_end),
        Locator::Code {
            line_start,
            line_end,
            symbol_path,
            kind_name,
            ..
        } => {
            let span = line_span(*line_start, *line_end);
            if symbol_path.is_empty() {
                span
            } else if kind_name.is_empty() {
                format!("{span} {symbol_path}")
            } else {
                format!("{span} {kind_name} {symbol_path}")
            }
        }
        Locator::Markdown {
            line_start,
            line_end,
            heading_path,
        } => with_heading(line_span(*line_start, *line_end), heading_path),
        Locator::Html {
            line_start,
            line_end,
            heading_path,
            ..
        } => with_heading(line_span(*line_start, *line_end), heading_path),
        Locator::Pdf {
            page,
            line_start,
            line_end,
            ..
        } => {
            // `page` is the number `cat` accepts as `#page=N`. A printed
            // label such as `iv` is not a substitute for that number.
            format!("page:{page} {}", line_span(*line_start, *line_end))
        }
        Locator::Docx {
            paragraph_start,
            paragraph_end,
            part,
            page_hint,
            ..
        } => {
            let mut text = paragraph_span(*paragraph_start, *paragraph_end);
            if let Some(part) = part {
                if part != "body" {
                    text = format!("{part} {text}");
                }
            }
            if let Some(hint) = page_hint {
                text = format!("{text} {}", hint_label(hint));
            }
            text
        }
        Locator::Pptx { slide, notes, .. } => {
            if *notes {
                format!("slide:{slide} notes")
            } else {
                format!("slide:{slide}")
            }
        }
        Locator::Pages {
            paragraph_start,
            paragraph_end,
            storage,
        } => {
            let mut parts = Vec::new();
            push_paragraph(&mut parts, *paragraph_start, *paragraph_end);
            if let Some(storage) = storage {
                if !storage.is_empty() {
                    parts.push(storage.clone());
                }
            }
            if parts.is_empty() {
                "pages".to_string()
            } else {
                parts.join(" ")
            }
        }
        Locator::Key {
            slide,
            paragraph_start,
            paragraph_end,
            notes,
        } => {
            let mut parts = Vec::new();
            if let Some(slide) = slide {
                parts.push(format!("slide:{slide}"));
            }
            push_paragraph(&mut parts, *paragraph_start, *paragraph_end);
            if notes == &Some(true) {
                parts.push("notes".to_string());
            }
            if parts.is_empty() {
                "key".to_string()
            } else {
                parts.join(" ")
            }
        }
        _ => "unknown".to_string(),
    }
}

fn push_paragraph(parts: &mut Vec<String>, start: Option<u32>, end: Option<u32>) {
    match (start, end) {
        (Some(start), Some(end)) => parts.push(paragraph_span(start, end)),
        (Some(start), None) => parts.push(format!("paragraph:{start}")),
        _ => {}
    }
}

fn line_span(start: u32, end: u32) -> String {
    if start == end {
        format!("line:{start}")
    } else {
        format!("line:{start}-{end}")
    }
}

fn paragraph_span(start: u32, end: u32) -> String {
    if start == end {
        format!("paragraph:{start}")
    } else {
        format!("paragraph:{start}-{end}")
    }
}

fn with_heading(base: String, heading: &[String]) -> String {
    if heading.is_empty() {
        base
    } else {
        format!("{base} {}", heading.join(" › "))
    }
}

fn hint_label(hint: &PageHint) -> String {
    if hint.approximate {
        format!("page:~{}", hint.page)
    } else {
        format!("page:{}", hint.page)
    }
}

fn with_bold(snippet: &str, highlights: &[(usize, usize)]) -> String {
    if highlights.is_empty() {
        return snippet.to_string();
    }
    let mut spans = highlights.to_vec();
    spans.sort_by_key(|span| span.0);
    let chars: Vec<char> = snippet.chars().collect();
    let mut out = String::new();
    let mut cursor = 0usize;
    for (start, end) in spans {
        let start = start.min(chars.len());
        let end = end.min(chars.len());
        if end <= start || start < cursor {
            continue;
        }
        out.extend(chars[cursor..start].iter());
        out.push_str("**");
        out.extend(chars[start..end].iter());
        out.push_str("**");
        cursor = end;
    }
    out.extend(chars[cursor..].iter());
    out
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' || ch == '\t' {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

fn counted(n: u64, singular: &str, plural: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {plural}")
    }
}

fn ms(n: f64) -> String {
    format!("{n:.1} ms")
}

fn bytes(n: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = n as f64;
    if value >= GIB {
        format!("{:.1} GiB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{n} B")
    }
}

fn code_list(items: &[&str]) -> String {
    items
        .iter()
        .map(|item| format!("`{item}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
