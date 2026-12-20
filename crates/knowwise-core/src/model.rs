//! Document model, locators, and the JSON shapes shared by the CLI and MCP server.

use serde::{Deserialize, Serialize};

/// `knowwise.search/v1`
pub const SEARCH_SCHEMA: &str = "knowwise.search/v1";
/// `knowwise.status/v1`
pub const STATUS_SCHEMA: &str = "knowwise.status/v1";
/// `knowwise.error/v1`
pub const ERROR_SCHEMA: &str = "knowwise.error/v1";
/// `knowwise.document/v1`
pub const DOCUMENT_SCHEMA: &str = "knowwise.document/v1";
/// `knowwise.up/v1`
pub const UP_SCHEMA: &str = "knowwise.up/v1";
/// `knowwise.cat/v1`
pub const CAT_SCHEMA: &str = "knowwise.cat/v1";
/// `knowwise.formats/v1`
pub const FORMATS_SCHEMA: &str = "knowwise.formats/v1";

pub const INDEX_FORMAT: u32 = 4;
pub const TOKENIZER_ID: &str = "en-v1";
/// Identifier tokenizer. Whole token plus parts, no stemming.
pub const CODE_TOKENIZER_ID: &str = "code-v1";
/// Path tokenizer. Splits separators and camelCase and keeps the file stem.
pub const PATH_TOKENIZER_ID: &str = "path_v2";
/// Bumped when the prose allowlist or the binary sniff changes.
pub const ROUTING_VERSION: u32 = 1;
/// Bumped when symbol scanning or symbol chunk identities change.
pub const SCANNER_VERSION: u32 = 2;
pub const FIND_SCHEMA: &str = "knowwise.find/v1";
pub const OUTLINE_SCHEMA: &str = "knowwise.outline/v1";
pub const ROUTE_SCHEMA: &str = "knowwise.route/v1";
/// Kept in the config fingerprint for compatibility. Blocks are packed up to
/// [`CHUNK_MAX_TOKENS`] within a container; there is no lower bound.
pub const CHUNK_MIN_TOKENS: u32 = 32;
/// Blocks in one container are packed into chunks of at most this many tokens.
pub const CHUNK_MAX_TOKENS: u32 = 512;

/// Kind of document KnowWise indexed or detected.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocType {
    Text,
    Markdown,
    Csv,
    Tsv,
    Html,
    Pdf,
    Docx,
    Pptx,
    Pages,
    Key,
}

impl DocType {
    pub fn as_str(self) -> &'static str {
        match self {
            DocType::Text => "text",
            DocType::Markdown => "markdown",
            DocType::Csv => "csv",
            DocType::Tsv => "tsv",
            DocType::Html => "html",
            DocType::Pdf => "pdf",
            DocType::Docx => "docx",
            DocType::Pptx => "pptx",
            DocType::Pages => "pages",
            DocType::Key => "key",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "text" | "txt" | "log" => DocType::Text,
            "markdown" | "md" | "mdx" => DocType::Markdown,
            "csv" => DocType::Csv,
            "tsv" => DocType::Tsv,
            "html" | "htm" | "xhtml" => DocType::Html,
            "pdf" => DocType::Pdf,
            "docx" | "docm" => DocType::Docx,
            "pptx" | "pptm" => DocType::Pptx,
            "pages" => DocType::Pages,
            "key" | "keynote" => DocType::Key,
            _ => return None,
        })
    }
}

impl std::fmt::Display for DocType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a file was not indexed as a normal success.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    Ok,
    OkBestEffort,
    Unchanged,
    LegacyUnsupported,
    Unsupported,
    TooLarge,
    Encrypted,
    NoTextLayer,
    Partial,
    Corrupt,
    Timeout,
    ResourceLimit,
    ExtractorPanic,
    PermissionDenied,
    IoError,
    SymlinkLoop,
    OutsideRoot,
    IgnoredSecret,
    /// Minified, generated, or a lockfile. Re-included with `--include-generated`.
    Generated,
}

