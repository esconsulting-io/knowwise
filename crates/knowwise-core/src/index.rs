//! Index lifecycle: create, update, refresh, search, cat.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use tantivy::collector::TopDocs;
use tantivy::query::{
    BooleanQuery, BoostQuery, ConstScoreQuery, DisjunctionMaxQuery, Occur, PhraseQuery, Query,
    TermQuery, TermSetQuery,
};
use tantivy::schema::{
    IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions, Value, FAST,
    INDEXED, STORED, STRING,
};
use tantivy::{IndexReader, IndexWriter, TantivyDocument, Term};

use crate::chunk::narrow_locator;
use crate::codechunk;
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
/// Above this many segments an update merges them all into one.
const MAX_SEGMENTS: usize = 8;

enum CatChunk<'a> {
    First,
    Located(LocatorSpec),
    Ordinal(u32),
    Symbol { path: &'a str, start: u32 },
}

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
    content_hash: tantivy::schema::Field,
    line_map: tantivy::schema::Field,
    code: tantivy::schema::Field,
    symbol: tantivy::schema::Field,
    parent: tantivy::schema::Field,
    filename: tantivy::schema::Field,
    lang: tantivy::schema::Field,
    kind: tantivy::schema::Field,
    doc_class: tantivy::schema::Field,
    symbol_path: tantivy::schema::Field,
    signature: tantivy::schema::Field,
    is_def: tantivy::schema::Field,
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
/// # demo().unwrap();
/// ```
pub struct Index {
    root: PathBuf,
    index_dir: PathBuf,
    tantivy: Mutex<Option<tantivy::Index>>,
    reader: Mutex<Option<IndexReader>>,
    fields: Fields,
    /// The on-disk index is an older tokenizer inside the current format. Its
    /// tantivy data is not opened; the next `update` rebuilds it.
    needs_rebuild: AtomicBool,
    /// Non-zero when the index was written by a KnowWise older than format 4.
    /// `up` refuses it until `--rebuild`. A fingerprint change inside format 4
    /// does not set this.
    legacy_format: AtomicU32,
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
        prepare_index_dir(&root, &index_dir)?;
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
                        // A discovered `.knowwise` indexes the folder that holds
                        // it. `root.json` is not trusted here: a cloned tree could
                        // ship one pointing at the home directory, and a moved
                        // folder would point at the old location.
                        let root = dir
                            .parent()
                            .map(Path::to_path_buf)
                            .ok_or_else(|| no_index(start.clone()))?;
                        if let Ok(recorded) = store::read_root_json(&dir) {
                            if recorded != root {
                                tracing::warn!(
                                    "{} records root {}; using {}",
                                    dir.join("root.json").display(),
                                    recorded.display(),
                                    root.display()
                                );
                            }
                        }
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
        let fields = fields_of(build_schema());
        let mut indexed_options = UpdateOptions::default();
        if let Some(saved) = store::read_options(&index_dir) {
            saved.apply_to(&mut indexed_options);
        }
        let fingerprint_drift = version.fingerprint != config_fingerprint(&indexed_options);
        if version.format != INDEX_FORMAT || version.tokenizer != TOKENIZER_ID || fingerprint_drift
        {
            // Leave it closed. Format 4 tokenizer/layout drift still auto-rebuilds.
            // An older format does not: `update` returns the migration error
            // until the caller passes `--rebuild`.
            let legacy = if version.format < INDEX_FORMAT {
                version.format
            } else {
                0
            };
            return Ok(Self {
                root,
                index_dir,
                tantivy: Mutex::new(None),
                reader: Mutex::new(None),
                fields,
                needs_rebuild: AtomicBool::new(true),
                legacy_format: AtomicU32::new(legacy),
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
        if fields_of_checked(&index.schema()).is_none() {
            return Err(Error::IncompatibleIndex {
                reason: "tantivy schema does not match this build".into(),
            });
        }
        let reader = index.reader().map_err(tv)?;
        Ok(Self {
            root,
            index_dir,
            tantivy: Mutex::new(Some(index)),
            reader: Mutex::new(Some(reader)),
            fields,
            needs_rebuild: AtomicBool::new(false),
            legacy_format: AtomicU32::new(0),
        })
    }

    /// Update options carrying the settings this index was last built with
    /// (include flags, types, size limits, walk flags). Run controls such as
    /// threads and deadlines are the defaults. Use this for any update that
    /// should keep the index as `up` configured it.
    pub fn saved_options(&self) -> UpdateOptions {
        let mut opts = UpdateOptions::default();
        if let Some(saved) = store::read_options(&self.index_dir) {
            saved.apply_to(&mut opts);
        }
        opts
    }

    fn incompatible_until_rebuilt(&self) -> Result<()> {
        let legacy = self.legacy_format.load(Ordering::SeqCst);
        if legacy != 0 {
            return Err(old_index_message(&self.index_dir, &self.root, legacy));
        }
        if self.needs_rebuild.load(Ordering::SeqCst) {
            return Err(Error::IncompatibleIndex {
                reason: "the index was written by an older KnowWise and must be rebuilt".into(),
            });
        }
        Ok(())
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
        if version.format < INDEX_FORMAT && !opts.rebuild {
            return Err(old_index_message(
                &self.index_dir,
                &self.root,
                version.format,
            ));
        }
        let old_format = version.format != INDEX_FORMAT
            || version.tokenizer != TOKENIZER_ID
            || self.needs_rebuild.load(Ordering::SeqCst);
        if version.fingerprint != fingerprint || opts.rebuild || old_format {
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
        let initial_build = manifest.docs.is_empty();
        let walked = discover::walk(&self.root, Some(&self.index_dir), &opts);
        let mut report = empty_report(&self.root, &self.index_dir, rebuilt, opts.dry_run);
        for err in &walked.errors {
            push_outcome(
                &mut report,
                &err.path,
                err.reason,
                Some(err.detail.clone()),
                None,
            );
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

        // Files not started before the deadline (or cancellation) are deferred:
        // they keep their old manifest entry, so the next refresh sees them as
        // stale and picks them up.
        let old_paths: std::collections::HashSet<&str> =
            old_by_hash.values().map(String::as_str).collect();
        let extracted: Vec<(Candidate, Option<std::result::Result<Prepared, FileFail>>)> = pool
            .install(|| {
                jobs.par_iter()
                    .map(|cand| {
                        if opts.cancel.is_cancelled() || deadline_hit(&opts) {
                            return (cand.clone(), None);
                        }
                        let prepared =
                            prepare_file(cand, &opts, &old_by_hash, &old_paths, &self.index_dir);
                        (cand.clone(), Some(prepared))
                    })
                    .collect()
            });

        let mut delete_ids: Vec<String> = pending_delete
            .iter()
            .filter_map(|path| manifest.docs.get(path).map(|meta| meta.doc_id.clone()))
            .collect();
        for (cand, prepared) in extracted {
            let Some(prepared) = prepared else {
                continue;
            };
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
                    // A file that used to index and now fails loses its old
                    // chunks, so search cannot return text the file no longer has.
                    if let Some(old) = manifest.docs.get(&cand.rel_path) {
                        if old.chunks > 0 {
                            delete_ids.push(old.doc_id.clone());
                        }
                    }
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
                                content_hash: fail.content_hash.clone().unwrap_or_default(),
                                size: cand.size,
                                mtime_ns: cand.mtime_ns,
                                doc_type: fail.doc_type.unwrap_or_else(|| "text".into()),
                                chunks: 0,
                                best_effort: false,
                                title: String::new(),
                                doc_class: String::new(),
                            },
                        );
                    }
                }
            }
        }

