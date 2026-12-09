//! Format registry and the default ignore lists (`knowwise formats`).

use serde::Serialize;

use crate::model::{FormatInfo, IgnoreLists, FORMATS_SCHEMA};

pub const SECRET_PATTERNS: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_ed25519*",
    ".npmrc",
    ".pypirc",
    ".netrc",
    "credentials*.json",
    "*.key",
];

pub const DEFAULT_DIRECTORIES: &[&str] = &[
    ".git/",
    ".knowwise/",
    "node_modules/",
    "target/",
    ".venv/",
    "__pycache__/",
    "vendor/",
    "dist/",
    "build/",
];

/// Extensions that stay on the English stemmer. Everything else that is text
/// is code-class. Compared after the extension is lowercased, without a dot.
pub const PROSE_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "mdx", "rst", "adoc", "org", "html", "htm", "xhtml", "pdf", "docx",
    "docm", "pptx", "pptm",
];

/// Extensionless filenames that stay on the English stemmer.
pub const PROSE_NAMES: &[&str] = &[
    "readme",
    "license",
    "copying",
    "notice",
    "authors",
    "changelog",
    "contributing",
];

pub const JUNK_FILES: &[&str] = &[".DS_Store"];

const KEYNOTE_EXCEPTION: &str = "A path matching *.key is ignored as a secret unless its bytes are a Keynote package: a ZIP or bundle containing Index/*.iwa, Index.zip, or an iWork '09 index.apxl. PEM and DER keys never match that test. A real Keynote file is not indexed in this version (Pages and Keynote text extraction is not supported yet); it is reported as unsupported, not as ignored_secret.";

const FORMATS: &[FormatInfo] = &[
    FormatInfo {
        id: "text",
        extensions: &[".txt", ".log"],
        detector: "no NUL in the first 8 KiB; UTF-8 / UTF-16 BOM, else Latin-1",
        fidelity: "exact",
        status: "supported",
        reason_if_skipped: None,
        notes: "CSV and TSV are separate types but use the text locator.",
    },
    FormatInfo {
        id: "csv",
        extensions: &[".csv"],
        detector: "extension plus the text sniff",
        fidelity: "exact",
        status: "supported",
        reason_if_skipped: None,
        notes: "Indexed as plain text lines. No table semantics.",
    },
    FormatInfo {
        id: "tsv",
        extensions: &[".tsv", ".tab"],
        detector: "extension plus the text sniff",
        fidelity: "exact",
        status: "supported",
        reason_if_skipped: None,
        notes: "Indexed as plain text lines. No table semantics.",
    },
    FormatInfo {
        id: "markdown",
        extensions: &[".md", ".markdown", ".mdx"],
        detector: "extension plus the text sniff",
        fidelity: "exact",
        status: "supported",
        reason_if_skipped: None,
        notes: "Raw source lines are indexed. pulldown-cmark supplies the heading path only.",
    },
    FormatInfo {
        id: "html",
        extensions: &[".html", ".htm", ".xhtml"],
        detector: "extension, or a doctype/html/head/body sniff in the first 8 KiB",
        fidelity: "high",
        status: "supported",
        reason_if_skipped: None,
        notes: "Visible text only. script, style, template, noscript, comments, and hidden or aria-hidden subtrees are dropped. Positions are source lines. Byte offsets are file offsets for UTF-8 inputs.",
    },
    FormatInfo {
        id: "docx",
        extensions: &[".docx", ".docm"],
        detector: "ZIP containing word/document.xml",
        fidelity: "high",
        status: "supported",
        reason_if_skipped: None,
        notes: "Paragraph index is authoritative. page_hint is emitted only when the file contains a rendered or explicit page break, and is always approximate.",
    },
    FormatInfo {
        id: "pptx",
        extensions: &[".pptx", ".pptm"],
        detector: "ZIP containing ppt/presentation.xml",
        fidelity: "high",
        status: "supported",
        reason_if_skipped: None,
        notes: "Slide numbers follow presentation.xml order. Shapes are read title-first, then top to bottom.",
    },
    FormatInfo {
        id: "pdf",
        extensions: &[".pdf"],
        detector: "%PDF- in the first 1 KiB",
        fidelity: "text-layer",
        status: "supported",
        reason_if_skipped: None,
        notes: "pdf_oxide, pure-Rust default features. No OCR. Scanned pages are reported as no_text_layer.",
    },
    FormatInfo {
        id: "doc",
        extensions: &[".doc"],
        detector: "CFB magic plus a WordDocument stream",
        fidelity: "none",
        status: "skipped",
        reason_if_skipped: Some("legacy_unsupported"),
        notes: "Word 97–2003 is detected and skipped.",
    },
    FormatInfo {
        id: "ppt",
        extensions: &[".ppt"],
        detector: "CFB magic plus a PowerPoint Document stream",
        fidelity: "none",
        status: "skipped",
        reason_if_skipped: Some("legacy_unsupported"),
        notes: "PowerPoint 97–2003 is detected and skipped.",
    },
    FormatInfo {
        id: "pages",
        extensions: &[".pages"],
        detector: "ZIP or bundle with Index/*.iwa or Index.zip",
        fidelity: "best_effort",
        status: "deferred",
        reason_if_skipped: Some("unsupported"),
        notes: "This version detects the package and does not extract it.",
    },
    FormatInfo {
        id: "key",
        extensions: &[".key"],
        detector: "Keynote sniff (see keynote_exception), not the *.key secret pattern alone",
        fidelity: "best_effort",
        status: "deferred",
        reason_if_skipped: Some("unsupported"),
        notes: "A real Keynote file is not treated as a secret. Text extraction is not in this version.",
    },
    FormatInfo {
        id: "xlsx",
        extensions: &[".xlsx", ".xls"],
        detector: "ZIP xl/workbook.xml, or CFB Workbook stream",
        fidelity: "none",
        status: "deferred",
        reason_if_skipped: Some("unsupported"),
        notes: "Spreadsheets are not indexed. detail=spreadsheet.",
    },
    FormatInfo {
        id: "archive",
        extensions: &[".zip", ".tar", ".gz", ".tgz", ".7z", ".rar"],
        detector: "magic bytes, after Office and iWork packages are recognized",
        fidelity: "none",
        status: "skipped",
        reason_if_skipped: Some("unsupported"),
        notes: "Archives are not opened. detail=archive.",
    },
    FormatInfo {
        id: "email",
        extensions: &[".eml", ".msg"],
        detector: "extension",
        fidelity: "none",
        status: "deferred",
        reason_if_skipped: Some("unsupported"),
        notes: "Email is not indexed. detail=email.",
    },
    FormatInfo {
        id: "rtf",
        extensions: &[".rtf"],
        detector: "{\\rtf sniff or extension",
        fidelity: "none",
        status: "deferred",
        reason_if_skipped: Some("unsupported"),
        notes: "RTF is not indexed in this version. detail=rtf.",
    },
    FormatInfo {
        id: "epub",
        extensions: &[".epub"],
        detector: "extension",
        fidelity: "none",
        status: "deferred",
        reason_if_skipped: Some("unsupported"),
        notes: "detail=epub.",
    },
];