impl ReasonCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ReasonCode::Ok => "ok",
            ReasonCode::OkBestEffort => "ok_best_effort",
            ReasonCode::Unchanged => "unchanged",
            ReasonCode::LegacyUnsupported => "legacy_unsupported",
            ReasonCode::Unsupported => "unsupported",
            ReasonCode::TooLarge => "too_large",
            ReasonCode::Encrypted => "encrypted",
            ReasonCode::NoTextLayer => "no_text_layer",
            ReasonCode::Partial => "partial",
            ReasonCode::Corrupt => "corrupt",
            ReasonCode::Timeout => "timeout",
            ReasonCode::ResourceLimit => "resource_limit",
            ReasonCode::ExtractorPanic => "extractor_panic",
            ReasonCode::PermissionDenied => "permission_denied",
            ReasonCode::IoError => "io_error",
            ReasonCode::SymlinkLoop => "symlink_loop",
            ReasonCode::OutsideRoot => "outside_root",
            ReasonCode::IgnoredSecret => "ignored_secret",
            ReasonCode::Generated => "generated",
        }
    }

    pub fn is_failure(self) -> bool {
        matches!(
            self,
            ReasonCode::Corrupt
                | ReasonCode::Timeout
                | ReasonCode::ResourceLimit
                | ReasonCode::ExtractorPanic
                | ReasonCode::PermissionDenied
                | ReasonCode::IoError
        )
    }

    pub fn is_success_index(self) -> bool {
        matches!(
            self,
            ReasonCode::Ok
                | ReasonCode::OkBestEffort
                | ReasonCode::Partial
                | ReasonCode::NoTextLayer
        )
    }
}

/// How a block should be rendered to Markdown.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockKind {
    Paragraph,
    Heading { level: u8 },
    ListItem,
    TableCell { table: u32, row: u32, col: u32 },
    Code,
    Note,
}

/// One extracted block and the native position it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub text: String,
    pub locator: Locator,
    pub heading_path: Vec<String>,
    pub kind: BlockKind,
    /// Merge key. Blocks with different containers are not packed into one chunk.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub container: String,
}

