//! Index lifecycle: create, update, refresh, search, cat.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, BoostQuery, Occur, Query, TermQuery};
use tantivy::schema::{
    IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions, Value, INDEXED,
    STORED, STRING,
};
use tantivy::{IndexReader, IndexWriter, TantivyDocument, Term};

use crate::chunk::{chunk_document, narrow_locator};
use crate::discover::{self, Candidate};
use crate::error::{Error, Result};
use crate::extract::{self, Extraction};
use crate::highlight::{line_term_hits, snippet_and_highlights};
use crate::model::*;
use crate::options::*;
use crate::sniff::{self, Detected};
use crate::store::{self, DocMeta, Manifest};
use crate::tokenize;

const HIT_CAP: usize = 10_000;
const BATCH: usize = 32;

struct Fields {
    body: tantivy::schema::Field,
    title: tantivy::schema::Field,
    path: tantivy::schema::Field,
    doc_id: tantivy::schema::Field,
    doc_type: tantivy::schema::Field,
    chunk_text: tantivy::schema::Field,
    locator: tantivy::schema::Field,
    chunk_ord: tantivy::schema::Field,
    text_line_start: tantivy::schema::Field,
    text_line_end: tantivy::schema::Field,
    block_start: tantivy::schema::Field,
    block_end: tantivy::schema::Field,
    best_effort: tantivy::schema::Field,
}

/// A KnowWise index. `Send + Sync`. The CLI and MCP server share one.
///
/// ```
/// # fn demo() -> knowwise_core::Result<()> {
/// let dir = std::env::temp_dir().join(format!("kw-doctest-{}", std::process::id()));
/// let _ = std::fs::remove_dir_all(&dir);
/// std::fs::create_dir_all(&dir)?;
/// std::fs::write(dir.join("notes.txt"), "The aggregate liability cap is one hundred dollars.\n")?;
/// let index = knowwise_core::Index::create(&dir, knowwise_core::IndexOptions::default())?;
/// let report = index.update(&knowwise_core::UpdateOptions::default())?;
/// assert!(report.files_indexed >= 1);
/// let mut req = knowwise_core::SearchRequest::new("liability cap");
/// req.refresh = knowwise_core::RefreshMode::Disabled;
/// let hits = index.search(&req)?;
/// assert!(!hits.hits.is_empty());
/// let cat = index.cat(&knowwise_core::CatRef::HitId(hits.hits[0].hit_id.clone()), 0)?;
/// assert!(cat.markdown.contains("liability"));
/// let _ = std::fs::remove_dir_all(&dir);
/// # Ok(())
/// # }
/// ```
pub struct Index {
    root: PathBuf,
    index_dir: PathBuf,
    tantivy: Mutex<Option<tantivy::Index>>,
    reader: Mutex<Option<IndexReader>>,
    fields: Fields,
}