        to_add.sort_by(|a, b| a.meta_path.cmp(&b.meta_path));
        pending_delete.sort();

        // Only the adds that reached a tantivy commit are folded into the
        // manifest. The rest stay at their old entry and are retried.
        let committed = if opts.dry_run {
            to_add.len()
        } else {
            // A first build or rebuild is merged fully so its segment layout
            // (and so its scores) do not depend on batch timing.
            let full = rebuilt || initial_build;
            self.commit_changes(&delete_ids, &to_add, &opts, full)?
        };

        for path in &pending_delete {
            manifest.docs.remove(path);
        }
        for item in &to_add[..committed] {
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
            store::write_options(&self.index_dir, &opts)?;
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
        let manifest = store::load_manifest(&self.index_dir)?;
        let mut opts = self.saved_options();
        opts.threads = 1;
        let walked = discover::walk(&self.root, Some(&self.index_dir), &opts);
        let mut added = 0u64;
        let mut changed = 0u64;
        let mut healed: Vec<(String, String, i64)> = Vec::new();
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
                        healed.push((cand.rel_path.clone(), hash, settled_mtime(&cand)));
                        continue;
                    }
                }
            }
            changed += 1;
        }
        if !healed.is_empty() {
            self.heal_mtimes(&healed);
        }
        let deleted = manifest.docs.keys().filter(|p| !seen.contains(*p)).count() as u64;
        Ok(FreshnessReport {
            stale: added + changed + deleted > 0,
            files_added: added,
            files_changed: changed,
            files_deleted: deleted,
        })
    }

    /// Record revised mtimes for files whose bytes did not change. This runs
    /// only under the writer lock and against a freshly loaded manifest, so it
    /// cannot overwrite a manifest a concurrent `up` just wrote. When the lock
    /// is busy the heal is skipped; the next check repeats it.
    fn heal_mtimes(&self, healed: &[(String, String, i64)]) {
        let Ok(_lock) = DirLock::acquire(
            &self.index_dir.join("lock"),
            Duration::ZERO,
            LockFailure::Skip,
        ) else {
            return;
        };
        let Ok(mut manifest) = store::load_manifest(&self.index_dir) else {
            return;
        };
        let mut changed = false;
        for (path, hash, mtime) in healed {
            if let Some(slot) = manifest.docs.get_mut(path) {
                if &slot.content_hash == hash && slot.mtime_ns != *mtime {
                    slot.mtime_ns = *mtime;
                    changed = true;
                }
            }
        }
        if changed {
            let _ = store::store_manifest(&self.index_dir, &manifest);
        }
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
        let fresh = if self.needs_rebuild.load(Ordering::SeqCst) {
            FreshnessReport {
                stale: true,
                files_added: 0,
                files_changed: 0,
                files_deleted: 0,
            }
        } else {
            self.freshness()?
        };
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
        // Refresh keeps the settings the index was built with. With the
        // defaults it would rebuild any index `up` configured differently.
        let mut update = self.saved_options();
        update.threads = opts.threads;
        update.no_auto_rebuild = opts.no_auto_rebuild;
        update.lock_timeout = opts.timeout;
        update.lock_failure = LockFailure::Skip;
        update.deadline = Some(Instant::now() + opts.timeout);
        update.cancel = opts.cancel.clone();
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
                let after = self.freshness().unwrap_or_else(|_| fresh.clone());
                let status = if after.stale {
                    RefreshStatus::Partial
                } else {
                    RefreshStatus::Refreshed
                };
                Ok(RefreshInfo {
                    status,
                    files_added: fresh.files_added.saturating_sub(after.files_added),
                    files_changed: fresh.files_changed.saturating_sub(after.files_changed),
                    files_deleted: fresh.files_deleted.saturating_sub(after.files_deleted),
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
        self.incompatible_until_rebuilt()?;
        let manifest = store::load_manifest(&self.index_dir)?;
        let (query_terms, hits, total) = self.collect_hits(request, &manifest, None)?;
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

    /// Extract one file inside the indexed root, for callers that pass paths
    /// they did not choose themselves (the MCP `extract` tool). Relative paths
    /// resolve against the root. Paths outside the root (also through a
    /// symlink), the index directory, secret names, default-ignored
    /// directories, non-regular files, and files over the saved
    /// `max_file_size` are refused with [`Error::InvalidRequest`].
    pub fn extract_file(&self, path: &str) -> Result<Document> {
        let opts = self.saved_options();
        let target = discover::confine_path(&self.root, &self.index_dir, path, &opts)?;
        extract(
            target,
            &ExtractOptions {
                include_comments: opts.include_comments,
                include_deletions: opts.include_deletions,
                timeout_per_file: opts.timeout_per_file,
                memory_limit: opts.memory_limit,
            },
        )
    }

    /// Render one hit, or a file position, as Markdown.
    pub fn cat(&self, reference: &CatRef, context: u32) -> Result<CatResult> {
        self.incompatible_until_rebuilt()?;
        let manifest = store::load_manifest(&self.index_dir)?;
        match reference {
            CatRef::HitId(id) => self.cat_hit(&manifest, id, context),
            CatRef::Path(path) => self.cat_path(&manifest, path, CatChunk::First, context),
            CatRef::Located { path, spec } => {
                self.cat_path(&manifest, path, CatChunk::Located(*spec), context)
            }
            CatRef::Symbol { path, symbol } => self.cat_symbol(&manifest, path, symbol, context),
        }
    }

    /// `knowwise status`.
    pub fn status(&self) -> Result<StatusReport> {
        let manifest = store::load_manifest(&self.index_dir)?;
        let version = store::read_version(&self.index_dir)?;
        let last = store::read_last_run(&self.index_dir);
        let mut by_type = std::collections::BTreeMap::new();
        let mut by_class = std::collections::BTreeMap::new();
        let mut chunks = 0u64;
        let mut documents = 0u64;
        for meta in manifest.docs.values() {
            if meta.chunks == 0 {
                continue;
            }
            documents += 1;
            *by_type.entry(meta.doc_type.clone()).or_insert(0) += 1;
            if !meta.doc_class.is_empty() {
                *by_class.entry(meta.doc_class.clone()).or_insert(0) += 1;
            }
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
            by_class: if by_class.is_empty() {
                None
            } else {
                Some(by_class)
            },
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

    /// A clone of the open tantivy index. The handle is an `Arc`, so callers
    /// work without holding the mutex: a long commit does not block search.
    fn current_index(&self) -> Result<tantivy::Index> {
        self.tantivy
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::internal("index closed"))
    }

    fn current_reader(&self) -> Result<IndexReader> {
        self.reader
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::internal("reader closed"))
    }

    fn collect_hits(
        &self,
        request: &SearchRequest,
        manifest: &Manifest,
        symbol_kind: Option<&str>,
    ) -> Result<(Vec<String>, Vec<Hit>, u64)> {
        let (clauses, terms) = tokenize::plan_query(&request.query);
        if clauses.is_empty() {
            return Ok((terms, Vec::new(), 0));
        }
        let by_id: HashMap<&str, (&String, &DocMeta)> = manifest
            .docs
            .iter()
            .map(|(path, meta)| (meta.doc_id.as_str(), (path, meta)))
            .collect();
        // Type and path filters become a doc-id set inside the query, so the
        // candidate cap applies to matching documents only.
        let globs = compile_globs(&request.path_globs)?;
        let filter = if request.types.is_empty() && globs.is_none() {
            None
        } else {
            let allowed: Vec<Term> = manifest
                .docs
                .iter()
                .filter(|(_, meta)| meta.chunks > 0)
                .filter(|(_, meta)| {
                    request.types.is_empty()
                        || DocType::parse(&meta.doc_type)
                            .is_some_and(|t| request.types.contains(&t))
                })
                .filter(|(path, _)| {
                    globs
                        .as_ref()
                        .is_none_or(|g| g.is_match(Path::new(String::as_str(path))))
                })
                .map(|(_, meta)| Term::from_field_text(self.fields.doc_id, &meta.doc_id))
                .collect();
            if allowed.is_empty() {
                return Ok((terms, Vec::new(), 0));
            }
            Some(allowed)
        };
        let query = build_query(&self.fields, &clauses, filter, request, symbol_kind);
        let searcher = self.current_reader()?.searcher();
        let top = searcher
            .search(&query, &TopDocs::with_limit(HIT_CAP).order_by_score())
            .map_err(tv)?;

        // Candidates are checked against the manifest with fast fields. Stored
        // documents (chunk text, locators) are loaded only for the returned page.
        let mut columns: HashMap<u32, FastColumns> = HashMap::new();
        let mut rows: Vec<HitCandidate> = Vec::new();
        for (score, addr) in top {
            let cols = match columns.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::hash_map::Entry::Vacant(slot) => slot.insert(FastColumns::open(
                    searcher.segment_reader(addr.segment_ord),
                )?),
            };
            let doc_id = str_at(&cols.doc_id, addr.doc_id);
            let Some((path, meta)) = by_id.get(doc_id.as_str()) else {
                continue;
            };
            let chunk_ord = cols.chunk_ord.first(addr.doc_id).unwrap_or(u64::MAX);
            // The path-derived doc_id is the same across versions of a file,
            // so the content hash pins the hit to the version in the manifest.
            if chunk_ord >= meta.chunks as u64
                || str_at(&cols.content_hash, addr.doc_id) != meta.content_hash
            {
                continue;
            }
            let mut score = score;
            if request.demote_tests && is_test_path(path) {
                score *= 0.4;
            }
            rows.push(HitCandidate {
                score,
                addr,
                path: String::as_str(path),
                meta,
                chunk_ord,
            });
        }
        rows.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.path.cmp(b.path))
                .then_with(|| a.chunk_ord.cmp(&b.chunk_ord))
        });
        let mut counts: HashMap<&str, u32> = HashMap::new();
        for row in &rows {
            *counts.entry(row.path).or_insert(0) += 1;
        }
        if request.dedupe_docs {
            let mut seen = std::collections::HashSet::new();
            rows.retain(|row| seen.insert(row.path));
        }
        let total = rows.len() as u64;
        let start = request.offset.min(rows.len());
        let end = start.saturating_add(request.limit).min(rows.len());
        let mut hits = Vec::new();
        for (i, row) in rows[start..end].iter().enumerate() {
            let doc: TantivyDocument = searcher.doc(row.addr).map_err(tv)?;
            let chunk_text = text_of(&doc, self.fields.chunk_text);
            let text_line_start = u64_of(&doc, self.fields.text_line_start) as u32;
            let text_line_end = u64_of(&doc, self.fields.text_line_end) as u32;
            let locator: Locator = serde_json::from_str(&text_of(&doc, self.fields.locator))
                .unwrap_or(Locator::Text {
                    line_start: 1,
                    line_end: 1,
                });
            let lines: Vec<&str> = if chunk_text.is_empty() {
                Vec::new()
            } else {
                chunk_text.split('\n').collect()
            };
            let term_hits = line_term_hits(&lines, &terms);
            let window_lines = request.context_lines.unwrap_or(5).max(1) as usize;
            let (ws, we) = crate::chunk::best_line_window(&lines, &term_hits, window_lines);
            let window_start = text_line_start.saturating_add(ws as u32 - 1);
            let window_end = text_line_start
                .saturating_add(we as u32 - 1)
                .min(text_line_end.max(text_line_start));
            let line_map: Vec<crate::chunk::LineSpan> =
                serde_json::from_str(&text_of(&doc, self.fields.line_map)).unwrap_or_default();
            let locator = narrow_locator(&locator, &line_map, ws as u32, we as u32);
            let (snippet, highlights) =
                snippet_and_highlights(&chunk_text, &terms, request.snippet);
            let others = counts.get(row.path).copied().unwrap_or(1).saturating_sub(1);
            let symbol_path = text_of(&doc, self.fields.symbol_path);
            let kind = text_of(&doc, self.fields.kind);
            let language = text_of(&doc, self.fields.lang);
            let signature = text_of(&doc, self.fields.signature);
            let symbol = (!symbol_path.is_empty()).then_some(symbol_path);
            let symbol_source = symbol.as_ref().map(|_| "scanner".to_string());
            hits.push(Hit {
                rank: (start + i + 1) as u32,
                hit_id: hit_id(&row.meta.doc_id, row.chunk_ord),
                score: row.score,
                path: row.path.to_string(),
                doc_type: row.meta.doc_type.clone(),
                best_effort: u64_of(&doc, self.fields.best_effort) != 0,
                title: text_of(&doc, self.fields.title),
                locator,
                text_lines: LineRange {
                    start: window_start,
                    end: window_end.max(window_start),
                },
                snippet,
                highlights,
                more_hits_in_doc: others,
                explain: request.explain.then(|| {
                    format!(
                        "bm25 terms={terms:?} prose body=1 title=2 path=0.5; code symbol=5 filename=5"
                    )
                }),
                symbol,
                kind: (!kind.is_empty()).then_some(kind),
                language: (!language.is_empty()).then_some(language),
                signature: (!signature.is_empty()).then_some(signature),
                symbol_source,
            });
        }
        Ok((terms, hits, total))
    }

    fn cat_hit(&self, manifest: &Manifest, hit_id: &str, context: u32) -> Result<CatResult> {
        let (prefix, ord) = parse_hit_id(hit_id)?;
        let mut matches = manifest
            .docs
            .iter()
            .filter(|(_, meta)| meta.doc_id.starts_with(prefix) && ord < meta.chunks)
            .map(|(path, _)| path.clone());
        let meta_path = matches
            .next()
            .ok_or_else(|| Error::invalid(format!("unknown hit id {hit_id}")))?;
        if matches.next().is_some() {
            return Err(Error::invalid(format!(
                "hit id {hit_id} matches more than one file; search again for a fresh id"
            )));
        }
        self.cat_path(manifest, &meta_path, CatChunk::Ordinal(ord), context)
    }

    fn cat_path(
        &self,
        manifest: &Manifest,
        path: &str,
        selection: CatChunk<'_>,
        context: u32,
    ) -> Result<CatResult> {
        let meta = manifest
            .docs
            .get(path)
            .ok_or_else(|| Error::invalid(format!("path is not in the index: {path}")))?;
        let document = store::load_document(&self.index_dir, &meta.content_hash)?;
        let (_class, _lang, chunks) = codechunk::index_chunks(path, &document);
        let chunk = match selection {
            CatChunk::First => chunks.first(),
            CatChunk::Ordinal(ord) => chunks.iter().find(|chunk| chunk.ordinal == ord),
            CatChunk::Located(spec) => chunks
                .iter()
                .find(|chunk| locator_matches(&chunk.locator, spec)),
            CatChunk::Symbol { path, start } => chunks
                .iter()
                .find(|chunk| chunk.symbol_path == path)
                .or_else(|| {
                    chunks
                        .iter()
                        .find(|chunk| locator_matches(&chunk.locator, LocatorSpec::Line(start)))
                }),
        };
        let Some(chunk) = chunk else {
            return Err(Error::invalid("no chunk matches that locator"));
        };
        let markdown = render_chunk_markdown(path, &chunk.locator, &chunk.text, context, &document);
        Ok(CatResult {
            schema: CAT_SCHEMA.to_string(),
            path: path.to_string(),
            hit_id: Some(hit_id(&meta.doc_id, chunk.ordinal as u64)),
            locator: chunk.locator.clone(),
            markdown,
        })
    }

    /// Apply deletes and adds to tantivy. Returns how many leading entries of
    /// `adds` reached a commit; the caller folds only those into the manifest.
    /// Each file's old chunks are deleted in the same commit as its new ones.
    ///
    /// Segments are merged by tantivy's log merge policy in the background.
    /// A full merge runs only after a full build (`full_merge`) or when more
    /// than `MAX_SEGMENTS` segments have piled up, so an incremental refresh
    /// costs what changed, not the size of the index.
    fn commit_changes(
        &self,
        delete_ids: &[String],
        adds: &[Prepared],
        opts: &UpdateOptions,
        full_merge: bool,
    ) -> Result<usize> {
        let index = self.current_index()?;
        let mut writer: IndexWriter<TantivyDocument> =
            index.writer_with_num_threads(1, 50_000_000).map_err(tv)?;
        for doc_id in delete_ids {
            writer.delete_term(Term::from_field_text(self.fields.doc_id, doc_id));
        }
        let mut committed = adds.len();
        let mut since_commit = 0usize;
        for (i, item) in adds.iter().enumerate() {
            writer.delete_term(Term::from_field_text(self.fields.doc_id, &item.meta.doc_id));
            if item.reason.is_success_index() {
                for chunk in &item.chunk_docs {
                    writer.add_document(chunk.clone()).map_err(tv)?;
                }
            }
            since_commit += 1;
            if since_commit >= BATCH {
                writer.commit().map_err(tv)?;
                since_commit = 0;
                if deadline_hit(opts) || opts.cancel.is_cancelled() {
                    committed = i + 1;
                    break;
                }
            }
        }
        if since_commit > 0 || committed == adds.len() {
            writer.commit().map_err(tv)?;
        }
        let ids = index.searchable_segment_ids().map_err(tv)?;
        // A background log-merge can retire a segment between the id list and
        // this call. That is not a failed index; search is correct either way.
        if ids.len() > 1 && (full_merge || ids.len() > MAX_SEGMENTS) {
            if let Err(err) = writer.merge(&ids).wait() {
                tracing::warn!("segment merge skipped: {err}");
            }
        }
        writer.wait_merging_threads().map_err(tv)?;
        Ok(committed)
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
        self.needs_rebuild.store(false, Ordering::SeqCst);
        self.legacy_format.store(0, Ordering::SeqCst);
        let text_dir = self.index_dir.join("text");
        if text_dir.exists() {
            let _ = std::fs::remove_dir_all(&text_dir);
        }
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

    /// Definitions whose symbol path contains `name`, from the symbol field.
    pub fn find_symbol(
        &self,
        name: &str,
        kind: Option<&str>,
        lang: Option<&str>,
        paths: &[String],
    ) -> Result<FindSymbolResponse> {
        self.incompatible_until_rebuilt()?;
        let mut request = SearchRequest::new(name);
        request.limit = 50;
        request.offset = 0;
        request.kind = Some("definition".into());
        request.lang = lang.map(str::to_string);
        request.path_globs = paths.to_vec();
        request.demote_tests = false;
        let manifest = store::load_manifest(&self.index_dir)?;
        let (_, candidates, _) = self.collect_hits(&request, &manifest, kind)?;
        let needle = name.to_ascii_lowercase();
        let mut hits = Vec::new();
        for hit in candidates {
            let Some(symbol) = hit.symbol else {
                continue;
            };
            let partial = !needle.contains(' ')
                && !symbol.to_ascii_lowercase().contains(&needle)
                && !symbol
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .eq_ignore_ascii_case(name);
            if partial {
                continue;
            }
            let (line_start, line_end) = match &hit.locator {
                Locator::Code {
                    line_start,
                    line_end,
                    ..
                }
                | Locator::Text {
                    line_start,
                    line_end,
                } => (*line_start, *line_end),
                other => {
                    let text = other.line_span_fallback();
                    (text.0, text.1)
                }
            };
            let parent = symbol
                .rsplit_once('.')
                .map(|(parent, _)| parent.to_string());
            hits.push(SymbolHit {
                path: hit.path,
                symbol,
                kind: hit.kind.unwrap_or_default(),
                language: hit.language.unwrap_or_default(),
                signature: hit.signature.unwrap_or_default(),
                line_start,
                line_end,
                parent,
                score: hit.score,
            });
        }
        Ok(FindSymbolResponse {
            schema: FIND_SCHEMA.to_string(),
            name: name.to_string(),
            hits,
        })
    }

    /// Symbols in one file, from a fresh scanner pass over the file bytes.
    pub fn outline(&self, path: &str) -> Result<OutlineReport> {
        self.incompatible_until_rebuilt()?;
        let opts = self.saved_options();
        let target = discover::confine_path(&self.root, &self.index_dir, path, &opts)?;
        let bytes = std::fs::read(&target)?;
        let text = extract::decode_with_label(&bytes, None);
        let language = crate::route::language_hint(Path::new(path)).map(str::to_string);
        let symbols = crate::symbols::scan(&text, language.as_deref());
        Ok(OutlineReport {
            schema: OUTLINE_SCHEMA.to_string(),
            path: path.to_string(),
            language,
            symbol_source: "scanner".into(),
            symbols: symbols
                .into_iter()
                .map(|sym| OutlineSymbol {
                    name: sym.name,
                    symbol: sym.path,
                    kind: sym.kind,
                    line_start: sym.line_start,
                    line_end: sym.line_end,
                    signature: sym.signature,
                    parent: sym.parent,
                })
                .collect(),
        })
    }

    /// Why a path would be indexed as prose or code.
    pub fn explain_route(&self, path: &str) -> Result<RouteReport> {
        let opts = self.saved_options();
        let target = discover::confine_path(&self.root, &self.index_dir, path, &opts)?;
        let detected = sniff::detect(&target);
        let route = crate::route::explain(Path::new(path), &detected);
        Ok(RouteReport {
            schema: ROUTE_SCHEMA.to_string(),
            path: path.to_string(),
            class: route.class.as_str().to_string(),
            language: route.language,
            chunker: route.chunker.to_string(),
            analyzer: route.analyzer.to_string(),
            why: route.why,
        })
    }

    fn cat_symbol(
        &self,
        manifest: &Manifest,
        path: &str,
        symbol: &str,
        context: u32,
    ) -> Result<CatResult> {
        let report = self.outline(path)?;
        let found = report.symbols.iter().find(|sym| {
            sym.symbol.eq_ignore_ascii_case(symbol)
                || sym
                    .symbol
                    .rsplit('.')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(symbol))
        });
        let Some(found) = found else {
            return Err(Error::invalid(format!("no symbol `{symbol}` in {path}")));
        };
        self.cat_path(
            manifest,
            path,
            CatChunk::Symbol {
                path: &found.symbol,
                start: found.line_start,
            },
            context,
        )
    }
}

