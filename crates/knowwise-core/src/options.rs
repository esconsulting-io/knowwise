//! Requests and options for the public entry points.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::model::{CancellationToken, ProgressFn};
use crate::DocType;

/// Where an index lives.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum IndexLocation {
    /// Walk parents of `start` looking for `.knowwise/`, the way git finds `.git`.
    Discover { start: PathBuf },
    /// An explicit index directory. The indexed root is read from `root.json`.
    Dir(PathBuf),
}

/// Options for [`crate::Index::create`].
#[derive(Debug, Clone)]
pub struct IndexOptions {
    /// Override `<root>/.knowwise`. The directory is created.
    pub index_dir: Option<PathBuf>,
    pub threads: usize,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            index_dir: None,
            threads: default_threads(),
        }
    }
}

impl IndexOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn index_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.index_dir = Some(dir.into());
        self
    }
}

/// What to do when the writer lock cannot be acquired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LockFailure {
    /// `up`: return [`crate::Error::Locked`].
    Error,
    /// `search`: keep the newest snapshot and report `skipped_locked`.
    Skip,
}

/// Options for [`crate::Index::update`] (`knowwise up`).
#[derive(Clone)]
pub struct UpdateOptions {
    pub rebuild: bool,
    /// Plan an update without committing persistent index data to an existing index.
    pub dry_run: bool,
    pub max_file_size: u64,
    pub types: Option<Vec<DocType>>,
    pub include_comments: bool,
    pub include_deletions: bool,
    pub hidden: bool,
    pub no_ignore: bool,
    pub no_default_ignores: bool,
    pub follow_symlinks: bool,
    pub allow_outside_root: bool,
    pub timeout_per_file: Duration,
    pub no_auto_rebuild: bool,
    pub store_text: bool,
    /// Cap on decompressed bytes for one container (zip bomb defense).
    pub memory_limit: u64,
    pub threads: usize,
    pub lock_timeout: Duration,
    /// Stop starting new batches at this instant. `None` means no cap.
    pub deadline: Option<Instant>,
    pub cancel: CancellationToken,
    pub progress: Option<ProgressFn>,
    pub lock_failure: LockFailure,
    /// Index minified, generated, and lockfiles that are skipped by default.
    pub include_generated: bool,
}

impl std::fmt::Debug for UpdateOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateOptions")
            .field("rebuild", &self.rebuild)
            .field("dry_run", &self.dry_run)
            .field("threads", &self.threads)
            .field("max_file_size", &self.max_file_size)
            .finish_non_exhaustive()
    }
}

impl Default for UpdateOptions {
    fn default() -> Self {
        Self {
            rebuild: false,
            dry_run: false,
            max_file_size: 256 * 1024 * 1024,
            types: None,
            include_comments: false,
            include_deletions: false,
            hidden: false,
            no_ignore: false,
            no_default_ignores: false,
            follow_symlinks: false,
            allow_outside_root: false,
            timeout_per_file: Duration::from_secs(30),
            no_auto_rebuild: false,
            store_text: true,
            memory_limit: 64 * 1024 * 1024,
            threads: default_threads(),
            lock_timeout: Duration::from_secs(30),
            deadline: None,
            cancel: CancellationToken::new(),
            progress: None,
            lock_failure: LockFailure::Error,
            include_generated: false,
        }
    }
}

/// The subset of [`UpdateOptions`] that decides what an index contains. It is
/// saved in the index directory by every update and reloaded by refresh,
/// freshness checks and [`crate::Index::saved_options`], so a search-time
/// refresh keeps the settings `up` was given instead of the defaults.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct SavedOptions {
    pub max_file_size: u64,
    pub types: Option<Vec<DocType>>,
    pub include_comments: bool,
    pub include_deletions: bool,
    pub hidden: bool,
    pub no_ignore: bool,
    pub no_default_ignores: bool,
    pub follow_symlinks: bool,
    pub allow_outside_root: bool,
    pub timeout_per_file_ms: u64,
    pub store_text: bool,
    pub memory_limit: u64,
    #[serde(default)]
    pub include_generated: bool,
}

impl Default for SavedOptions {
    fn default() -> Self {
        Self::from_update(&UpdateOptions::default())
    }
}