impl Index {
    /// Create `<root>/.knowwise` (or `options.index_dir`) and an empty index.
    ///
    /// An existing compatible index is opened. A newer index format is an error.
    pub fn create(root: impl AsRef<Path>, options: IndexOptions) -> Result<Self> {
        let root =
            std::fs::canonicalize(root.as_ref()).unwrap_or_else(|_| root.as_ref().to_path_buf());
        if !root.is_dir() {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("not a directory: {}", root.display()),
            )));
        }
        let index_dir = options
            .index_dir
            .clone()
            .unwrap_or_else(|| root.join(".knowwise"));
        std::fs::create_dir_all(&index_dir)?;
        discover::restrict_dir(&index_dir);
        let _ = std::fs::write(index_dir.join(".gitignore"), "*\n");
        if discover::dir_is_world_readable(&index_dir) {
            tracing::warn!("index directory {} is world-readable", index_dir.display());
        }
        if let Some(msg) = discover::network_filesystem_warning(&index_dir) {
            tracing::warn!("{msg}");
        }
        if !index_dir.join(store::VERSION_NAME).is_file() {
            prepare_empty(&index_dir, &root, &UpdateOptions::default())?;
        }
        Self::open_dir(root, index_dir)
    }

    /// Open an existing index. Does not create one.
    pub fn open(location: IndexLocation) -> Result<Self> {
        match location {
            IndexLocation::Dir(dir) => {
                if !dir.join(store::VERSION_NAME).is_file() {
                    return Err(no_index(dir));
                }
                let root = store::read_root_json(&dir)?;
                Self::open_dir(root, dir)
            }
            IndexLocation::Discover { start } => {
                let start = if start.exists() {
                    std::fs::canonicalize(&start).unwrap_or(start)
                } else {
                    start
                };
                match discover_index(&start) {
                    Some(dir) => {
                        let root = store::read_root_json(&dir)?;
                        Self::open_dir(root, dir)
                    }
                    None => Err(no_index(start)),
                }
            }
        }
    }

    fn open_dir(root: PathBuf, index_dir: PathBuf) -> Result<Self> {
        let version = store::read_version(&index_dir)?;
        if version.format > INDEX_FORMAT {
            return Err(Error::IncompatibleIndex {
                reason: format!("index format {} is newer than this build", version.format),
            });
        }
        if version.format != INDEX_FORMAT || version.tokenizer != TOKENIZER_ID {
            return Err(Error::IncompatibleIndex {
                reason: format!(
                    "index format {} tokenizer {}",
                    version.format, version.tokenizer
                ),
            });
        }
        let tantivy_dir = index_dir.join("tantivy");
        std::fs::create_dir_all(&tantivy_dir)?;
        let index = if tantivy_dir.join("meta.json").is_file() {
            tantivy::Index::open_in_dir(&tantivy_dir).map_err(tv)?
        } else {
            tantivy::Index::create_in_dir(&tantivy_dir, build_schema()).map_err(tv)?
        };
        tokenize::register(&index);
        let fields = fields_of(index.schema());
        let reader = index.reader().map_err(tv)?;
        Ok(Self {
            root,
            index_dir,
            tantivy: Mutex::new(Some(index)),
            reader: Mutex::new(Some(reader)),
            fields,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn index_dir(&self) -> &Path {
        &self.index_dir
    }

    /// Incremental update (`knowwise up`).
    pub fn update(&self, opts: &UpdateOptions) -> Result<UpdateReport> {
        opts.cancel.check()?;
        let started = Instant::now();
        let writable = dir_writable(&self.index_dir);
        if !writable && !opts.dry_run {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "index directory is not writable",
            )));
        }
        let _lock = if opts.dry_run {
            None
        } else {
            Some(DirLock::acquire(
                &self.index_dir.join("lock"),
                opts.lock_timeout,
                opts.lock_failure,
            )?)
        };
        let mut opts = opts.clone();
        if opts.threads == 0 {
            opts.threads = 1;
        }
        let version = store::read_version(&self.index_dir).unwrap_or(store::VersionInfo {
            format: INDEX_FORMAT,
            tokenizer: TOKENIZER_ID.to_string(),
            fingerprint: String::new(),
        });
        let fingerprint = config_fingerprint(&opts);
        let mut rebuilt = false;
        if version.format > INDEX_FORMAT {
            return Err(Error::IncompatibleIndex {
                reason: format!("index format {} is newer than this build", version.format),
            });
        }
        if version.fingerprint != fingerprint || opts.rebuild || version.format != INDEX_FORMAT {
            if opts.no_auto_rebuild && !opts.rebuild {
                return Err(Error::IncompatibleIndex {
                    reason: "index config fingerprint does not match this invocation".into(),
                });
            }
            if !opts.dry_run {
                self.rebuild_storage(&opts)?;
                rebuilt = true;
            } else {
                rebuilt = true;
            }
        }
        let mut manifest = if rebuilt && !opts.dry_run {
            Manifest::default()
        } else {
            store::load_manifest(&self.index_dir).unwrap_or_default()
        };
        let walked = discover::walk(&self.root, Some(&self.index_dir), &opts);
        let mut report = empty_report(&self.root, &self.index_dir, rebuilt, opts.dry_run);
        for (path, msg) in &walked.errors {
            let reason = if msg.contains("symlink_loop") {
                ReasonCode::SymlinkLoop
            } else if msg.contains("outside_root") {
                ReasonCode::OutsideRoot
            } else if msg.contains("Permission") {
                ReasonCode::PermissionDenied
            } else {
                ReasonCode::IoError
            };
            push_outcome(&mut report, path, reason, Some(msg.clone()), None);
        }
        let mut live: HashMap<String, Candidate> = HashMap::new();
        for cand in walked.files {
            live.insert(cand.rel_path.clone(), cand);
        }
        report.files_seen = live.len() as u64 + walked.errors.len() as u64;

        let old_by_hash: HashMap<String, String> = manifest
            .docs
            .iter()
            .map(|(path, meta)| (meta.content_hash.clone(), path.clone()))
            .collect();

        let mut pending_delete: Vec<String> = manifest
            .docs
            .keys()
            .filter(|path| !live.contains_key(*path))
            .cloned()
            .collect();

        let mut to_add: Vec<Prepared> = Vec::new();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(opts.threads.max(1))
            .build()
            .map_err(|err| Error::internal(err.to_string()))?;

        let mut jobs: Vec<Candidate> = Vec::new();
        for cand in live.values() {
            if opts.cancel.is_cancelled() || deadline_hit(&opts) {
                break;
            }
            if cand.ignored_secret {
                push_outcome(
                    &mut report,
                    &cand.rel_path,
                    ReasonCode::IgnoredSecret,
                    None,
                    None,
                );
                continue;
            }
            if cand.size > opts.max_file_size {
                push_outcome(
                    &mut report,
                    &cand.rel_path,
                    ReasonCode::TooLarge,
                    Some(format!("{} bytes", cand.size)),
                    None,
                );
                continue;
            }
            if let Some(meta) = manifest.docs.get(&cand.rel_path) {
                if !opts.rebuild
                    && !cand.is_dir_package
                    && meta.size == cand.size
                    && meta.mtime_ns == cand.mtime_ns
                {
                    report.files_unchanged += 1;
                    bump_type(&mut report, &meta.doc_type, 0, 0, 0);
                    continue;
                }
            }
            jobs.push(cand.clone());
        }

        let extracted: Vec<(Candidate, std::result::Result<Prepared, FileFail>)> =
            pool.install(|| {
                jobs.par_iter()
                    .map(|cand| {
                        let prepared = prepare_file(cand, &opts, &old_by_hash, &self.index_dir);
                        (cand.clone(), prepared)
                    })
                    .collect()
            });

        for (cand, prepared) in extracted {
            match prepared {
                Ok(item) => {
                    if let Some(meta) = manifest.docs.get(&cand.rel_path) {
                        if meta.content_hash == item.meta.content_hash && !opts.rebuild {
                            if let Some(slot) = manifest.docs.get_mut(&cand.rel_path) {
                                slot.mtime_ns = item.meta.mtime_ns;
                                slot.size = item.meta.size;
                            }
                            report.files_unchanged += 1;
                            continue;
                        }
                    }
                    to_add.push(item);
                }
                Err(fail) => {
                    push_outcome(
                        &mut report,
                        &cand.rel_path,
                        fail.reason,
                        fail.detail,
                        fail.doc_type.clone(),
                    );
                    if !opts.dry_run {
                        manifest.docs.insert(
                            cand.rel_path.clone(),
                            store::DocMeta {
                                doc_id: content_id(&cand.rel_path),
                                content_hash: hash_candidate(&cand).unwrap_or_default(),
                                size: cand.size,
                                mtime_ns: cand.mtime_ns,
                                doc_type: fail.doc_type.unwrap_or_else(|| "text".into()),
                                chunks: 0,
                                best_effort: false,
                                title: String::new(),
                            },
                        );
                    }
                }
            }
        }

        to_add.sort_by(|a, b| a.meta_path.cmp(&b.meta_path));
        pending_delete.sort();

        if !opts.dry_run {
            self.commit_changes(&mut manifest, &pending_delete, &to_add, &opts)?;
        }

        for path in &pending_delete {
            manifest.docs.remove(path);
        }
        for item in &to_add {
            let reason = item.reason;
            let indexed = reason.is_success_index() && item.chunks > 0;
            if indexed {
                report.files_indexed += 1;
                report.chunks += item.chunks as u64;
                bump_type(&mut report, item.meta.doc_type.as_str(), 1, 0, 0);
            } else if reason.is_failure() {
                report.files_failed += 1;
                bump_type(&mut report, item.meta.doc_type.as_str(), 0, 0, 1);
            } else {
                report.files_skipped += 1;
                bump_type(&mut report, item.meta.doc_type.as_str(), 0, 1, 0);
            }
            if reason != ReasonCode::Ok && reason != ReasonCode::OkBestEffort {
                report.outcomes.push(FileOutcome {
                    path: item.meta_path.clone(),
                    reason,
                    detail: item.detail.clone(),
                    doc_type: Some(item.meta.doc_type.clone()),
                });
            }
            if !opts.dry_run {
                manifest
                    .docs
                    .insert(item.meta_path.clone(), item.meta.clone());
            }
        }
        report.took_ms = started.elapsed().as_secs_f64() * 1000.0;
        if !opts.dry_run {
            store::store_manifest(&self.index_dir, &manifest)?;
            store::write_version(&self.index_dir, &opts)?;
            store::write_config_mirror(&self.index_dir, &opts)?;
            store::write_last_run(&self.index_dir, &report)?;
            self.reload_reader()?;
        }
        if let Some(callback) = &opts.progress {
            callback(crate::model::ProgressEvent {
                files_done: report.files_indexed + report.files_skipped + report.files_failed,
                files_total: report.files_seen,
                path: String::new(),
                stage: "done",
            });
        }
        if opts.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(report)
    }

    /// Freshness from size and mtime. A same-size mtime change is confirmed with the content hash. Directory packages are hashed, because a directory mtime does not cover the files inside.
    pub fn freshness(&self) -> Result<FreshnessReport> {
        let mut manifest = store::load_manifest(&self.index_dir)?;
        let opts = UpdateOptions {
            threads: 1,
            ..UpdateOptions::default()
        };
        let walked = discover::walk(&self.root, Some(&self.index_dir), &opts);
        let mut added = 0u64;
        let mut changed = 0u64;
        let mut healed = false;
        let mut seen = std::collections::HashSet::new();
        for cand in walked.files {
            if cand.ignored_secret || cand.size > opts.max_file_size {
                continue;
            }
            seen.insert(cand.rel_path.clone());
            let Some(meta) = manifest.docs.get(&cand.rel_path) else {
                added += 1;
                continue;
            };
            if !file_changed(meta, &cand) {
                continue;
            }
            // macOS can revise a file's mtime when the file is read. A same-size
            // change is confirmed with the content hash so that revision is not
            // a stale index.
            if !cand.is_dir_package && meta.size == cand.size {
                if let Ok(hash) = hash_candidate(&cand) {
                    if hash == meta.content_hash {
                        let mtime = settled_mtime(&cand);
                        if let Some(slot) = manifest.docs.get_mut(&cand.rel_path) {
                            slot.mtime_ns = mtime;
                        }
                        healed = true;
                        continue;
                    }
                }
            }
            changed += 1;
        }
        if healed {
            let _ = store::store_manifest(&self.index_dir, &manifest);
        }
        let deleted = manifest.docs.keys().filter(|p| !seen.contains(*p)).count() as u64;
        Ok(FreshnessReport {
            stale: added + changed + deleted > 0,
            files_added: added,
            files_changed: changed,
            files_deleted: deleted,
        })
    }

    /// One incremental update, capped by `opts.timeout`.
    pub fn refresh(&self, opts: &RefreshOptions) -> Result<RefreshInfo> {
        let started = Instant::now();
        if !dir_writable(&self.index_dir) {
            return Ok(RefreshInfo {
                status: RefreshStatus::SkippedReadonly,
                files_added: 0,
                files_changed: 0,
                files_deleted: 0,
                files_failed: 0,
                check_ms: started.elapsed().as_secs_f64() * 1000.0,
                took_ms: started.elapsed().as_secs_f64() * 1000.0,
                message: Some("index directory is not writable".into()),
            });
        }
        let fresh = self.freshness()?;
        let check_ms = started.elapsed().as_secs_f64() * 1000.0;
        if !fresh.stale {
            return Ok(RefreshInfo {
                status: RefreshStatus::NotNeeded,
                files_added: 0,
                files_changed: 0,
                files_deleted: 0,
                files_failed: 0,
                check_ms,
                took_ms: check_ms,
                message: None,
            });
        }
        if opts.timeout.is_zero() {
            return Ok(RefreshInfo {
                status: RefreshStatus::Partial,
                files_added: fresh.files_added,
                files_changed: fresh.files_changed,
                files_deleted: fresh.files_deleted,
                files_failed: 0,
                check_ms,
                took_ms: check_ms,
                message: Some("refresh timeout is 0".into()),
            });
        }
        let mut update = UpdateOptions {
            threads: opts.threads,
            no_auto_rebuild: opts.no_auto_rebuild,
            lock_timeout: opts.timeout,
            lock_failure: LockFailure::Skip,
            deadline: Some(Instant::now() + opts.timeout),
            cancel: opts.cancel.clone(),
            ..UpdateOptions::default()
        };
        update.lock_failure = LockFailure::Skip;
        match self.update(&update) {
            Err(Error::Locked) => Ok(RefreshInfo {
                status: RefreshStatus::SkippedLocked,
                files_added: fresh.files_added,
                files_changed: fresh.files_changed,
                files_deleted: fresh.files_deleted,
                files_failed: 0,
                check_ms,
                took_ms: started.elapsed().as_secs_f64() * 1000.0,
                message: Some("writer lock is held".into()),
            }),
            Err(err) => Ok(RefreshInfo {
                status: RefreshStatus::Failed,
                files_added: fresh.files_added,
                files_changed: fresh.files_changed,
                files_deleted: fresh.files_deleted,
                files_failed: 0,
                check_ms,
                took_ms: started.elapsed().as_secs_f64() * 1000.0,
                message: Some(err.to_string()),
            }),
            Ok(report) => {
                let after = self.freshness().unwrap_or(fresh);
                let status = if after.stale {
                    RefreshStatus::Partial
                } else {
                    RefreshStatus::Refreshed
                };
                Ok(RefreshInfo {
                    status,
                    files_added: report.files_indexed,
                    files_changed: report.files_indexed,
                    files_deleted: after.files_deleted,
                    files_failed: report.files_failed,
                    check_ms,
                    took_ms: started.elapsed().as_secs_f64() * 1000.0,
                    message: None,
                })
            }
        }
    }

    /// Keyword search over the committed snapshot.
    pub fn search(&self, request: &SearchRequest) -> Result<SearchResponse> {
        let started = Instant::now();
        if request.limit > 1000 {
            return Err(Error::invalid("limit must be <= 1000"));
        }
        let refresh = match request.refresh {
            RefreshMode::Disabled => RefreshInfo::disabled(),
            RefreshMode::Auto { timeout } => self.refresh(&RefreshOptions {
                timeout,
                cancel: request.cancel.clone(),
                threads: request.threads,
                no_auto_rebuild: request.no_auto_rebuild,
            })?,
        };
        let stale = match refresh.status {
            RefreshStatus::Disabled => None,
            RefreshStatus::NotNeeded | RefreshStatus::Refreshed => Some(false),
            _ => Some(true),
        };
        let manifest = store::load_manifest(&self.index_dir)?;
        let (query_terms, hits, total) = self.collect_hits(request, &manifest)?;
        Ok(SearchResponse {
            schema: SEARCH_SCHEMA.to_string(),
            query: request.query.clone(),
            query_terms,
            index_root: self.root.display().to_string(),
            index_dir: self.index_dir.display().to_string(),
            stale,
            refresh,
            took_ms: started.elapsed().as_secs_f64() * 1000.0,
            total_hits: total,
            hits,
        })
    }

    /// Render one hit, or a file position, as Markdown.
    pub fn cat(&self, reference: &CatRef, context: u32) -> Result<CatResult> {
        let manifest = store::load_manifest(&self.index_dir)?;
        match reference {
            CatRef::HitId(id) => self.cat_hit(&manifest, id, context),
            CatRef::Path(path) => self.cat_path(&manifest, path, None, context, None),
            CatRef::Located { path, spec } => {
                self.cat_path(&manifest, path, Some(*spec), context, None)
            }
        }
    }

    /// `knowwise status`.
    pub fn status(&self) -> Result<StatusReport> {
        let manifest = store::load_manifest(&self.index_dir)?;
        let version = store::read_version(&self.index_dir)?;
        let last = store::read_last_run(&self.index_dir);
        let mut by_type = std::collections::BTreeMap::new();
        let mut chunks = 0u64;
        let mut documents = 0u64;
        for meta in manifest.docs.values() {
            if meta.chunks == 0 {
                continue;
            }
            documents += 1;
            *by_type.entry(meta.doc_type.clone()).or_insert(0) += 1;
            chunks += meta.chunks as u64;
        }
        let mut skip_counts = std::collections::BTreeMap::new();
        if let Some(run) = &last {
            for outcome in &run.outcomes {
                *skip_counts
                    .entry(outcome.reason.as_str().to_string())
                    .or_insert(0) += 1;
            }
        }
        let freshness = self.freshness()?;
        Ok(StatusReport {
            schema: STATUS_SCHEMA.to_string(),
            index_root: self.root.display().to_string(),
            index_dir: self.index_dir.display().to_string(),
            index_format: version.format,
            tokenizer: version.tokenizer,
            documents,
            chunks,
            by_type,
            size_bytes: store::dir_size(&self.index_dir),
            last_run: last,
            skip_counts,
            freshness,
        })
    }

    /// Delete the index directory. The caller must have confirmed.
    pub fn clean(&self) -> Result<()> {
        let _lock = DirLock::acquire(
            &self.index_dir.join("lock"),
            Duration::from_secs(5),
            LockFailure::Error,
        )?;
        drop(self.reader.lock().unwrap().take());
        drop(self.tantivy.lock().unwrap().take());
        std::fs::remove_dir_all(&self.index_dir)?;
        Ok(())
    }

    fn collect_hits(
        &self,
        request: &SearchRequest,
        manifest: &Manifest,
    ) -> Result<(Vec<String>, Vec<Hit>, u64)> {
        let index = self.tantivy.lock().unwrap();
        let index = index
            .as_ref()
            .ok_or_else(|| Error::internal("index closed"))?;
        let terms = tokenize::analyze(index, TOKENIZER_ID, &request.query);
        if terms.is_empty() {
            return Ok((terms, Vec::new(), 0));
        }
        let path_terms = tokenize::analyze(index, "path_v1", &request.query);
        let query = build_query(&self.fields, &terms, &path_terms);
        let reader = self.reader.lock().unwrap();
        let reader = reader
            .as_ref()
            .ok_or_else(|| Error::internal("reader closed"))?;
        let searcher = reader.searcher();
        let top = searcher
            .search(&query, &TopDocs::with_limit(HIT_CAP).order_by_score())
            .map_err(tv)?;
        let globs = compile_globs(&request.path_globs)?;
        let mut rows: Vec<Row> = Vec::new();
        for (score, addr) in top {
            let doc: TantivyDocument = searcher.doc(addr).map_err(tv)?;
            let doc_id = text_of(&doc, self.fields.doc_id);
            let path = text_of(&doc, self.fields.path);
            let chunk_ord = u64_of(&doc, self.fields.chunk_ord);
            let Some(meta) = manifest.docs.get(&path) else {
                continue;
            };
            if meta.doc_id != doc_id || chunk_ord >= meta.chunks as u64 {
                continue;
            }
            if !request.types.is_empty()
                && DocType::parse(&text_of(&doc, self.fields.doc_type))
                    .map(|t| !request.types.contains(&t))
                    .unwrap_or(true)
            {
                continue;
            }
            if let Some(globs) = &globs {
                if !globs.is_match(Path::new(&path)) {
                    continue;
                }
            }
            rows.push(Row {
                score,
                path,
                doc_id,
                doc_type: text_of(&doc, self.fields.doc_type),
                title: text_of(&doc, self.fields.title),
                chunk_text: text_of(&doc, self.fields.chunk_text),
                locator_json: text_of(&doc, self.fields.locator),
                chunk_ord,
                text_line_start: u64_of(&doc, self.fields.text_line_start) as u32,
                text_line_end: u64_of(&doc, self.fields.text_line_end) as u32,
                best_effort: u64_of(&doc, self.fields.best_effort) != 0,
            });
        }
        let _ = (&reader, &index);
        rows.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.chunk_ord.cmp(&b.chunk_ord))
        });
        let mut counts: HashMap<String, u32> = HashMap::new();
        for row in &rows {
            *counts.entry(row.path.clone()).or_insert(0) += 1;
        }
        if request.dedupe_docs {
            let mut seen = std::collections::HashSet::new();
            rows.retain(|row| seen.insert(row.path.clone()));
        }
        let total = rows.len() as u64;
        let start = request.offset.min(rows.len());
        let end = start.saturating_add(request.limit).min(rows.len());
        let mut hits = Vec::new();
        for (i, row) in rows[start..end].iter().enumerate() {
            let locator: Locator =
                serde_json::from_str(&row.locator_json).unwrap_or(Locator::Text {
                    line_start: 1,
                    line_end: 1,
                });
            let lines: Vec<&str> = if row.chunk_text.is_empty() {
                Vec::new()
            } else {
                row.chunk_text.split('\n').collect()
            };
            let term_hits = line_term_hits(&lines, &terms);
            let (ws, we) = crate::chunk::best_line_window(&lines, &term_hits, 5);
            let window_start = row.text_line_start.saturating_add(ws as u32 - 1);
            let window_end = row
                .text_line_start
                .saturating_add(we as u32 - 1)
                .min(row.text_line_end.max(row.text_line_start));
            let locator = narrow_locator(&locator, row.text_line_start, window_start, window_end);
            let (snippet, highlights) =
                snippet_and_highlights(&row.chunk_text, &terms, request.snippet);
            let others = counts
                .get(&row.path)
                .copied()
                .unwrap_or(1)
                .saturating_sub(1);
            hits.push(Hit {
                rank: (start + i + 1) as u32,
                hit_id: format!(
                    "h_{}:{}",
                    &row.doc_id[..8.min(row.doc_id.len())],
                    row.chunk_ord
                ),
                score: row.score,
                path: row.path.clone(),
                doc_type: row.doc_type.clone(),
                best_effort: row.best_effort,
                title: row.title.clone(),
                locator,
                text_lines: LineRange {
                    start: window_start,
                    end: window_end.max(window_start),
                },
                snippet,
                highlights,
                more_hits_in_doc: others,
                explain: request
                    .explain
                    .then(|| format!("bm25 terms={terms:?} boosts body=1 title=2 path=0.5")),
            });
        }
        Ok((terms, hits, total))
    }

    fn cat_hit(&self, manifest: &Manifest, hit_id: &str, context: u32) -> Result<CatResult> {
        let (prefix, ord) = parse_hit_id(hit_id)?;
        let meta_path = manifest
            .docs
            .iter()
            .find(|(_, meta)| meta.doc_id.starts_with(prefix) && ord < meta.chunks)
            .map(|(path, _)| path.clone())
            .ok_or_else(|| Error::invalid(format!("unknown hit id {hit_id}")))?;
        self.cat_path(manifest, &meta_path, None, context, Some(ord))
    }

    fn cat_path(
        &self,
        manifest: &Manifest,
        path: &str,
        spec: Option<LocatorSpec>,
        context: u32,
        ordinal: Option<u32>,
    ) -> Result<CatResult> {
        let meta = manifest
            .docs
            .get(path)
            .ok_or_else(|| Error::invalid(format!("path is not in the index: {path}")))?;
        let document = store::load_document(&self.index_dir, &meta.content_hash)?;
        let (_text, chunks) = chunk_document(&document.blocks, &document.title);
        let chunk = if let Some(ord) = ordinal {
            chunks.into_iter().find(|c| c.ordinal == ord)
        } else if let Some(spec) = spec {
            chunks
                .into_iter()
                .find(|c| locator_matches(&c.locator, spec))
        } else {
            chunks.into_iter().next()
        };
        let Some(chunk) = chunk else {
            return Err(Error::invalid("no chunk matches that locator"));
        };
        let markdown = render_chunk_markdown(path, &chunk.locator, &chunk.text, context, &document);
        Ok(CatResult {
            schema: CAT_SCHEMA.to_string(),
            path: path.to_string(),
            hit_id: Some(format!(
                "h_{}:{}",
                &meta.doc_id[..8.min(meta.doc_id.len())],
                chunk.ordinal
            )),
            locator: chunk.locator,
            markdown,
        })
    }

    fn commit_changes(
        &self,
        manifest: &mut Manifest,
        deletes: &[String],
        adds: &[Prepared],
        opts: &UpdateOptions,
    ) -> Result<()> {
        let index_guard = self.tantivy.lock().unwrap();
        let index = index_guard
            .as_ref()
            .ok_or_else(|| Error::internal("index closed"))?;
        let mut writer: IndexWriter<TantivyDocument> =
            index.writer_with_num_threads(1, 50_000_000).map_err(tv)?;
        for path in deletes {
            if let Some(meta) = manifest.docs.get(path) {
                writer.delete_term(Term::from_field_text(self.fields.doc_id, &meta.doc_id));
            }
        }
        let mut since_commit = 0usize;
        for item in adds {
            if !item.reason.is_success_index() || item.chunks == 0 {
                continue;
            }
            if let Some(meta) = manifest.docs.get(&item.meta_path) {
                writer.delete_term(Term::from_field_text(self.fields.doc_id, &meta.doc_id));
            }
            for (ordinal, chunk) in item.chunk_docs.iter().enumerate() {
                writer.add_document(chunk.clone()).map_err(tv)?;
                let _ = ordinal;
            }
            since_commit += 1;
            if since_commit >= BATCH {
                writer.commit().map_err(tv)?;
                since_commit = 0;
                if deadline_hit(opts) || opts.cancel.is_cancelled() {
                    break;
                }
            }
        }
        writer.commit().map_err(tv)?;
        let ids = index.searchable_segment_ids().map_err(tv)?;
        if ids.len() > 1 {
            let merged = writer.merge(&ids).wait().map_err(tv)?;
            let _ = merged;
            writer.wait_merging_threads().map_err(tv)?;
        } else {
            drop(writer);
        }
        drop(index_guard);
        // Manifest is written by the caller after this returns, once it has
        // folded the new docs in. Write a snapshot of the previous manifest
        // only after the tantivy commit so a crash cannot publish uncommitted
        // chunks as cat-able. The caller stores the updated manifest next.
        let _ = manifest;
        Ok(())
    }

    fn rebuild_storage(&self, opts: &UpdateOptions) -> Result<()> {
        drop(self.reader.lock().unwrap().take());
        drop(self.tantivy.lock().unwrap().take());
        let tantivy_dir = self.index_dir.join("tantivy");
        if tantivy_dir.exists() {
            std::fs::remove_dir_all(&tantivy_dir)?;
        }
        std::fs::create_dir_all(&tantivy_dir)?;
        let index = tantivy::Index::create_in_dir(&tantivy_dir, build_schema()).map_err(tv)?;
        tokenize::register(&index);
        let reader = index.reader().map_err(tv)?;
        *self.tantivy.lock().unwrap() = Some(index);
        *self.reader.lock().unwrap() = Some(reader);
        store::store_manifest(&self.index_dir, &Manifest::default())?;
        store::write_version(&self.index_dir, opts)?;
        store::write_root_json(&self.index_dir, &self.root)?;
        Ok(())
    }

    fn reload_reader(&self) -> Result<()> {
        if let Some(reader) = self.reader.lock().unwrap().as_ref() {
            reader.reload().map_err(tv)?;
        }
        Ok(())
    }
}