trait LineSpanFallback {
    fn line_span_fallback(&self) -> (u32, u32);
}

impl LineSpanFallback for Locator {
    fn line_span_fallback(&self) -> (u32, u32) {
        match self {
            Locator::Markdown {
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
            } => (*line_start, *line_end),
            _ => (1, 1),
        }
    }
}

/// A search candidate that passed the manifest check.
struct HitCandidate<'m> {
    score: f32,
    addr: tantivy::DocAddress,
    path: &'m str,
    meta: &'m DocMeta,
    chunk_ord: u64,
}

/// Fast-field columns of one segment.
struct FastColumns {
    doc_id: tantivy::columnar::StrColumn,
    content_hash: tantivy::columnar::StrColumn,
    chunk_ord: tantivy::columnar::Column<u64>,
}

impl FastColumns {
    fn open(segment: &tantivy::SegmentReader) -> Result<Self> {
        let fast = segment.fast_fields();
        let missing = |name: &str| Error::IncompatibleIndex {
            reason: format!("fast field {name} is missing"),
        };
        Ok(Self {
            doc_id: fast
                .str("doc_id")
                .map_err(tv)?
                .ok_or_else(|| missing("doc_id"))?,
            content_hash: fast
                .str("content_hash")
                .map_err(tv)?
                .ok_or_else(|| missing("content_hash"))?,
            chunk_ord: fast.u64("chunk_ord").map_err(tv)?,
        })
    }
}