impl SavedOptions {
    pub fn from_update(opts: &UpdateOptions) -> Self {
        Self {
            max_file_size: opts.max_file_size,
            types: opts.types.clone(),
            include_comments: opts.include_comments,
            include_deletions: opts.include_deletions,
            hidden: opts.hidden,
            no_ignore: opts.no_ignore,
            no_default_ignores: opts.no_default_ignores,
            follow_symlinks: opts.follow_symlinks,
            allow_outside_root: opts.allow_outside_root,
            timeout_per_file_ms: opts.timeout_per_file.as_millis().min(u64::MAX as u128) as u64,
            store_text: opts.store_text,
            memory_limit: opts.memory_limit,
            include_generated: opts.include_generated,
        }
    }

    /// Copy the saved content settings onto `opts`, keeping its run controls
    /// (threads, deadline, lock behaviour, cancellation, progress).
    pub fn apply_to(&self, opts: &mut UpdateOptions) {
        opts.max_file_size = self.max_file_size;
        opts.types = self.types.clone();
        opts.include_comments = self.include_comments;
        opts.include_deletions = self.include_deletions;
        opts.hidden = self.hidden;
        opts.no_ignore = self.no_ignore;
        opts.no_default_ignores = self.no_default_ignores;
        opts.follow_symlinks = self.follow_symlinks;
        opts.allow_outside_root = self.allow_outside_root;
        opts.timeout_per_file = Duration::from_millis(self.timeout_per_file_ms);
        opts.store_text = self.store_text;
        opts.memory_limit = self.memory_limit;
        opts.include_generated = self.include_generated;
    }
}

/// How `search` treats a stale index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefreshMode {
    /// Check, and if stale run one incremental update capped by `timeout`.
    /// `timeout == 0` checks and does not update.
    Auto { timeout: Duration },
    /// Skip the check and the update. `stale` is reported as `null`.
    Disabled,
}

/// Passed to [`crate::Index::refresh`].
#[derive(Debug, Clone)]
pub struct RefreshOptions {
    pub timeout: Duration,
    pub cancel: CancellationToken,
    pub threads: usize,
    pub no_auto_rebuild: bool,
}

impl Default for RefreshOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            cancel: CancellationToken::new(),
            threads: default_threads(),
            no_auto_rebuild: false,
        }
    }
}

/// Snippet bounding. The character and line modes are mutually exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnippetMode {
    Chars(usize),
    Lines(usize),
    FullChunk,
}

/// A keyword search.
#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub query: String,
    pub limit: usize,
    pub offset: usize,
    pub types: Vec<DocType>,
    pub path_globs: Vec<String>,
    pub snippet: SnippetMode,
    pub dedupe_docs: bool,
    pub explain: bool,
    pub refresh: RefreshMode,
    pub no_auto_rebuild: bool,
    pub threads: usize,
    pub cancel: CancellationToken,
    /// Only this language, such as `python` or `rust`.
    pub lang: Option<String>,
    /// `definition` keeps symbol chunks. `any` is the default.
    pub kind: Option<String>,
    /// Snippet window in source lines. `None` keeps the default of five.
    pub context_lines: Option<u32>,
    /// Multiply scores of test paths by 0.4. On by default.
    pub demote_tests: bool,
}

impl SearchRequest {
    /// Keywords, default limit 10, 240-character snippets, 10s auto-refresh.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            limit: 10,
            offset: 0,
            types: Vec::new(),
            path_globs: Vec::new(),
            snippet: SnippetMode::Chars(240),
            dedupe_docs: false,
            explain: false,
            refresh: RefreshMode::Auto {
                timeout: Duration::from_secs(10),
            },
            no_auto_rebuild: false,
            threads: default_threads(),
            cancel: CancellationToken::new(),
            lang: None,
            kind: None,
            context_lines: None,
            demote_tests: true,
        }
    }
}

/// Reference accepted by [`crate::Index::cat`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CatRef {
    HitId(String),
    Path(String),
    Located {
        path: String,
        spec: LocatorSpec,
    },
    /// `path::Class.method`, resolved by the symbol scanner.
    Symbol {
        path: String,
        symbol: String,
    },
}