struct Row {
    score: f32,
    path: String,
    doc_id: String,
    doc_type: String,
    title: String,
    chunk_text: String,
    locator_json: String,
    chunk_ord: u64,
    text_line_start: u32,
    text_line_end: u32,
    best_effort: bool,
}

struct Prepared {
    meta_path: String,
    meta: DocMeta,
    chunks: u32,
    reason: ReasonCode,
    detail: Option<String>,
    chunk_docs: Vec<TantivyDocument>,
}

struct FileFail {
    reason: ReasonCode,
    detail: Option<String>,
    doc_type: Option<String>,
}

fn prepare_file(
    cand: &Candidate,
    opts: &UpdateOptions,
    old_by_hash: &HashMap<String, String>,
    index_dir: &Path,
) -> std::result::Result<Prepared, FileFail> {
    let doc_id = content_id(&cand.rel_path);
    let hash = match hash_candidate(cand) {
        Ok(h) => h,
        Err(err) => {
            return Err(FileFail {
                reason: ReasonCode::IoError,
                detail: Some(err.to_string()),
                doc_type: None,
            });
        }
    };
    let detected = sniff::detect(&cand.abs_path);
    if let Some(filter) = &opts.types {
        if let Some(kind) = detected_type(&detected) {
            if !filter.contains(&kind) {
                return Err(FileFail {
                    reason: ReasonCode::Unsupported,
                    detail: Some("filtered".into()),
                    doc_type: Some(kind.as_str().to_string()),
                });
            }
        }
    }
    if let Some(old_path) = old_by_hash.get(&hash) {
        if old_path != &cand.rel_path {
            if let Ok(document) = store::load_document(index_dir, &hash) {
                return Ok(finish_prepared(
                    cand,
                    doc_id,
                    hash,
                    document,
                    ReasonCode::Ok,
                    None,
                ));
            }
        }
    }
    if let Ok(document) = store::load_document(index_dir, &hash) {
        // Same bytes as a blob we already parsed. Reuse it.
        if old_by_hash.values().any(|p| p == &cand.rel_path) || old_by_hash.contains_key(&hash) {
            return Ok(finish_prepared(
                cand,
                doc_id,
                hash,
                document,
                ReasonCode::Ok,
                None,
            ));
        }
    }
    let extract_opts = ExtractOptions {
        include_comments: opts.include_comments,
        include_deletions: opts.include_deletions,
        timeout_per_file: opts.timeout_per_file,
        memory_limit: opts.memory_limit,
    };
    let extraction = extract_bounded(&cand.abs_path, &extract_opts);
    let reason = extraction.reason;
    if !reason.is_success_index() {
        return Err(FileFail {
            reason,
            detail: extraction.detail,
            doc_type: Some(extraction.document.doc_type.as_str().to_string()),
        });
    }
    if opts.store_text {
        let _ = store::save_document(index_dir, &hash, &extraction.document);
    }
    Ok(finish_prepared(
        cand,
        doc_id,
        hash,
        extraction.document,
        reason,
        extraction.detail,
    ))
}

