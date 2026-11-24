//! Positions, ignores, refresh, and incremental updates against the generated corpus.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use knowwise_core::{
    extract, ExtractOptions, Index, IndexOptions, Locator, RefreshMode, RefreshStatus,
    SearchRequest, UpdateOptions,
};

fn repo_corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/corpus")
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".knowwise" {
            continue;
        }
        let to = dst.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_tree(&entry.path(), &to);
        } else if kind.is_symlink() {
            let target = fs::read_link(entry.path()).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &to).unwrap();
            #[cfg(not(unix))]
            {
                let _ = target;
                if let Ok(bytes) = fs::read(entry.path()) {
                    fs::write(&to, bytes).unwrap();
                }
            }
        } else {
            fs::copy(entry.path(), &to).unwrap();
        }
    }
}

fn temp_corpus() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Parallel tests can sample the clock in the same tick. A counter keeps
    // each copy in its own directory so the symlink create cannot collide.
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("knowwise-corpus-{}-{}", std::process::id(), n));
    copy_tree(&repo_corpus(), &dir);
    dir
}

fn index_at(root: &Path, threads: usize) -> Index {
    let index = Index::create(root, IndexOptions::default()).unwrap();
    let opts = UpdateOptions {
        threads,
        ..UpdateOptions::default()
    };
    index.update(&opts).unwrap();
    index
}

fn search(index: &Index, query: &str) -> knowwise_core::SearchResponse {
    let mut request = SearchRequest::new(query);
    request.refresh = RefreshMode::Disabled;
    request.limit = 50;
    index.search(&request).unwrap()
}

fn paths(index: &Index, query: &str) -> Vec<String> {
    search(index, query)
        .hits
        .into_iter()
        .map(|hit| hit.path)
        .collect()
}