impl CatRef {
    /// Parse what a person or an agent typed: a hit id (`h_<hex>:<n>`), a
    /// path, or a path with a locator (`notes.pdf#page=2`, `#paragraph=`,
    /// `#line=`, `#slide=`). The CLI and the MCP server share this parser.
    pub fn parse(reference: &str) -> crate::Result<Self> {
        if reference.starts_with("h_") && reference.contains(':') {
            return Ok(CatRef::HitId(reference.to_string()));
        }
        if let Some((path, symbol)) = reference.split_once("::") {
            if !path.is_empty() && !symbol.is_empty() && !symbol.contains('#') {
                return Ok(CatRef::Symbol {
                    path: path.to_string(),
                    symbol: symbol.to_string(),
                });
            }
        }
        let Some((path, spec)) = reference.rsplit_once('#') else {
            return Ok(CatRef::Path(reference.to_string()));
        };
        let Some((kind, value)) = spec.split_once('=') else {
            return Ok(CatRef::Path(reference.to_string()));
        };
        let n: u32 = value
            .parse()
            .map_err(|_| crate::Error::invalid(format!("locator value is not a number: {spec}")))?;
        let spec = match kind {
            "page" => LocatorSpec::Page(n),
            "paragraph" => LocatorSpec::Paragraph(n),
            "line" => LocatorSpec::Line(n),
            "slide" => LocatorSpec::Slide(n),
            other => {
                return Err(crate::Error::invalid(format!(
                    "unknown locator `{other}` (expected page, paragraph, line, slide)"
                )))
            }
        };
        Ok(CatRef::Located {
            path: path.to_string(),
            spec,
        })
    }
}

/// A coarse locator typed by a person or an agent (`file.pdf#page=2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LocatorSpec {
    Line(u32),
    Page(u32),
    Paragraph(u32),
    Slide(u32),
}

/// Options for [`crate::extract`].
#[derive(Debug, Clone)]
pub struct ExtractOptions {
    pub include_comments: bool,
    pub include_deletions: bool,
    pub timeout_per_file: Duration,
    pub memory_limit: u64,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            include_comments: false,
            include_deletions: false,
            timeout_per_file: Duration::from_secs(30),
            memory_limit: 64 * 1024 * 1024,
        }
    }
}

pub fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

pub fn parse_include(spec: &str) -> crate::Result<(bool, bool)> {
    let mut comments = false;
    let mut deletions = false;
    for part in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        match part {
            "comments" => comments = true,
            "deletions" => deletions = true,
            other => {
                return Err(crate::Error::invalid(format!(
                    "unknown --include value `{other}` (expected comments, deletions)"
                )));
            }
        }
    }
    Ok((comments, deletions))
}

pub fn parse_types(spec: &str) -> crate::Result<Vec<DocType>> {
    let mut out = Vec::new();
    for part in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        let Some(t) = DocType::parse(part) else {
            return Err(crate::Error::invalid(format!("unknown type `{part}`")));
        };
        if !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}

/// Parse `10`, `10s`, `500ms`, `2m`. A bare number is seconds.
pub fn parse_duration(spec: &str) -> crate::Result<Duration> {
    let spec = spec.trim();
    let (num, unit) = if let Some(rest) = spec.strip_suffix("ms") {
        (rest, "ms")
    } else if let Some(rest) = spec.strip_suffix('s') {
        (rest, "s")
    } else if let Some(rest) = spec.strip_suffix('m') {
        (rest, "m")
    } else if let Some(rest) = spec.strip_suffix('h') {
        (rest, "h")
    } else {
        (spec, "s")
    };
    let value: u64 = num.parse().map_err(|_| {
        crate::Error::invalid(format!("invalid duration `{spec}` (try 10s, 500ms, 2m)"))
    })?;
    Ok(match unit {
        "ms" => Duration::from_millis(value),
        "s" => Duration::from_secs(value),
        "m" => Duration::from_secs(value.saturating_mul(60)),
        "h" => Duration::from_secs(value.saturating_mul(3600)),
        _ => unreachable!(),
    })
}

pub(crate) fn config_fingerprint(opts: &UpdateOptions) -> String {
    let mut types: Vec<&str> = opts
        .types
        .as_ref()
        .map(|t| t.iter().map(|d| d.as_str()).collect())
        .unwrap_or_else(|| vec!["*"]);
    types.sort_unstable();
    let raw = format!(
        "fmt={}|tok={}|code={}|path={}|route={}|scan={}|min={}|max={}|comments={}|deletions={}|store={}|maxfile={}|mem={}|types={}|generated={}",
        crate::INDEX_FORMAT,
        crate::TOKENIZER_ID,
        crate::CODE_TOKENIZER_ID,
        crate::PATH_TOKENIZER_ID,
        crate::ROUTING_VERSION,
        crate::SCANNER_VERSION,
        crate::CHUNK_MIN_TOKENS,
        crate::CHUNK_MAX_TOKENS,
        opts.include_comments as u8,
        opts.include_deletions as u8,
        opts.store_text as u8,
        opts.max_file_size,
        opts.memory_limit,
        types.join(","),
        opts.include_generated as u8
    );
    blake3::hash(raw.as_bytes()).to_hex().to_string()
}

#[allow(dead_code)]
pub(crate) fn normalize_rel(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().replace('\\', "/")),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