fn finish_prepared(
    cand: &Candidate,
    doc_id: String,
    hash: String,
    document: Document,
    reason: ReasonCode,
    detail: Option<String>,
) -> Prepared {
    let (_text, chunks) = chunk_document(&document.blocks, &document.title);
    let fields = schema_fields();
    let mut chunk_docs = Vec::new();
    for chunk in &chunks {
        let mut doc = TantivyDocument::new();
        doc.add_text(fields.body, &chunk.text);
        doc.add_text(fields.title, &chunk.title);
        doc.add_text(fields.path, &cand.rel_path);
        doc.add_text(fields.doc_id, &doc_id);
        doc.add_text(fields.doc_type, document.doc_type.as_str());
        doc.add_text(fields.chunk_text, &chunk.text);
        let locator = serde_json::to_string(&chunk.locator).unwrap_or_else(|_| "{}".into());
        doc.add_text(fields.locator, &locator);
        doc.add_u64(fields.chunk_ord, chunk.ordinal as u64);
        doc.add_u64(fields.text_line_start, chunk.text_line_start as u64);
        doc.add_u64(fields.text_line_end, chunk.text_line_end as u64);
        doc.add_u64(fields.block_start, chunk.block_start as u64);
        doc.add_u64(fields.block_end, chunk.block_end as u64);
        doc.add_u64(
            fields.best_effort,
            u64::from(document.best_effort || reason == ReasonCode::OkBestEffort),
        );
        chunk_docs.push(doc);
    }
    let chunks_n = chunks.len() as u32;
    let reason = if chunks_n == 0 && reason == ReasonCode::NoTextLayer {
        ReasonCode::NoTextLayer
    } else if chunks_n == 0 && matches!(reason, ReasonCode::Ok | ReasonCode::OkBestEffort) {
        ReasonCode::Unsupported
    } else {
        reason
    };
    Prepared {
        meta_path: cand.rel_path.clone(),
        meta: DocMeta {
            doc_id,
            content_hash: hash,
            size: cand.size,
            mtime_ns: settled_mtime(cand),
            doc_type: document.doc_type.as_str().to_string(),
            chunks: chunks_n,
            best_effort: document.best_effort,
            title: document.title.clone(),
        },
        chunks: chunks_n,
        reason,
        detail: if chunks_n == 0 && detail.is_none() {
            Some("no text".into())
        } else {
            detail
        },
        chunk_docs,
    }
}

