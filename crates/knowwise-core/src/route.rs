//! Prose versus code. Bytes decide text; a short allowlist decides prose.

use std::path::Path;

use crate::formats::{PROSE_EXTENSIONS, PROSE_NAMES};
use crate::sniff::Detected;
use crate::DocType;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocClass {
    Prose,
    Code,
}

impl DocClass {
    pub fn as_str(self) -> &'static str {
        match self {
            DocClass::Prose => "prose",
            DocClass::Code => "code",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub class: DocClass,
    pub language: Option<String>,
    pub chunker: &'static str,
    pub analyzer: &'static str,
    pub why: String,
}

pub fn is_prose_path(path: &Path) -> bool {
    if let Some(ext) = extension(path) {
        if PROSE_EXTENSIONS.contains(&ext.as_str()) {
            return true;
        }
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    PROSE_NAMES.contains(&name.as_str())
}

pub fn classify(path: &Path, detected: &Detected) -> DocClass {
    match detected {
        Detected::Pdf
        | Detected::Docx
        | Detected::Pptx
        | Detected::LegacyDoc
        | Detected::LegacyPpt => DocClass::Prose,
        Detected::Html => DocClass::Prose,
        Detected::Text(DocType::Markdown) => DocClass::Prose,
        Detected::Text(_) => {
            if is_prose_path(path) {
                DocClass::Prose
            } else {
                DocClass::Code
            }
        }
        Detected::Iwork { .. } | Detected::Encrypted | Detected::Unsupported { .. } => {
            DocClass::Prose
        }
    }
}

pub fn language_hint(path: &Path) -> Option<&'static str> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match name.as_str() {
        "makefile" | "dockerfile" => return Some("make"),
        "gemfile" | "rakefile" => return Some("ruby"),
        _ => {}
    }
    let ext = extension(path)?;
    Some(match ext.as_str() {
        "py" | "pyi" => "python",
        "rs" => "rust",
        "go" => "go",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" => "typescript",
        "java" => "java",
        "cs" => "csharp",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "rb" => "ruby",
        "php" => "php",
        "swift" => "swift",
        "kt" | "kts" => "kotlin",
        "scala" => "scala",
        "lua" => "lua",
        "sh" | "bash" => "shell",
        "json" | "yaml" | "yml" | "toml" | "csv" | "tsv" | "log" => return None,
        _ => return None,
    })
}

pub fn explain(path: &Path, detected: &Detected) -> Route {
    let class = classify(path, detected);
    let language = language_hint(path).map(str::to_string);
    let chunker = match class {
        DocClass::Prose => "prose",
        DocClass::Code if language.is_some() => "symbols",
        DocClass::Code => "generic",
    };
    let analyzer = match class {
        DocClass::Prose => crate::TOKENIZER_ID,
        DocClass::Code => crate::CODE_TOKENIZER_ID,
    };
    let why = match class {
        DocClass::Prose if matches!(detected, Detected::Pdf | Detected::Docx | Detected::Pptx) => {
            "document container; prose allowlist".to_string()
        }
        DocClass::Prose if matches!(detected, Detected::Html) => {
            "html text; prose analyzer".to_string()
        }
        DocClass::Prose => "prose allowlist; english stemmer only".to_string(),
        DocClass::Code => format!(
            "text by content; not in the prose allowlist; language {}",
            language.as_deref().unwrap_or("generic")
        ),
    };
    Route {
        class,
        language,
        chunker,
        analyzer,
        why,
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DocType;

    #[test]
    fn logs_json_and_csv_are_code_and_readme_is_prose() {
        assert_eq!(
            classify(Path::new("app.py"), &Detected::Text(DocType::Text)),
            DocClass::Code
        );
        assert_eq!(
            classify(Path::new("data.csv"), &Detected::Text(DocType::Csv)),
            DocClass::Code
        );
        assert_eq!(
            classify(Path::new("notes.JSON"), &Detected::Text(DocType::Text)),
            DocClass::Code
        );
        assert_eq!(
            classify(Path::new("README"), &Detected::Text(DocType::Text)),
            DocClass::Prose
        );
        assert_eq!(
            classify(Path::new("guide.md"), &Detected::Text(DocType::Markdown)),
            DocClass::Prose
        );
        assert_eq!(
            classify(Path::new("a.PDF"), &Detected::Pdf),
            DocClass::Prose
        );
        assert_eq!(language_hint(Path::new("src/Lib.rs")), Some("rust"));
    }
}
