//! Regression tests: stored text round trips, refresh
//! keeps `up` options, partial updates stay consistent, older formats rebuild,
//! and untrusted paths stay inside the root.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use knowwise_core::{
    CatRef, Error, Index, IndexLocation, IndexOptions, Locator, LocatorSpec, ReasonCode,
    RefreshMode, RefreshStatus, SearchRequest, UpdateOptions,
};

fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kw-reg-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Canonical, so comparisons with Index::root() hold on macOS (/private/var).
    fs::canonicalize(&dir).unwrap()
}

fn build(root: &Path, opts: UpdateOptions) -> Index {
    let index = Index::create(root, IndexOptions::default()).unwrap();
    index.update(&opts).unwrap();
    index
}

fn search_disabled(index: &Index, query: &str) -> knowwise_core::SearchResponse {
    let mut request = SearchRequest::new(query);
    request.refresh = RefreshMode::Disabled;
    request.limit = 50;
    index.search(&request).unwrap()
}

fn search_refresh(index: &Index, query: &str) -> knowwise_core::SearchResponse {
    let mut request = SearchRequest::new(query);
    request.refresh = RefreshMode::Auto {
        timeout: Duration::from_secs(30),
    };
    request.limit = 50;
    index.search(&request).unwrap()
}

/// Bump a file's mtime well past the stored one so a coarse clock cannot hide the edit.
fn write_later(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(later).unwrap();
}