fn str_at(column: &tantivy::columnar::StrColumn, doc: tantivy::DocId) -> String {
    let mut out = String::new();
    if let Some(ord) = column.term_ords(doc).next() {
        let _ = column.ord_to_str(ord, &mut out);
    }
    out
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
    /// Set when the file was hashed before it failed, so it is not hashed again.
    content_hash: Option<String>,
}

fn prepare_file(
    cand: &Candidate,
    opts: &UpdateOptions,
    old_by_hash: &HashMap<String, String>,
    old_paths: &std::collections::HashSet<&str>,
    index_dir: &Path,
) -> std::result::Result<Prepared, FileFail> {
    let doc_id = content_id(&cand.rel_path);
    let hash = match hash_candidate(cand) {
        Ok(h) => h,
        Err(err) => {
            let reason = if err.kind() == std::io::ErrorKind::PermissionDenied {
                ReasonCode::PermissionDenied
            } else {
                ReasonCode::IoError
            };
            return Err(FileFail {
                reason,
                detail: Some(err.to_string()),
                doc_type: None,
                content_hash: None,
            });
        }
    };
    let detected = sniff::detect(&cand.abs_path);
    if let Some(reason) = skip_generated(cand, opts, &detected) {
        return Err(reason);
    }
    if let Some(filter) = &opts.types {
        if let Some(kind) = detected_type(&detected) {
            if !filter.contains(&kind) {
                return Err(FileFail {
                    reason: ReasonCode::Unsupported,
                    detail: Some("filtered".into()),
                    doc_type: Some(kind.as_str().to_string()),
                    content_hash: Some(hash.clone()),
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
        if old_paths.contains(cand.rel_path.as_str()) || old_by_hash.contains_key(&hash) {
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
            content_hash: Some(hash),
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
    let (class, lang, chunks) = codechunk::index_chunks(&cand.rel_path, &document);
    let fields = schema_fields();
    let mut chunk_docs = Vec::new();
    for chunk in &chunks {
        let mut doc = TantivyDocument::new();
        doc.add_text(fields.body, &chunk.text);
        doc.add_text(fields.title, &chunk.title);
        doc.add_text(fields.path, &cand.rel_path);
        if class == crate::route::DocClass::Code {
            doc.add_text(fields.code, &chunk.text);
            doc.add_text(fields.filename, &cand.rel_path);
        }
        if !chunk.symbol_path.is_empty() {
            doc.add_text(fields.symbol, &chunk.symbol_path);
            doc.add_u64(fields.is_def, 1);
        } else {
            doc.add_u64(fields.is_def, 0);
        }
        if !chunk.parent.is_empty() {
            doc.add_text(fields.parent, &chunk.parent);
        }
        doc.add_text(fields.lang, lang.as_deref().unwrap_or(""));
        doc.add_text(fields.kind, &chunk.kind);
        doc.add_text(fields.doc_class, class.as_str());
        doc.add_text(fields.symbol_path, &chunk.symbol_path);
        doc.add_text(fields.signature, &chunk.signature);
        doc.add_text(fields.doc_id, &doc_id);
        doc.add_text(fields.content_hash, &hash);
        doc.add_text(fields.doc_type, document.doc_type.as_str());
        doc.add_text(fields.chunk_text, &chunk.text);
        let locator = serde_json::to_string(&chunk.locator).unwrap_or_else(|_| "{}".into());
        doc.add_text(fields.locator, &locator);
        let line_map = serde_json::to_string(&chunk.line_map).unwrap_or_else(|_| "[]".into());
        doc.add_text(fields.line_map, &line_map);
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
            doc_class: class.as_str().to_string(),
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
    let code_indexed = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(CODE_TOKENIZER_ID)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let symbol_indexed = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(CODE_TOKENIZER_ID)
            .set_index_option(IndexRecordOption::WithFreqs),
    );
    let path_opts = TextOptions::default()
        .set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(PATH_TOKENIZER_ID)
                .set_index_option(IndexRecordOption::WithFreqs),
        )
        .set_stored();
    builder.add_text_field("body", indexed);
    builder.add_text_field("title", stored_text.clone());
    builder.add_text_field("path", path_opts.clone());
    builder.add_text_field("code", code_indexed);
    builder.add_text_field("symbol", symbol_indexed.clone());
    builder.add_text_field("parent", symbol_indexed);
    builder.add_text_field("filename", path_opts);
    builder.add_text_field("doc_id", STRING | STORED | FAST);
    builder.add_text_field("content_hash", STRING | STORED | FAST);
    builder.add_text_field("doc_type", STRING | STORED);
    builder.add_text_field("chunk_text", STORED);
    builder.add_text_field("locator", STORED);
    builder.add_text_field("line_map", STORED);
    builder.add_text_field("lang", STRING | STORED);
    builder.add_text_field("kind", STRING | STORED);
    builder.add_text_field("doc_class", STRING | STORED);
    builder.add_text_field("symbol_path", STRING | STORED);
    builder.add_text_field("signature", STORED);
    let number = NumericOptions::default().set_stored().set_indexed();
    builder.add_u64_field("chunk_ord", number.clone().set_fast());
    builder.add_u64_field("text_line_start", number.clone());
    builder.add_u64_field("text_line_end", number.clone());
    builder.add_u64_field("block_start", number.clone());
    builder.add_u64_field("block_end", number.clone());
    builder.add_u64_field("best_effort", number.clone());
    builder.add_u64_field("is_def", number.set_fast());
    let _ = INDEXED;
    builder.build()
}

fn fields_of(schema: Schema) -> Fields {
    fields_of_checked(&schema).expect("schema built by this crate has every field")
}

fn fields_of_checked(schema: &Schema) -> Option<Fields> {
    Some(Fields {
        body: schema.get_field("body").ok()?,
        title: schema.get_field("title").ok()?,
        path: schema.get_field("path").ok()?,
        doc_id: schema.get_field("doc_id").ok()?,
        doc_type: schema.get_field("doc_type").ok()?,
        chunk_text: schema.get_field("chunk_text").ok()?,
        locator: schema.get_field("locator").ok()?,
        chunk_ord: schema.get_field("chunk_ord").ok()?,
        text_line_start: schema.get_field("text_line_start").ok()?,
        text_line_end: schema.get_field("text_line_end").ok()?,
        block_start: schema.get_field("block_start").ok()?,
        block_end: schema.get_field("block_end").ok()?,
        best_effort: schema.get_field("best_effort").ok()?,
        content_hash: schema.get_field("content_hash").ok()?,
        line_map: schema.get_field("line_map").ok()?,
        code: schema.get_field("code").ok()?,
        symbol: schema.get_field("symbol").ok()?,
        parent: schema.get_field("parent").ok()?,
        filename: schema.get_field("filename").ok()?,
        lang: schema.get_field("lang").ok()?,
        kind: schema.get_field("kind").ok()?,
        doc_class: schema.get_field("doc_class").ok()?,
        symbol_path: schema.get_field("symbol_path").ok()?,
        signature: schema.get_field("signature").ok()?,
        is_def: schema.get_field("is_def").ok()?,
    })
}

fn build_query(
    fields: &Fields,
    clauses: &[tokenize::QueryClause],
    allowed_docs: Option<Vec<Term>>,
    request: &SearchRequest,
    symbol_kind: Option<&str>,
) -> BooleanQuery {
    let mut prose: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    let mut code: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for clause in clauses {
        let boost = clause.boost;
        for term in &clause.body_terms {
            prose.push(should_term(fields.body, term, 1.0 * boost));
            prose.push(should_term(fields.title, term, 2.0 * boost));
        }
        for term in &clause.path_terms {
            prose.push(should_term(fields.path, term, 0.5 * boost));
        }
        for term in &clause.code_whole {
            code.push(should_term(fields.code, term, 1.0 * boost));
            code.push(should_term(fields.symbol, term, 5.0 * boost));
            code.push(should_term(fields.filename, term, 5.0 * boost));
        }
        // Parts of one identifier have to appear together. A shared tail
        // such as "marker" must not retrieve a different identifier.
        if clause.code_parts.len() >= 2 {
            code.push(should_all(fields.code, &clause.code_parts, 0.35 * boost));
            code.push(should_all(fields.symbol, &clause.code_parts, 1.5 * boost));
            code.push(should_all(fields.parent, &clause.code_parts, 1.5 * boost));
        } else {
            for term in &clause.code_parts {
                code.push(should_term(fields.code, term, 0.35 * boost));
                code.push(should_term(fields.symbol, term, 1.5 * boost));
                code.push(should_term(fields.parent, term, 1.5 * boost));
            }
        }
        if clause.phrase.len() >= 2 {
            let terms: Vec<Term> = clause
                .phrase
                .iter()
                .map(|term| Term::from_field_text(fields.code, term))
                .collect();
            code.push((
                Occur::Should,
                Box::new(BoostQuery::new(
                    Box::new(PhraseQuery::new(terms)),
                    0.8 * boost,
                )),
            ));
        }
    }
    let scoring: Box<dyn Query> = match (prose.is_empty(), code.is_empty()) {
        (false, false) => Box::new(DisjunctionMaxQuery::with_tie_breaker(
            vec![
                Box::new(BooleanQuery::new(prose)),
                Box::new(BooleanQuery::new(code)),
            ],
            0.1,
        )),
        (false, true) => Box::new(BooleanQuery::new(prose)),
        (true, false) => Box::new(BooleanQuery::new(code)),
        (true, true) => Box::new(BooleanQuery::new(Vec::new())),
    };
    let mut must: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, scoring)];
    if let Some(allowed) = allowed_docs {
        let filter = ConstScoreQuery::new(Box::new(TermSetQuery::new(allowed)), 0.0);
        must.push((Occur::Must, Box::new(filter)));
    }
    if let Some(lang) = &request.lang {
        if !lang.is_empty() {
            must.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(fields.lang, lang),
                    IndexRecordOption::Basic,
                )),
            ));
        }
    }
    if request.kind.as_deref() == Some("definition") {
        must.push((
            Occur::Must,
            Box::new(TermQuery::new(
                Term::from_field_u64(fields.is_def, 1),
                IndexRecordOption::Basic,
            )),
        ));
    }
    if let Some(kind) = symbol_kind {
        let query = TermQuery::new(
            Term::from_field_text(fields.kind, &kind.to_ascii_lowercase()),
            IndexRecordOption::Basic,
        );
        must.push((
            Occur::Must,
            Box::new(ConstScoreQuery::new(Box::new(query), 0.0)),
        ));
    }
    BooleanQuery::new(must)
}