/// Built-in format and ignore catalog.
///
/// ```
/// let registry = knowwise_core::FormatRegistry::default();
/// assert!(registry.formats().iter().any(|f| f.id == "pdf"));
/// assert!(registry.default_ignores().secret_patterns.contains(&"*.key"));
/// ```
#[derive(Debug, Clone)]
pub struct FormatRegistry {
    #[cfg(feature = "unstable-extractors")]
    custom: Vec<String>,
}

impl Default for FormatRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FormatRegistry {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "unstable-extractors")]
            custom: Vec::new(),
        }
    }

    pub fn formats(&self) -> Vec<FormatInfo> {
        #[allow(unused_mut)]
        let mut v = FORMATS.to_vec();
        #[cfg(feature = "unstable-extractors")]
        {
            for name in &self.custom {
                v.push(FormatInfo {
                    id: "custom",
                    extensions: &[],
                    detector: "registered extractor",
                    fidelity: "experimental",
                    status: "experimental",
                    reason_if_skipped: None,
                    notes: "unstable-extractors",
                });
                let _ = name;
            }
        }
        v
    }

    pub fn default_ignores(&self) -> IgnoreLists {
        let _ = self;
        IgnoreLists {
            directories: DEFAULT_DIRECTORIES,
            junk_files: JUNK_FILES,
            secret_patterns: SECRET_PATTERNS,
            keynote_exception: KEYNOTE_EXCEPTION,
        }
    }

    /// Experimental plug-in point. Not covered by semver.
    #[cfg(feature = "unstable-extractors")]
    pub fn register(&mut self, name: impl Into<String>) {
        self.custom.push(name.into());
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[non_exhaustive]
pub struct FormatsReport {
    pub schema: String,
    pub formats: Vec<FormatRow>,
    pub default_ignores: IgnoreReport,
}

#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct FormatRow {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
    pub detector: &'static str,
    pub fidelity: &'static str,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_if_skipped: Option<&'static str>,
    pub notes: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct IgnoreReport {
    pub directories: &'static [&'static str],
    pub junk_files: &'static [&'static str],
    pub secret_patterns: &'static [&'static str],
    pub keynote_exception: &'static str,
}

impl FormatRegistry {
    pub fn report(&self) -> FormatsReport {
        FormatsReport {
            schema: FORMATS_SCHEMA.to_string(),
            formats: self
                .formats()
                .into_iter()
                .map(|f| FormatRow {
                    id: f.id,
                    extensions: f.extensions,
                    detector: f.detector,
                    fidelity: f.fidelity,
                    status: f.status,
                    reason_if_skipped: f.reason_if_skipped,
                    notes: f.notes,
                })
                .collect(),
            default_ignores: {
                let i = self.default_ignores();
                IgnoreReport {
                    directories: i.directories,
                    junk_files: i.junk_files,
                    secret_patterns: i.secret_patterns,
                    keynote_exception: i.keynote_exception,
                }
            },
        }
    }
}

pub fn default_ignore_text() -> String {
    let mut s = String::new();
    for d in DEFAULT_DIRECTORIES {
        s.push_str(d);
        s.push('\n');
    }
    for f in JUNK_FILES {
        s.push_str(f);
        s.push('\n');
    }
    s
}