#[test]
fn cat_round_trips_hits_and_paths() {
    let root = temp_dir("cat");
    fs::write(
        root.join("notes.txt"),
        "The aggregate liability cap is one hundred dollars.\n",
    )
    .unwrap();
    fs::write(
        root.join("guide.md"),
        "# Setup\n\nInstall the widget first.\n",
    )
    .unwrap();
    let index = build(&root, UpdateOptions::default());

    let hits = search_disabled(&index, "liability");
    let hit = &hits.hits[0];
    let prefix = hit
        .hit_id
        .strip_prefix("h_")
        .unwrap()
        .split(':')
        .next()
        .unwrap();
    assert_eq!(prefix.len(), 16, "hit ids carry 64 bits: {}", hit.hit_id);

    let by_hit = index.cat(&CatRef::HitId(hit.hit_id.clone()), 0).unwrap();
    assert!(
        by_hit.markdown.contains("liability cap"),
        "{}",
        by_hit.markdown
    );
    let by_path = index.cat(&CatRef::Path("notes.txt".into()), 0).unwrap();
    assert!(by_path.markdown.contains("one hundred dollars"));
    let located = index
        .cat(
            &CatRef::Located {
                path: "guide.md".into(),
                spec: LocatorSpec::Line(3),
            },
            0,
        )
        .unwrap();
    assert!(located.markdown.contains("widget"), "{}", located.markdown);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cat_nested_symbol_uses_the_method_chunk() {
    let root = temp_dir("cat-symbol");
    fs::write(
        root.join("app.py"),
        "class Query:\n    def add_q(self, q):\n        return q\n    def unrelated(self):\n        return 7\n",
    )
    .unwrap();
    let index = build(&root, UpdateOptions::default());
    let result = index
        .cat(
            &CatRef::Symbol {
                path: "app.py".into(),
                symbol: "Query.add_q".into(),
            },
            0,
        )
        .unwrap();
    assert!(
        matches!(result.locator, Locator::Code { symbol_path, .. } if symbol_path == "Query.add_q")
    );
    assert!(result.markdown.contains("def add_q"));
    drop(index);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn refresh_keeps_the_options_up_was_given() {
    let root = temp_dir("opts");
    fs::write(
        root.join("small.txt"),
        "keep this small file about otters\n",
    )
    .unwrap();
    fs::write(root.join("big.txt"), "otters ".repeat(400)).unwrap();
    fs::write(root.join(".hidden.txt"), "hidden notes about otters\n").unwrap();
    let opts = UpdateOptions {
        max_file_size: 1000,
        hidden: true,
        ..UpdateOptions::default()
    };
    let index = build(&root, opts);
    let before: Vec<String> = search_disabled(&index, "otters")
        .hits
        .into_iter()
        .map(|h| h.path)
        .collect();
    assert!(before.contains(&".hidden.txt".to_string()), "{before:?}");
    assert!(!before.contains(&"big.txt".to_string()), "{before:?}");

    write_later(&root.join("small.txt"), "changed small file about otters\n");
    let response = search_refresh(&index, "otters");
    assert_eq!(response.refresh.status, RefreshStatus::Refreshed);
    assert_eq!(response.refresh.files_changed, 1, "{:?}", response.refresh);
    assert_eq!(response.refresh.files_added, 0, "{:?}", response.refresh);

    let status = index.status().unwrap();
    assert!(
        !status.last_run.unwrap().rebuilt,
        "refresh must not rebuild"
    );
    let saved = index.saved_options();
    assert_eq!(saved.max_file_size, 1000);
    assert!(saved.hidden);
    let after: Vec<String> = response.hits.into_iter().map(|h| h.path).collect();
    assert!(after.contains(&".hidden.txt".to_string()), "{after:?}");
    assert!(!after.contains(&"big.txt".to_string()), "{after:?}");
    assert!(!index.freshness().unwrap().stale);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_update_past_its_deadline_defers_and_stays_consistent() {
    let root = temp_dir("deadline");
    fs::write(root.join("a.txt"), "original walrus text\n").unwrap();
    let index = build(&root, UpdateOptions::default());

    write_later(&root.join("a.txt"), "replacement narwhal text\n");
    let expired = UpdateOptions {
        deadline: Some(Instant::now()),
        ..index.saved_options()
    };
    index.update(&expired).unwrap();
    // Nothing was extracted, so the old version is still the indexed one and
    // the tree still reads as stale, to be picked up next time.
    assert!(index.freshness().unwrap().stale);
    let old = search_disabled(&index, "walrus");
    assert_eq!(old.hits.len(), 1);
    let cat = index
        .cat(&CatRef::HitId(old.hits[0].hit_id.clone()), 0)
        .unwrap();
    assert!(cat.markdown.contains("walrus"));

    index.update(&index.saved_options()).unwrap();
    assert!(search_disabled(&index, "walrus").hits.is_empty());
    assert_eq!(search_disabled(&index, "narwhal").hits.len(), 1);
    assert!(!index.freshness().unwrap().stale);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_file_that_starts_failing_loses_its_old_chunks() {
    let root = temp_dir("fail");
    fs::write(root.join("doc.txt"), "unique pelican phrase\n").unwrap();
    let index = build(&root, UpdateOptions::default());
    assert_eq!(search_disabled(&index, "pelican").hits.len(), 1);
    // Same path, now a broken PDF: extraction fails.
    write_later(
        &root.join("doc.txt"),
        "%PDF-1.7\nnot really a pdf pelican\n",
    );
    index.update(&index.saved_options()).unwrap();
    assert!(search_disabled(&index, "pelican").hits.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cat_accepts_hash_in_filename_with_or_without_a_locator() {
    let root = temp_dir("cat-hash-path");
    fs::write(
        root.join("meeting #1.md"),
        "# Meeting\n\nDecision about indexing.\n",
    )
    .unwrap();
    let index = build(&root, UpdateOptions::default());

    for reference in ["meeting #1.md", "meeting #1.md#line=3"] {
        let result = index.cat(&CatRef::parse(reference).unwrap(), 0).unwrap();
        assert_eq!(result.path, "meeting #1.md");
        assert!(result.markdown.contains("Decision about indexing."));
    }
    drop(index);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn narrowed_locators_skip_blank_lines() {
    let root = temp_dir("lines");
    fs::write(root.join("g.txt"), "alpha\n\nbeta\n\ngamma\n").unwrap();
    let index = build(&root, UpdateOptions::default());
    let hit = &search_disabled(&index, "gamma").hits[0];
    assert_eq!(
        hit.locator,
        Locator::Text {
            line_start: 5,
            line_end: 5
        }
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn small_blocks_pack_up_to_512_tokens() {
    let root = temp_dir("pack");
    let body: String = (0..40)
        .map(|i| format!("line {i} has five words\n"))
        .collect();
    fs::write(root.join("many.txt"), body).unwrap();
    let index = build(&root, UpdateOptions::default());
    assert_eq!(index.status().unwrap().chunks, 1);
    let hit = &search_disabled(&index, "39").hits[0];
    assert_eq!(
        hit.locator,
        Locator::Text {
            line_start: 40,
            line_end: 40
        }
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_older_format_requires_an_explicit_rebuild() {
    let root = temp_dir("oldfmt");
    fs::write(root.join("a.txt"), "heron facts\n").unwrap();
    drop(build(&root, UpdateOptions::default()));
    let version = root.join(".knowwise").join("VERSION");
    let text = fs::read_to_string(&version).unwrap();
    let old = text.replacen(
        &format!("knowwise-index {}", knowwise_core::INDEX_FORMAT),
        "knowwise-index 1",
        1,
    );
    fs::write(&version, old).unwrap();

    let index = Index::open(IndexLocation::Dir(root.join(".knowwise"))).unwrap();
    let mut request = SearchRequest::new("heron");
    request.refresh = RefreshMode::Disabled;
    let err = index.search(&request).unwrap_err();
    match err {
        Error::IncompatibleIndex { reason } => {
            assert!(reason.contains("older KnowWise"), "{reason}");
            assert!(reason.contains("format 1"), "{reason}");
            assert!(reason.contains("knowwise up --rebuild"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    let refused = index.update(&UpdateOptions::default()).unwrap_err();
    assert!(matches!(refused, Error::IncompatibleIndex { .. }));
    let report = index
        .update(&UpdateOptions {
            rebuild: true,
            ..UpdateOptions::default()
        })
        .unwrap();
    assert!(report.rebuilt);
    assert_eq!(search_disabled(&index, "heron").hits.len(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_discovered_index_uses_its_parent_not_root_json() {
    let root = temp_dir("rootjson");
    let elsewhere = temp_dir("rootjson-elsewhere");
    fs::write(root.join("a.txt"), "ibis\n").unwrap();
    drop(build(&root, UpdateOptions::default()));
    let forged = serde_json::json!({ "root": elsewhere.display().to_string() });
    fs::write(root.join(".knowwise").join("root.json"), forged.to_string()).unwrap();
    let index = Index::open(IndexLocation::Discover {
        start: root.join("a.txt"),
    })
    .unwrap();
    assert_eq!(index.root(), root.as_path());
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&elsewhere);
}

#[test]
fn index_dir_refuses_foreign_directories() {
    let root = temp_dir("idxdir");
    fs::write(root.join("a.txt"), "crane\n").unwrap();
    let foreign = temp_dir("idxdir-foreign");
    fs::write(foreign.join(".gitignore"), "keep me\n").unwrap();
    let err = Index::create(&root, IndexOptions::default().index_dir(&foreign));
    assert!(matches!(err, Err(Error::InvalidRequest { .. })));
    assert_eq!(
        fs::read_to_string(foreign.join(".gitignore")).unwrap(),
        "keep me\n"
    );
    let err = Index::create(&root, IndexOptions::default().index_dir(&root));
    assert!(matches!(err, Err(Error::InvalidRequest { .. })));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&foreign);
}

#[test]
fn secrets_match_case_insensitively_and_through_parent_directories() {
    let root = temp_dir("secrets");
    fs::write(
        root.join("SERVER.KEY"),
        "-----BEGIN PRIVATE KEY----- osprey\n",
    )
    .unwrap();
    fs::create_dir_all(root.join(".env")).unwrap();
    fs::write(root.join(".env").join("notes.txt"), "osprey token\n").unwrap();
    fs::write(root.join("plain.txt"), "osprey sighting\n").unwrap();
    let index = Index::create(&root, IndexOptions::default()).unwrap();
    let report = index
        .update(&UpdateOptions {
            hidden: true,
            ..UpdateOptions::default()
        })
        .unwrap();
    let secrets: Vec<&str> = report
        .outcomes
        .iter()
        .filter(|o| o.reason == ReasonCode::IgnoredSecret)
        .map(|o| o.path.as_str())
        .collect();
    assert!(secrets.contains(&"SERVER.KEY"), "{secrets:?}");
    assert!(secrets.contains(&".env/notes.txt"), "{secrets:?}");
    let found: Vec<String> = search_disabled(&index, "osprey")
        .hits
        .into_iter()
        .map(|h| h.path)
        .collect();
    assert_eq!(found, vec!["plain.txt".to_string()]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn extract_file_stays_inside_the_root() {
    let root = temp_dir("confine");
    let outside = temp_dir("confine-outside");
    fs::write(outside.join("secret.txt"), "outside data\n").unwrap();
    fs::write(root.join("ok.txt"), "inside data\n").unwrap();
    fs::write(root.join(".env"), "TOKEN=1\n").unwrap();
    fs::create_dir_all(root.join("node_modules").join("pkg")).unwrap();
    fs::write(root.join("node_modules").join("pkg").join("x.txt"), "dep\n").unwrap();
    let index = build(&root, UpdateOptions::default());

    let doc = index.extract_file("ok.txt").unwrap();
    assert!(doc.blocks.iter().any(|b| b.text.contains("inside data")));

    let refused = |path: &str| {
        assert!(
            matches!(index.extract_file(path), Err(Error::InvalidRequest { .. })),
            "{path} should be refused"
        );
    };
    refused(outside.join("secret.txt").to_str().unwrap());
    refused(&format!(
        "../{}/secret.txt",
        outside.file_name().unwrap().to_str().unwrap()
    ));
    refused(".env");
    refused("node_modules/pkg/x.txt");
    refused(".knowwise/VERSION");
    refused(".");
    refused("missing.txt");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
        refused("link.txt");
    }
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[cfg(unix)]
#[test]
fn followed_symlinks_outside_the_root_are_pruned() {
    let root = temp_dir("prune");
    let outside = temp_dir("prune-outside");
    fs::write(outside.join("far.txt"), "faraway egret\n").unwrap();
    fs::write(root.join("near.txt"), "nearby egret\n").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("away")).unwrap();
    let index = Index::create(&root, IndexOptions::default()).unwrap();
    let report = index
        .update(&UpdateOptions {
            follow_symlinks: true,
            ..UpdateOptions::default()
        })
        .unwrap();
    assert!(report
        .outcomes
        .iter()
        .any(|o| o.path == "away" && o.reason == ReasonCode::OutsideRoot));
    let found: Vec<String> = search_disabled(&index, "egret")
        .hits
        .into_iter()
        .map(|h| h.path)
        .collect();
    assert_eq!(found, vec!["near.txt".to_string()]);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_is_a_permission_failure() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_dir("perm");
    let locked = root.join("locked.txt");
    fs::write(&locked, "cormorant\n").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&locked).is_ok() {
        eprintln!("skipping: this user can read a mode-000 file");
        let _ = fs::remove_dir_all(&root);
        return;
    }
    let index = Index::create(&root, IndexOptions::default()).unwrap();
    let report = index.update(&UpdateOptions::default()).unwrap();
    assert!(report
        .outcomes
        .iter()
        .any(|o| o.path == "locked.txt" && o.reason == ReasonCode::PermissionDenied));
    assert_eq!(report.files_failed, 1);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn outline_decodes_both_utf16_byte_orders_like_indexing() {
    let root = temp_dir("outline-utf16");
    let source = "# fixture\ndef marker():\n    return 7\n";
    for (path, bom, little_endian) in [
        ("little.py", [0xff, 0xfe], true),
        ("big.py", [0xfe, 0xff], false),
    ] {
        let mut bytes = bom.to_vec();
        for unit in source.encode_utf16() {
            bytes.extend(if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        fs::write(root.join(path), bytes).unwrap();
    }
    let index = build(&root, UpdateOptions::default());
    let found = index.find_symbol("marker", None, None, &[]).unwrap();
    assert_eq!(found.hits.len(), 2);
    for hit in found.hits {
        let outline = index.outline(&hit.path).unwrap();
        assert_eq!(outline.symbols.len(), 1, "{}", hit.path);
        assert_eq!(outline.symbols[0].name, "marker");
        assert_eq!(outline.symbols[0].line_start, hit.line_start);
    }
    drop(index);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn snippets_contain_a_match_deep_in_a_chunk() {
    let root = temp_dir("snippet");
    let body = format!(
        "{} the liability clause applies here\n",
        "filler ".repeat(80)
    );
    fs::write(root.join("long.txt"), body).unwrap();
    let index = build(&root, UpdateOptions::default());
    let hit = &search_disabled(&index, "liability").hits[0];
    assert!(hit.snippet.contains("liability"), "{}", hit.snippet);
    assert_eq!(hit.highlights.len(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn type_and_path_filters_run_inside_the_query_without_changing_scores() {
    let root = temp_dir("filters");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs").join("a.md"),
        "# Plan\n\nbudget review notes\n",
    )
    .unwrap();
    fs::write(root.join("b.txt"), "budget review for the quarter\n").unwrap();
    fs::write(root.join("c.txt"), "unrelated text\n").unwrap();
    let index = build(&root, UpdateOptions::default());
    let all = search_disabled(&index, "budget");
    assert_eq!(all.total_hits, 2);

    let mut request = SearchRequest::new("budget");
    request.refresh = RefreshMode::Disabled;
    request.types = vec![knowwise_core::DocType::Text];
    let typed = index.search(&request).unwrap();
    assert_eq!(typed.total_hits, 1);
    assert_eq!(typed.hits[0].path, "b.txt");
    let unfiltered = all.hits.iter().find(|h| h.path == "b.txt").unwrap();
    assert_eq!(typed.hits[0].score, unfiltered.score);

    let mut request = SearchRequest::new("budget");
    request.refresh = RefreshMode::Disabled;
    request.path_globs = vec!["docs/*".into()];
    let globbed = index.search(&request).unwrap();
    assert_eq!(globbed.total_hits, 1);
    assert_eq!(globbed.hits[0].path, "docs/a.md");

    request.path_globs = vec!["nothing/*".into()];
    assert_eq!(index.search(&request).unwrap().total_hits, 0);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn many_incremental_updates_keep_search_correct() {
    let root = temp_dir("segments");
    for i in 0..5 {
        fs::write(
            root.join(format!("f{i}.txt")),
            format!("file {i} mentions kestrel\n"),
        )
        .unwrap();
    }
    let index = build(&root, UpdateOptions::default());
    for round in 0..12 {
        write_later(
            &root.join(format!("f{}.txt", round % 5)),
            &format!("round {round} kestrel update\n"),
        );
        index.update(&index.saved_options()).unwrap();
    }
    let hits = search_disabled(&index, "kestrel");
    assert_eq!(hits.total_hits, 5);
    assert_eq!(search_disabled(&index, "round").total_hits, 5);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_cancelled_update_is_exit_130() {
    let root = temp_dir("cancel");
    fs::write(root.join("a.txt"), "albatross\n").unwrap();
    let index = Index::create(&root, IndexOptions::default()).unwrap();
    let opts = UpdateOptions::default();
    opts.cancel.cancel();
    let err = index.update(&opts).unwrap_err();
    assert!(matches!(err, Error::Cancelled));
    assert_eq!(err.code(), 130);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn find_applies_symbol_kind_before_limiting_results() {
    let root = temp_dir("find-kind");
    for ordinal in 0..60 {
        fs::write(
            root.join(format!("widget_{ordinal}.py")),
            "def Widget():\n    return None\n",
        )
        .unwrap();
    }
    fs::write(root.join("model.py"), "class Widget:\n    pass\n").unwrap();
    let index = build(&root, UpdateOptions::default());

    let found = index
        .find_symbol("Widget", Some("CLASS"), Some("python"), &[])
        .unwrap();
    assert_eq!(found.hits.len(), 1);
    assert_eq!(found.hits[0].path, "model.py");
    assert_eq!(found.hits[0].kind, "class");

    drop(index);
    fs::remove_dir_all(root).unwrap();
}

fn assert_named_definition(index: &Index, path: &str, name: &str, kind: &str, start: u32) {
    let found = index
        .find_symbol(name, Some(kind), Some("python"), &[])
        .unwrap();
    assert_eq!(found.hits.len(), 1, "{name}: {:?}", found.hits);
    assert_eq!(found.hits[0].symbol, name);
    assert_eq!(found.hits[0].line_start, start);
    let search = search_disabled(index, name);
    let hit = search
        .hits
        .iter()
        .find(|hit| hit.path == path && hit.symbol.as_deref() == Some(name))
        .unwrap();
    let by_hit = index.cat(&CatRef::HitId(hit.hit_id.clone()), 0).unwrap();
    let by_name = index
        .cat(
            &CatRef::Symbol {
                path: path.into(),
                symbol: name.into(),
            },
            0,
        )
        .unwrap();
    assert_eq!(by_hit.locator, by_name.locator);
    assert!(
        matches!(by_name.locator, Locator::Code { symbol_path, line_start, .. } if symbol_path == name && line_start == start)
    );
}

#[test]
fn tiny_functions_keep_their_own_find_and_cat_identities() {
    let root = temp_dir("tiny-functions");
    fs::write(
        root.join("app.py"),
        "def first():\n    return 1\n\ndef second():\n    return 2\n",
    )
    .unwrap();
    fs::write(root.join("notes.txt"), "Adjacent prose stays searchable.\n").unwrap();
    let index = build(&root, UpdateOptions::default());
    let outline = index.outline("app.py").unwrap();
    assert_eq!(
        outline
            .symbols
            .iter()
            .map(|symbol| symbol.symbol.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert_named_definition(&index, "app.py", "second", "function", 4);
    assert_named_definition(&index, "app.py", "first", "function", 1);
    let cat = index
        .cat(
            &CatRef::Symbol {
                path: "app.py".into(),
                symbol: "second".into(),
            },
            0,
        )
        .unwrap();
    assert!(cat.markdown.contains("def second"));
    assert!(!cat.markdown.contains("def first"));
    assert_eq!(
        search_disabled(&index, "searchable").hits[0].path,
        "notes.txt"
    );
    drop(index);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn tiny_methods_keep_identity_and_existing_kind_language_filters() {
    let root = temp_dir("tiny-methods");
    fs::write(root.join("app.py"), "class Example:\n    def first(self):\n        return 1\n    def second(self):\n        return 2\n").unwrap();
    let index = build(&root, UpdateOptions::default());
    assert_named_definition(&index, "app.py", "Example.second", "method", 4);
    assert_named_definition(&index, "app.py", "Example.first", "method", 2);
    assert_eq!(
        index
            .find_symbol("Example", Some("class"), Some("python"), &[])
            .unwrap()
            .hits
            .len(),
        1
    );
    assert!(index
        .find_symbol("second", Some("function"), Some("python"), &[])
        .unwrap()
        .hits
        .is_empty());
    assert!(index
        .find_symbol("second", Some("method"), Some("rust"), &[])
        .unwrap()
        .hits
        .is_empty());
    drop(index);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn repeated_definition_names_keep_separate_source_spans() {
    let root = temp_dir("repeated-definitions");
    fs::write(
        root.join("app.py"),
        "def repeat():\n    return 1\n\ndef repeat():\n    return 2\n",
    )
    .unwrap();
    let index = build(&root, UpdateOptions::default());
    let found = index
        .find_symbol("repeat", Some("function"), Some("python"), &[])
        .unwrap();
    let mut starts: Vec<_> = found.hits.iter().map(|hit| hit.line_start).collect();
    starts.sort_unstable();
    assert_eq!(starts, [1, 4]);
    let mut cat_starts = Vec::new();
    for hit in search_disabled(&index, "repeat").hits {
        let cat = index.cat(&CatRef::HitId(hit.hit_id), 0).unwrap();
        if let Locator::Code { line_start, .. } = cat.locator {
            cat_starts.push(line_start);
        }
    }
    cat_starts.sort_unstable();
    assert_eq!(cat_starts, [1, 4]);
    drop(index);
    fs::remove_dir_all(root).unwrap();
}

fn custom_symbol_index(root: &Path) -> Index {
    fs::write(
        root.join("app.py"),
        "def first():\n    return 1\n\ndef second():\n    return 2\n",
    )
    .unwrap();
    fs::write(root.join(".hidden.txt"), "hidden marker text\n").unwrap();
    let index = Index::create(
        root,
        IndexOptions {
            index_dir: Some(root.join("custom-index")),
            ..IndexOptions::default()
        },
    )
    .unwrap();
    index
        .update(&UpdateOptions {
            max_file_size: 2048,
            types: Some(vec![knowwise_core::DocType::Text]),
            include_comments: true,
            hidden: true,
            ..UpdateOptions::default()
        })
        .unwrap();
    index
}

#[test]
fn reopening_a_healthy_custom_index_keeps_its_fingerprint_and_scope() {
    let root = temp_dir("custom-symbol-options");
    let index = custom_symbol_index(&root);
    let directory = index.index_dir().to_path_buf();
    let version = fs::read(directory.join("VERSION")).unwrap();
    drop(index);
    let reopened = Index::open(IndexLocation::Dir(directory.clone())).unwrap();
    assert_eq!(reopened.root(), root);
    assert_eq!(reopened.index_dir(), directory);
    assert_eq!(
        reopened
            .find_symbol("first", Some("function"), Some("python"), &[])
            .unwrap()
            .hits
            .len(),
        1
    );
    assert_eq!(
        search_disabled(&reopened, "hidden marker").hits[0].path,
        ".hidden.txt"
    );
    assert_eq!(fs::read(directory.join("VERSION")).unwrap(), version);
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn layout_fingerprint_drift_refuses_reads_until_existing_rebuild_policy_runs() {
    let root = temp_dir("symbol-layout-drift");
    let index = custom_symbol_index(&root);
    let directory = index.index_dir().to_path_buf();
    let options = fs::read(directory.join("options.json")).unwrap();
    drop(index);
    let prior = fs::read_to_string(directory.join("VERSION")).unwrap();
    let drift = prior
        .lines()
        .map(|line| {
            if line.starts_with("schema ") {
                format!("schema {}", "0".repeat(64))
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(directory.join("VERSION"), &drift).unwrap();
    let sentinel = directory.join("text/layout-sentinel");
    fs::write(&sentinel, b"keep old layout").unwrap();
    let reopened = Index::open(IndexLocation::Dir(directory.clone())).unwrap();
    assert!(matches!(
        reopened.find_symbol("first", None, None, &[]),
        Err(Error::IncompatibleIndex { .. })
    ));
    assert!(matches!(
        reopened.cat(&CatRef::Path("app.py".into()), 0),
        Err(Error::IncompatibleIndex { .. })
    ));
    assert_eq!(
        fs::read_to_string(directory.join("VERSION")).unwrap(),
        drift
    );
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep old layout");
    let mut opts = reopened.saved_options();
    opts.no_auto_rebuild = true;
    assert!(matches!(
        reopened.update(&opts),
        Err(Error::IncompatibleIndex { .. })
    ));
    assert_eq!(
        fs::read_to_string(directory.join("VERSION")).unwrap(),
        drift
    );
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep old layout");
    assert_eq!(fs::read(directory.join("options.json")).unwrap(), options);
    opts.no_auto_rebuild = false;
    assert!(reopened.update(&opts).unwrap().rebuilt);
    assert!(!sentinel.exists());
    assert_eq!(fs::read(directory.join("options.json")).unwrap(), options);
    assert_named_definition(&reopened, "app.py", "second", "function", 4);
    assert_eq!(
        search_disabled(&reopened, "hidden marker").hits[0].path,
        ".hidden.txt"
    );
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}
