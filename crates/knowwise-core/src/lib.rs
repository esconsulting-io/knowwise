//! Embeddable KnowWise index.
//!
//! The CLI and the MCP server call this crate and nothing private. Entry points
//! and the types they pass are covered by semver. Per-file problems (a corrupt
//! PDF, a legacy `.doc`, a secret that was ignored) are data on a report, not
//! [`Error`].
//!
//! ```
//! let registry = knowwise_core::FormatRegistry::default();
//! assert!(registry.formats().iter().any(|fmt| fmt.id == "html"));
//! ```

#![forbid(unsafe_code)]

#[cfg(not(feature = "serde"))]
compile_error!(
    "knowwise-core requires the `serde` feature: the on-disk manifest and the public JSON types are the same structs"
);

mod chunk;
mod discover;
mod error;
mod extract;
mod formats;
mod highlight;
mod index;
mod model;
mod normalize;
mod options;
mod sniff;
mod store;
mod tokenize;

pub use error::{Error, Result};
pub use formats::{FormatRegistry, FormatRow, FormatsReport, IgnoreReport};
pub use index::{extract, Index};
pub use model::{
    Block, BlockKind, CancellationToken, CatResult, DocType, Document, FileOutcome, FormatInfo,
    FreshnessReport, Hit, IgnoreLists, LineRange, Locator, PageHint, ProgressEvent, ProgressFn,
    ReasonCode, RefreshInfo, RefreshStatus, SearchResponse, StatusReport, TablePos, TypeCount,
    UpdateReport, CAT_SCHEMA, CHUNK_MAX_TOKENS, CHUNK_MIN_TOKENS, DOCUMENT_SCHEMA, ERROR_SCHEMA,
    FORMATS_SCHEMA, INDEX_FORMAT, SEARCH_SCHEMA, STATUS_SCHEMA, TOKENIZER_ID, UP_SCHEMA,
};
pub use options::{
    parse_duration, parse_include, parse_types, CatRef, ExtractOptions, IndexLocation,
    IndexOptions, LocatorSpec, LockFailure, RefreshMode, RefreshOptions, SearchRequest,
    SnippetMode, UpdateOptions,
};

/// Markdown rendering of an extracted document. Tables become GitHub-flavored rows.
pub fn to_markdown(document: &Document) -> String {
    extract::render_markdown(document)
}

/// Crate version, the same value the CLI prints.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run an extractor against arbitrary bytes. Used by fuzz targets only.
#[cfg(feature = "fuzzing")]
pub fn fuzz_input(label: &str, bytes: &[u8]) {
    extract::fuzz_input(label, bytes);
}

/// Experimental extractor plug-in. Not covered by semver.
#[cfg(feature = "unstable-extractors")]
pub trait Extractor: Send + Sync {
    /// Stable type name shown by `formats`.
    fn name(&self) -> &str;
}