fn extract_bounded(path: &Path, opts: &ExtractOptions) -> Extraction {
    let (tx, rx) = std::sync::mpsc::channel();
    let path = path.to_path_buf();
    let timeout = opts.timeout_per_file;
    let opts = opts.clone();
    let handle = std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            extract::extract_path(&path, &opts)
        }));
        let _ = tx.send(result);
    });
    match rx.recv_timeout(timeout) {
        Ok(Ok(extraction)) => {
            let _ = handle.join();
            extraction
        }
        Ok(Err(_)) => Extraction::skipped(DocType::Text, ReasonCode::ExtractorPanic, "panic"),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            drop(handle);
            Extraction::skipped(DocType::Text, ReasonCode::Timeout, "per-file timeout")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Extraction::skipped(
            DocType::Text,
            ReasonCode::ExtractorPanic,
            "extractor thread ended",
        ),
    }
}

/// Extract one file. Per-file problems come back as a document plus warnings,
/// not as `Err`, except when the path cannot be read at all.
pub fn extract(path: impl AsRef<Path>, opts: &ExtractOptions) -> Result<Document> {
    let path = path.as_ref();
    if !path.exists() {
        return Err(Error::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            path.display().to_string(),
        )));
    }
    let extraction = extract_bounded(path, opts);
    let mut document = extraction.document;
    if extraction.reason != ReasonCode::Ok {
        document.warnings.push(
            extraction
                .detail
                .unwrap_or_else(|| extraction.reason.as_str().to_string()),
        );
    }
    Ok(document)
}