fn should_all(
    field: tantivy::schema::Field,
    terms: &[String],
    boost: f32,
) -> (Occur, Box<dyn Query>) {
    let must = terms
        .iter()
        .map(|term| {
            let query = TermQuery::new(
                Term::from_field_text(field, term),
                IndexRecordOption::WithFreqs,
            );
            (Occur::Must, Box::new(query) as Box<dyn Query>)
        })
        .collect();
    (
        Occur::Should,
        Box::new(BoostQuery::new(Box::new(BooleanQuery::new(must)), boost)),
    )
}

fn should_term(field: tantivy::schema::Field, term: &str, boost: f32) -> (Occur, Box<dyn Query>) {
    let query = TermQuery::new(
        Term::from_field_text(field, term),
        IndexRecordOption::WithFreqs,
    );
    (
        Occur::Should,
        Box::new(BoostQuery::new(Box::new(query), boost)),
    )
}

fn old_index_message(index_dir: &Path, root: &Path, format: u32) -> Error {
    Error::IncompatibleIndex {
        reason: format!(
            "index at {} was built by an older KnowWise (format {format}). Run: knowwise up --rebuild [{}]",
            index_dir.display(),
            root.display()
        ),
    }
}

fn is_test_path(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    if lower
        .split('/')
        .any(|part| matches!(part, "tests" | "test" | "__tests__" | "testing"))
    {
        return true;
    }
    let name = lower.rsplit('/').next().unwrap_or("");
    name.starts_with("test_")
        || name.ends_with("_test.py")
        || name.ends_with("_test.go")
        || name.ends_with("_test.rs")
        || name.ends_with(".test.js")
        || name.ends_with(".spec.js")
        || name.ends_with(".spec.ts")
        || name.ends_with("_spec.rb")
}