#[test]
fn extractors_report_the_fixture_positions() {
    let root = repo_corpus();
    let pdf = extract(root.join("agreement.pdf"), &ExtractOptions::default()).unwrap();
    let pdf_lines: Vec<_> = pdf
        .blocks
        .iter()
        .map(|block| match &block.locator {
            Locator::Pdf {
                page, line_start, ..
            } => (*page, *line_start, block.text.clone()),
            other => panic!("pdf block has {other:?}"),
        })
        .collect();
    assert!(
        pdf_lines.contains(&(1, 1, "Master Services Agreement".into())),
        "{pdf_lines:?}"
    );
    assert!(pdf_lines.contains(&(1, 2, "Limitation of Liability.".into())));
    assert!(pdf_lines.contains(&(
        1,
        3,
        "The aggregate liability cap is one hundred dollars.".into()
    )));
    assert!(pdf_lines.contains(&(2, 1, "LEFT COLUMN indemnify the vendor.".into())));
    assert!(pdf_lines.contains(&(2, 2, "RIGHT COLUMN indemnify the customer.".into())));
    assert!(pdf_lines.contains(&(4, 1, "Page four fiscal year clause.".into())));
    assert_eq!(pdf.no_text_pages, vec![3]);

    let docx = extract(root.join("contract.docx"), &ExtractOptions::default()).unwrap();
    let liability = docx
        .blocks
        .iter()
        .find(|block| block.text.contains("limitation of liability"))
        .unwrap();
    match &liability.locator {
        Locator::Docx {
            paragraph_start,
            part,
            page_hint,
            ..
        } => {
            assert_eq!(*paragraph_start, 3);
            assert_eq!(part.as_ref().map(String::as_str), Some("body"));
            let hint = page_hint.as_ref().unwrap();
            assert_eq!(hint.page, 2);
            assert!(hint.approximate);
        }
        other => panic!("{other:?}"),
    }
    assert!(docx.blocks.iter().any(|block| match &block.locator {
        Locator::Docx {
            table: Some(table), ..
        } => table.row == 1 && table.col == 1 && block.text.contains("TABLE_CELL_INDEMNITY"),
        _ => false,
    }));
    assert!(!docx
        .blocks
        .iter()
        .any(|block| block.text.contains("DELETION_MARKER")));
    assert!(!docx
        .blocks
        .iter()
        .any(|block| block.text.contains("COMMENT_MARKER")));
    assert!(docx
        .blocks
        .iter()
        .any(|block| block.text.contains("INSERTED_VISIBLE_TEXT")));
    assert!(docx
        .blocks
        .iter()
        .any(|block| block.text.contains("HEADER_VISIBLE_TEXT")));
    assert!(docx
        .blocks
        .iter()
        .any(|block| block.text.contains("FOOTNOTE_VISIBLE_TEXT")));

    let deck = extract(root.join("deck.pptx"), &ExtractOptions::default()).unwrap();
    assert!(deck.blocks.iter().any(|block| matches!(
        &block.locator,
        Locator::Pptx {
            slide: 1,
            shape: Some(1),
            notes: false,
            ..
        }
    ) && block.text.contains("TITLE_PLACEHOLDER_TEXT")));
    assert!(deck.blocks.iter().any(|block| matches!(
        &block.locator,
        Locator::Pptx {
            slide: 2,
            notes: true,
            ..
        }
    ) && block.text.contains("SLIDE_TWO_NOTES_HELLO")));

    let html = extract(root.join("policy.html"), &ExtractOptions::default()).unwrap();
    let joined = html
        .blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("indemnification"));
    assert!(!joined.contains("SCRIPT_MARKER"));
    assert!(!joined.contains("STYLE_MARKER"));
    assert!(!joined.contains("HIDDEN_MARKER"));
    assert!(!joined.contains("ARIA_HIDDEN_MARKER"));
    let clause = html
        .blocks
        .iter()
        .find(|block| block.text.contains("indemnification"))
        .unwrap();
    match &clause.locator {
        Locator::Html {
            line_start,
            heading_path,
            ..
        } => {
            assert_eq!(*line_start, 10);
            assert_eq!(heading_path, &vec!["Policies".to_string()]);
        }
        other => panic!("{other:?}"),
    }

    let mini = extract(root.join("mini.html"), &ExtractOptions::default()).unwrap();
    let token = mini
        .blocks
        .iter()
        .find(|block| block.text.contains("MINIFIED_INDEMNIFY_TOKEN"))
        .unwrap();
    match &token.locator {
        Locator::Html {
            byte_start: Some(start),
            byte_end: Some(end),
            ..
        } => {
            let bytes = fs::read(root.join("mini.html")).unwrap();
            let slice = std::str::from_utf8(&bytes[*start as usize..*end as usize]).unwrap();
            assert!(slice.contains("MINIFIED_INDEMNIFY_TOKEN"), "{slice}");
        }
        other => panic!("{other:?}"),
    }

    let guide = extract(root.join("guide.md"), &ExtractOptions::default()).unwrap();
    let md = guide
        .blocks
        .iter()
        .find(|block| block.text.contains("forty dollars"))
        .unwrap();
    match &md.locator {
        Locator::Markdown { heading_path, .. } => {
            assert_eq!(
                heading_path,
                &vec!["Policies".to_string(), "Liability".to_string()]
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn search_maps_hits_and_drops_secrets() {
    let root = temp_corpus();
    let index = index_at(&root, 2);

    let hundred = search(&index, "hundred dollars");
    let hit = hundred
        .hits
        .iter()
        .find(|hit| hit.path == "agreement.pdf")
        .expect("pdf hit");
    match &hit.locator {
        Locator::Pdf {
            page, line_start, ..
        } => {
            assert_eq!(*page, 1);
            assert_eq!(*line_start, 3);
        }
        other => panic!("{other:?}"),
    }
    assert!(hit.snippet.contains("hundred"));
    assert!(hit.highlights.iter().any(|(start, end)| {
        hit.snippet
            .chars()
            .skip(*start)
            .take(end - start)
            .collect::<String>()
            .to_lowercase()
            .contains("hundred")
    }));
    assert!(hundred
        .query_terms
        .iter()
        .any(|term| "hundred".starts_with(term.as_str())));
    assert!(hundred
        .query_terms
        .iter()
        .any(|term| "dollars".starts_with(term.as_str()) || term.starts_with("dollar")));

    assert!(paths(&index, "LEFT COLUMN")
        .iter()
        .any(|path| path == "agreement.pdf"));
    assert!(paths(&index, "RIGHT COLUMN")
        .iter()
        .any(|path| path == "agreement.pdf"));
    assert_eq!(paths(&index, "DOTENV_SECRET_MARKER"), Vec::<String>::new());
    assert!(paths(&index, "KEEPENV_MARKER")
        .iter()
        .any(|path| path == ".env.keep"));
    assert_eq!(
        paths(&index, "DELETION_MARKER_SHOULD_NOT_INDEX"),
        Vec::<String>::new()
    );
    assert_eq!(
        paths(&index, "COMMENT_MARKER_SHOULD_NOT_INDEX"),
        Vec::<String>::new()
    );
    assert!(paths(&index, "INSERTED_VISIBLE_TEXT")
        .iter()
        .any(|path| path == "contract.docx"));
    assert_eq!(paths(&index, "SCRIPT_MARKER"), Vec::<String>::new());
    assert_eq!(paths(&index, "ARCHIVE_INNER_MARKER"), Vec::<String>::new());
    assert_eq!(paths(&index, "KEYNOTE_BODY_TEXT"), Vec::<String>::new());
    assert_eq!(paths(&index, "XLSX_CELL_MARKER"), Vec::<String>::new());
    assert_eq!(paths(&index, "SKIPME_MARKER"), Vec::<String>::new());
    assert_eq!(paths(&index, "GITIGNORED_MARKER"), Vec::<String>::new());
    assert!(paths(&index, "MISLABELED_PDF_TEXT")
        .iter()
        .any(|path| path == "mislabeled.txt"));
    let html_hit = search(&index, "MISLABELED_HTML_DOC");
    assert_eq!(html_hit.hits[0].path, "report.doc");
    assert_eq!(html_hit.hits[0].doc_type, "html");
    assert!(paths(&index, "fiscal")
        .iter()
        .any(|path| path == "unicode.txt"));
    assert!(paths(&index, "café")
        .iter()
        .any(|path| path == "unicode.txt"));

    let report = index.status().unwrap();
    assert!(report.skip_counts.contains_key("ignored_secret"));
    assert!(report.skip_counts.contains_key("legacy_unsupported"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn thread_count_does_not_change_scores() {
    let left = temp_corpus();
    let right = temp_corpus();
    let a = index_at(&left, 1);
    let b = index_at(&right, 4);
    let left_hits = search(&a, "indemnification");
    let right_hits = search(&b, "indemnification");
    let sig = |response: knowwise_core::SearchResponse| {
        response
            .hits
            .into_iter()
            .map(|hit| (hit.path, hit.score.to_bits(), hit.locator))
            .collect::<Vec<_>>()
    };
    assert_eq!(sig(left_hits), sig(right_hits));
    let _ = fs::remove_dir_all(&left);
    let _ = fs::remove_dir_all(&right);
}

#[test]
fn refresh_reports_fresh_stale_and_disabled() {
    let root = temp_corpus();
    let index = index_at(&root, 1);
    let mut request = SearchRequest::new("indemnification");
    let mut fresh = index.search(&request).unwrap();
    // A copied tree can have its mtimes revised once after the index is
    // written (this happens on the macOS CI runner). That first search
    // refreshes. The following search is the one that must be quiet.
    if fresh.refresh.status == RefreshStatus::Refreshed {
        fresh = index.search(&request).unwrap();
    }
    assert_eq!(fresh.refresh.status, RefreshStatus::NotNeeded);
    assert_eq!(fresh.stale, Some(false));

    fs::write(
        root.join("readme.txt"),
        "indemnification was edited just now\n",
    )
    .unwrap();
    request.refresh = RefreshMode::Auto {
        timeout: Duration::from_secs(10),
    };
    let refreshed = index.search(&request).unwrap();
    assert_eq!(refreshed.refresh.status, RefreshStatus::Refreshed);
    assert_eq!(refreshed.stale, Some(false));
    assert!(refreshed
        .hits
        .iter()
        .any(|hit| hit.snippet.contains("edited just now")));

    fs::write(root.join("readme.txt"), "indemnification changed again\n").unwrap();
    request.refresh = RefreshMode::Auto {
        timeout: Duration::from_secs(0),
    };
    let partial = index.search(&request).unwrap();
    assert_eq!(partial.refresh.status, RefreshStatus::Partial);
    assert_eq!(partial.stale, Some(true));

    request.refresh = RefreshMode::Disabled;
    let disabled = index.search(&request).unwrap();
    assert_eq!(disabled.refresh.status, RefreshStatus::Disabled);
    assert_eq!(disabled.stale, None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn incremental_rename_and_delete() {
    let root = temp_corpus();
    let index = index_at(&root, 1);
    fs::rename(root.join("readme.txt"), root.join("renamed.txt")).unwrap();
    let report = index.update(&UpdateOptions::default()).unwrap();
    assert!(report.files_indexed >= 1);
    assert!(paths(&index, "plain text")
        .iter()
        .any(|path| path == "renamed.txt"));
    assert!(!paths(&index, "plain text")
        .iter()
        .any(|path| path == "readme.txt"));
    fs::remove_file(root.join("renamed.txt")).unwrap();
    index.update(&UpdateOptions::default()).unwrap();
    assert!(!paths(&index, "plain text")
        .iter()
        .any(|path| path == "renamed.txt"));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn refresh_skips_a_held_lock_and_a_readonly_dir() {
    let root = temp_corpus();
    let index = index_at(&root, 1);
    let lock_path = root.join(".knowwise").join("lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    lock.try_lock().unwrap();
    let mut request = SearchRequest::new("indemnification");
    request.refresh = RefreshMode::Auto {
        timeout: Duration::from_millis(300),
    };
    fs::write(root.join("readme.txt"), "indemnification while locked\n").unwrap();
    let locked = index.search(&request).unwrap();
    assert_eq!(locked.refresh.status, RefreshStatus::SkippedLocked);
    drop(lock);

    use std::os::unix::fs::PermissionsExt;
    let index_dir = root.join(".knowwise");
    fs::set_permissions(&index_dir, fs::Permissions::from_mode(0o555)).unwrap();
    // Root (as in many containers) can write a 0555 directory, so there is no
    // read-only state to observe. Skip that half instead of failing.
    let probe = index_dir.join("probe-write");
    if fs::write(&probe, b"x").is_ok() {
        let _ = fs::remove_file(&probe);
        fs::set_permissions(&index_dir, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipping the read-only half: this user can write a 0555 directory");
        let _ = fs::remove_dir_all(&root);
        return;
    }
    fs::write(root.join("readme.txt"), "indemnification while readonly\n").unwrap();
    let readonly = index.search(&request).unwrap();
    assert_eq!(readonly.refresh.status, RefreshStatus::SkippedReadonly);
    fs::set_permissions(&index_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let _ = fs::remove_dir_all(&root);
}