fn schema_fields() -> Fields {
    fields_of(build_schema())
}

fn build_schema() -> Schema {
    let mut builder = Schema::builder();
    let indexed = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER_ID)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let stored_text = indexed.clone().set_stored();
    let path_opts = TextOptions::default()
        .set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer("path_v1")
                .set_index_option(IndexRecordOption::WithFreqs),
        )
        .set_stored();
    builder.add_text_field("body", indexed);
    builder.add_text_field("title", stored_text.clone());
    builder.add_text_field("path", path_opts);
    builder.add_text_field("doc_id", STRING | STORED);
    builder.add_text_field("doc_type", STRING | STORED);
    builder.add_text_field("chunk_text", STORED);
    builder.add_text_field("locator", STORED);
    let number = NumericOptions::default().set_stored().set_indexed();
    builder.add_u64_field("chunk_ord", number.clone());
    builder.add_u64_field("text_line_start", number.clone());
    builder.add_u64_field("text_line_end", number.clone());
    builder.add_u64_field("block_start", number.clone());
    builder.add_u64_field("block_end", number.clone());
    builder.add_u64_field("best_effort", number);
    let _ = INDEXED;
    builder.build()
}

fn fields_of(schema: Schema) -> Fields {
    Fields {
        body: schema.get_field("body").expect("body"),
        title: schema.get_field("title").expect("title"),
        path: schema.get_field("path").expect("path"),
        doc_id: schema.get_field("doc_id").expect("doc_id"),
        doc_type: schema.get_field("doc_type").expect("doc_type"),
        chunk_text: schema.get_field("chunk_text").expect("chunk_text"),
        locator: schema.get_field("locator").expect("locator"),
        chunk_ord: schema.get_field("chunk_ord").expect("chunk_ord"),
        text_line_start: schema
            .get_field("text_line_start")
            .expect("text_line_start"),
        text_line_end: schema.get_field("text_line_end").expect("text_line_end"),
        block_start: schema.get_field("block_start").expect("block_start"),
        block_end: schema.get_field("block_end").expect("block_end"),
        best_effort: schema.get_field("best_effort").expect("best_effort"),
    }
}