fn skip_generated(cand: &Candidate, opts: &UpdateOptions, detected: &Detected) -> Option<FileFail> {
    if !matches!(detected, Detected::Text(_)) {
        return None;
    }
    if !opts.include_generated {
        if let Some(why) = sniff::generated_name(&cand.abs_path) {
            return Some(FileFail {
                reason: ReasonCode::Generated,
                detail: Some(why.into()),
                doc_type: detected_type(detected).map(|t| t.as_str().to_string()),
                content_hash: None,
            });
        }
    }
    let meta = std::fs::metadata(&cand.abs_path).ok()?;
    if meta.len() > 8 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&cand.abs_path).ok()?;
    let why = sniff::text_problem(&bytes, opts.include_generated)?;
    let reason = if why == "binary" {
        ReasonCode::Unsupported
    } else {
        ReasonCode::Generated
    };
    Some(FileFail {
        reason,
        detail: Some(why.into()),
        doc_type: detected_type(detected).map(|t| t.as_str().to_string()),
        content_hash: None,
    })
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
            }
            | Locator::Code {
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
    store::write_options(index_dir, opts)?;
    store::write_root_json(index_dir, root)?;
    store::write_config_mirror(index_dir, opts)?;
    Ok(())
}

/// Hit ids carry 16 hex characters (64 bits) of the doc id.
fn hit_id(doc_id: &str, ordinal: u64) -> String {
    format!("h_{}:{ordinal}", &doc_id[..16.min(doc_id.len())])
}