/// Native position in the original file.
///
/// Line and paragraph numbers are 1-based and inclusive. Highlight offsets are
/// not stored here; those are Unicode scalar offsets into a snippet.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Locator {
    Text {
        line_start: u32,
        line_end: u32,
    },
    Markdown {
        line_start: u32,
        line_end: u32,
        heading_path: Vec<String>,
    },
    Html {
        line_start: u32,
        line_end: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        byte_start: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        byte_end: Option<u64>,
        heading_path: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Pdf {
        page: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        page_label: Option<String>,
        line_start: u32,
        line_end: u32,
    },
    Docx {
        paragraph_start: u32,
        paragraph_end: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        part: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        table: Option<TablePos>,
        #[serde(skip_serializing_if = "Option::is_none")]
        page_hint: Option<PageHint>,
    },
    Pptx {
        slide: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        shape: Option<u32>,
        paragraph_start: u32,
        paragraph_end: u32,
        notes: bool,
    },
    /// Best-effort Pages locator. Reserved for a future Pages extractor; no
    /// extractor produces it yet.
    Pages {
        #[serde(skip_serializing_if = "Option::is_none")]
        paragraph_start: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        paragraph_end: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        storage: Option<String>,
    },
    /// Best-effort Keynote locator. Reserved for a future Keynote extractor; no
    /// extractor produces it yet.
    Key {
        #[serde(skip_serializing_if = "Option::is_none")]
        slide: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        paragraph_start: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        paragraph_end: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        notes: Option<bool>,
    },
    /// A symbol or a generic code chunk. `kind_name` is empty when the
    /// scanner found no definition and the chunk is only a line range.
    Code {
        line_start: u32,
        line_end: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        symbol_path: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        kind_name: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        language: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePos {
    pub index: u32,
    pub row: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageHint {
    pub page: u32,
    pub approximate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

/// A normalized document, also the JSON document model from `extract --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub schema: String,
    pub doc_type: DocType,
    pub title: String,
    pub best_effort: bool,
    pub blocks: Vec<Block>,
    /// Pages (PDF) that had no usable text layer. Empty for other types.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_text_pages: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl Document {
    pub fn new(doc_type: DocType) -> Self {
        Self {
            schema: DOCUMENT_SCHEMA.to_string(),
            doc_type,
            title: String::new(),
            best_effort: false,
            blocks: Vec::new(),
            no_text_pages: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// One non-ok indexing outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FileOutcome {
    pub path: String,
    pub reason: ReasonCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TypeCount {
    pub indexed: u64,
    pub skipped: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UpdateReport {
    pub schema: String,
    pub index_root: String,
    pub index_dir: String,
    pub files_seen: u64,
    pub files_indexed: u64,
    pub files_unchanged: u64,
    pub files_skipped: u64,
    pub files_failed: u64,
    pub chunks: u64,
    pub by_type: std::collections::BTreeMap<String, TypeCount>,
    /// Every outcome that is not `ok` and not `unchanged`.
    pub outcomes: Vec<FileOutcome>,
    pub took_ms: f64,
    pub rebuilt: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FreshnessReport {
    pub stale: bool,
    pub files_added: u64,
    pub files_changed: u64,
    pub files_deleted: u64,
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshStatus {
    NotNeeded,
    Refreshed,
    Partial,
    SkippedLocked,
    SkippedReadonly,
    Disabled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefreshInfo {
    pub status: RefreshStatus,
    pub files_added: u64,
    pub files_changed: u64,
    pub files_deleted: u64,
    pub files_failed: u64,
    pub check_ms: f64,
    pub took_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl RefreshInfo {
    pub fn disabled() -> Self {
        Self {
            status: RefreshStatus::Disabled,
            files_added: 0,
            files_changed: 0,
            files_deleted: 0,
            files_failed: 0,
            check_ms: 0.0,
            took_ms: 0.0,
            message: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Hit {
    pub rank: u32,
    pub hit_id: String,
    pub score: f32,
    pub path: String,
    pub doc_type: String,
    pub best_effort: bool,
    pub title: String,
    pub locator: Locator,
    pub text_lines: LineRange,
    pub snippet: String,
    /// `[start, end)` Unicode scalar offsets into `snippet`.
    pub highlights: Vec<(usize, usize)>,
    pub more_hits_in_doc: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain: Option<String>,
    /// Symbol path (`Class.method`) when the hit is a scanned definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// Always `scanner` when `symbol` is set. The scanner is best-effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SearchResponse {
    pub schema: String,
    pub query: String,
    pub query_terms: Vec<String>,
    pub index_root: String,
    pub index_dir: String,
    /// `false` when the snapshot matches the tree, `true` when changes are missing, `null` when unknown.
    pub stale: Option<bool>,
    pub refresh: RefreshInfo,
    pub took_ms: f64,
    pub total_hits: u64,
    pub hits: Vec<Hit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StatusReport {
    pub schema: String,
    pub index_root: String,
    pub index_dir: String,
    pub index_format: u32,
    pub tokenizer: String,
    pub documents: u64,
    pub chunks: u64,
    pub by_type: std::collections::BTreeMap<String, u64>,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<UpdateReport>,
    pub skip_counts: std::collections::BTreeMap<String, u64>,
    pub freshness: FreshnessReport,
    /// `prose` and `code` document counts. Omitted on an index that predates routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_class: Option<std::collections::BTreeMap<String, u64>>,
}

/// One definition from `find_symbol`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SymbolHit {
    pub path: String,
    pub symbol: String,
    pub kind: String,
    pub language: String,
    pub signature: String,
    pub line_start: u32,
    pub line_end: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FindSymbolResponse {
    pub schema: String,
    pub name: String,
    pub hits: Vec<SymbolHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OutlineSymbol {
    pub name: String,
    pub symbol: String,
    pub kind: String,
    pub line_start: u32,
    pub line_end: u32,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OutlineReport {
    pub schema: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub symbol_source: String,
    pub symbols: Vec<OutlineSymbol>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RouteReport {
    pub schema: String,
    pub path: String,
    pub class: String,
    pub language: Option<String>,
    pub chunker: String,
    pub analyzer: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CatResult {
    pub schema: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hit_id: Option<String>,
    pub locator: Locator,
    pub markdown: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FormatInfo {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
    pub detector: &'static str,
    pub fidelity: &'static str,
    pub status: &'static str,
    pub reason_if_skipped: Option<&'static str>,
    pub notes: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct IgnoreLists {
    pub directories: &'static [&'static str],
    pub junk_files: &'static [&'static str],
    pub secret_patterns: &'static [&'static str],
    pub keynote_exception: &'static str,
}

/// Progress event for a long index or refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgressEvent {
    pub files_done: u64,
    pub files_total: u64,
    pub path: String,
    pub stage: &'static str,
}

/// Shared, cloneable cancellation flag. This is not a tokio token; the core crate has no async runtime.
#[derive(Clone, Debug)]
pub struct CancellationToken {
    inner: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.inner.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> crate::Result<()> {
        if self.is_cancelled() {
            Err(crate::Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

pub type ProgressFn = std::sync::Arc<dyn Fn(ProgressEvent) + Send + Sync>;