fn build_query(fields: &Fields, terms: &[String], path_terms: &[String]) -> BooleanQuery {
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for term in terms {
        let body = TermQuery::new(
            Term::from_field_text(fields.body, term),
            IndexRecordOption::WithFreqsAndPositions,
        );
        clauses.push((
            Occur::Should,
            Box::new(BoostQuery::new(Box::new(body), 1.0)),
        ));
        let title = TermQuery::new(
            Term::from_field_text(fields.title, term),
            IndexRecordOption::WithFreqs,
        );
        clauses.push((
            Occur::Should,
            Box::new(BoostQuery::new(Box::new(title), 2.0)),
        ));
    }
    for term in path_terms {
        let path = TermQuery::new(
            Term::from_field_text(fields.path, term),
            IndexRecordOption::WithFreqs,
        );
        clauses.push((
            Occur::Should,
            Box::new(BoostQuery::new(Box::new(path), 0.5)),
        ));
    }
    BooleanQuery::new(clauses)
}

fn text_of(doc: &TantivyDocument, field: tantivy::schema::Field) -> String {
    doc.get_first(field)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn u64_of(doc: &TantivyDocument, field: tantivy::schema::Field) -> u64 {
    doc.get_first(field).and_then(|v| v.as_u64()).unwrap_or(0)
}

fn compile_globs(patterns: &[String]) -> Result<Option<globset::GlobSet>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = globset::GlobSetBuilder::new();
    for pat in patterns {
        let pat = if pat.contains('/') {
            pat.clone()
        } else {
            format!("**/{pat}")
        };
        let glob = globset::GlobBuilder::new(&pat)
            .literal_separator(false)
            .build()
            .map_err(|err| Error::invalid(err.to_string()))?;
        builder.add(glob);
    }
    builder
        .build()
        .map(Some)
        .map_err(|err| Error::invalid(err.to_string()))
}

fn content_id(rel: &str) -> String {
    blake3::hash(rel.as_bytes()).to_hex().to_string()
}

fn settled_mtime(cand: &Candidate) -> i64 {
    if cand.is_dir_package {
        return cand.mtime_ns;
    }
    match std::fs::metadata(&cand.abs_path) {
        Ok(meta) if meta.is_file() && meta.len() == cand.size => discover::mtime_ns(&meta),
        _ => cand.mtime_ns,
    }
}

fn file_changed(meta: &store::DocMeta, cand: &Candidate) -> bool {
    if cand.is_dir_package {
        return hash_candidate(cand)
            .map(|hash| hash != meta.content_hash)
            .unwrap_or(true);
    }
    meta.size != cand.size || meta.mtime_ns != cand.mtime_ns
}