/// Create or adopt the index directory without damaging a directory the user
/// pointed `--index-dir` at. Only an empty or new directory, or an existing
/// KnowWise index, is accepted; it is then restricted to `0700` and given a
/// `.gitignore` of `*` if it has none.
fn prepare_index_dir(root: &Path, index_dir: &Path) -> Result<()> {
    if index_dir.exists() {
        let canon = std::fs::canonicalize(index_dir)?;
        if root.starts_with(&canon) {
            return Err(Error::invalid(format!(
                "index directory {} is the indexed folder or one of its parents",
                index_dir.display()
            )));
        }
        let is_index = index_dir.join(store::VERSION_NAME).is_file();
        let empty = std::fs::read_dir(index_dir)?.next().is_none();
        if !is_index && !empty {
            return Err(Error::invalid(format!(
                "{} exists and is not a KnowWise index; use a new or empty directory",
                index_dir.display()
            )));
        }
    }
    std::fs::create_dir_all(index_dir)?;
    discover::restrict_dir(index_dir);
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(index_dir.join(".gitignore"))
    {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(b"*\n")?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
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
                Err(std::fs::TryLockError::WouldBlock) => {
                    if start.elapsed() >= timeout {
                        let _ = failure;
                        return Err(Error::Locked);
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
                Err(std::fs::TryLockError::Error(err)) => return Err(Error::Io(err)),
            }
        }
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