fn hash_candidate(cand: &Candidate) -> std::io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    if cand.is_dir_package {
        let mut files = Vec::new();
        let mut stack = vec![cand.abs_path.clone()];
        while let Some(dir) = stack.pop() {
            let rd = std::fs::read_dir(&dir)?;
            for ent in rd.flatten() {
                let path = ent.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        files.sort();
        for path in files {
            let rel = path
                .strip_prefix(&cand.abs_path)
                .unwrap_or(&path)
                .to_string_lossy();
            hasher.update(rel.as_bytes());
            hasher.update(&std::fs::read(&path)?);
        }
    } else {
        hasher.update(&std::fs::read(&cand.abs_path)?);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn detected_type(detected: &Detected) -> Option<DocType> {
    Some(match detected {
        Detected::Text(kind) => *kind,
        Detected::Html => DocType::Html,
        Detected::Pdf => DocType::Pdf,
        Detected::Docx | Detected::LegacyDoc | Detected::Encrypted => DocType::Docx,
        Detected::Pptx | Detected::LegacyPpt => DocType::Pptx,
        Detected::Iwork { kind, .. } => *kind,
        Detected::Unsupported { .. } => return None,
    })
}

fn parse_hit_id(id: &str) -> Result<(&str, u32)> {
    let rest = id
        .strip_prefix("h_")
        .ok_or_else(|| Error::invalid(format!("hit id must look like h_<hex>:<n>, got {id}")))?;
    let (prefix, ord) = rest
        .rsplit_once(':')
        .ok_or_else(|| Error::invalid(format!("hit id must look like h_<hex>:<n>, got {id}")))?;
    let ord: u32 = ord
        .parse()
        .map_err(|_| Error::invalid(format!("hit id ordinal is not a number: {id}")))?;
    Ok((prefix, ord))
}

fn locator_matches(locator: &Locator, spec: LocatorSpec) -> bool {
    match (locator, spec) {
        (
            Locator::Text {
                line_start,
                line_end,
                ..
            },
            LocatorSpec::Line(n),
        )
        | (
            Locator::Markdown {
                line_start,
                line_end,
                ..
            },
            LocatorSpec::Line(n),
        )
        | (
            Locator::Html {
                line_start,
                line_end,
                ..
            },
            LocatorSpec::Line(n),
        ) => *line_start <= n && n <= *line_end,
        (Locator::Pdf { page, .. }, LocatorSpec::Page(n)) => *page == n,
        (
            Locator::Docx {
                paragraph_start,
                paragraph_end,
                ..
            },
            LocatorSpec::Paragraph(n),
        ) => *paragraph_start <= n && n <= *paragraph_end,
        (Locator::Pptx { slide, .. }, LocatorSpec::Slide(n)) => *slide == n,
        _ => false,
    }
}

fn render_chunk_markdown(
    path: &str,
    locator: &Locator,
    text: &str,
    context: u32,
    document: &Document,
) -> String {
    let body = if context == 0 {
        text.to_string()
    } else {
        let needle = text
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or(text);
        let idx = document
            .blocks
            .iter()
            .position(|block| block.text.contains(needle.trim()))
            .unwrap_or(0);
        let start = idx.saturating_sub(context as usize);
        let end = (idx + context as usize + 1).min(document.blocks.len());
        document.blocks[start..end]
            .iter()
            .map(|block| block.text.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("<!-- {path} {locator:?} -->\n\n{body}\n")
}

fn prepare_empty(index_dir: &Path, root: &Path, opts: &UpdateOptions) -> Result<()> {
    let tantivy_dir = index_dir.join("tantivy");
    std::fs::create_dir_all(&tantivy_dir)?;
    let index = tantivy::Index::create_in_dir(&tantivy_dir, build_schema()).map_err(tv)?;
    tokenize::register(&index);
    drop(index);
    store::store_manifest(index_dir, &Manifest::default())?;
    store::write_version(index_dir, opts)?;
    store::write_root_json(index_dir, root)?;
    store::write_config_mirror(index_dir, opts)?;
    Ok(())
}

fn discover_index(start: &Path) -> Option<PathBuf> {
    let mut cur = if start.is_dir() {
        start.to_path_buf()
    } else {
        start.parent()?.to_path_buf()
    };
    loop {
        let candidate = cur.join(".knowwise");
        if candidate.join(store::VERSION_NAME).is_file() {
            return Some(candidate);
        }
        if !cur.pop() {
            return None;
        }
    }
}

fn no_index(root: PathBuf) -> Error {
    Error::NoIndex {
        root,
        hint: "no KnowWise index found for this directory (looked for .knowwise/ in this directory and its parents, or --index-dir). Run: knowwise up [PATH]".into(),
    }
}

fn empty_report(root: &Path, index_dir: &Path, rebuilt: bool, dry_run: bool) -> UpdateReport {
    UpdateReport {
        schema: UP_SCHEMA.to_string(),
        index_root: root.display().to_string(),
        index_dir: index_dir.display().to_string(),
        files_seen: 0,
        files_indexed: 0,
        files_unchanged: 0,
        files_skipped: 0,
        files_failed: 0,
        chunks: 0,
        by_type: std::collections::BTreeMap::new(),
        outcomes: Vec::new(),
        took_ms: 0.0,
        rebuilt,
        dry_run,
    }
}

fn push_outcome(
    report: &mut UpdateReport,
    path: &str,
    reason: ReasonCode,
    detail: Option<String>,
    doc_type: Option<String>,
) {
    if reason.is_failure() {
        report.files_failed += 1;
    } else if reason != ReasonCode::Ok
        && reason != ReasonCode::Unchanged
        && reason != ReasonCode::OkBestEffort
        && reason != ReasonCode::NoTextLayer
        && reason != ReasonCode::Partial
    {
        report.files_skipped += 1;
    }
    report.outcomes.push(FileOutcome {
        path: path.to_string(),
        reason,
        detail,
        doc_type,
    });
}

fn bump_type(report: &mut UpdateReport, doc_type: &str, indexed: u64, skipped: u64, failed: u64) {
    let slot = report
        .by_type
        .entry(doc_type.to_string())
        .or_insert(TypeCount {
            indexed: 0,
            skipped: 0,
            failed: 0,
        });
    slot.indexed += indexed;
    slot.skipped += skipped;
    slot.failed += failed;
}

fn deadline_hit(opts: &UpdateOptions) -> bool {
    opts.deadline.map(|t| Instant::now() >= t).unwrap_or(false)
}

fn dir_writable(path: &Path) -> bool {
    let probe = path.join(format!(".write-probe-{}", std::process::id()));
    match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(probe);
            true
        }
        Err(_) => false,
    }
}

fn tv(err: tantivy::TantivyError) -> Error {
    Error::internal(err.to_string())
}

struct DirLock {
    file: std::fs::File,
}

impl DirLock {
    fn acquire(path: &Path, timeout: Duration, failure: LockFailure) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(err) => {
                    let blocked = format!("{err:?}").to_lowercase().contains("wouldblock")
                        || format!("{err}").to_lowercase().contains("would block")
                        || format!("{err:?}").contains("WouldBlock");
                    if !blocked {
                        return Err(Error::Io(std::io::Error::other(err.to_string())));
                    }
                    if start.elapsed() >= timeout {
                        let _ = failure;
                        return Err(Error::Locked);
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
            }
        }
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
