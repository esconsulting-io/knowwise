//! Magic-byte detection. Extension is only a hint.

use std::io::{Read, Seek};
use std::path::Path;

use crate::model::DocType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detected {
    Text(DocType),
    Html,
    Pdf,
    Docx,
    Pptx,
    LegacyDoc,
    LegacyPpt,
    Encrypted,
    Iwork { kind: DocType, detail: &'static str },
    Unsupported { detail: &'static str },
}

pub fn detect(path: &Path) -> Detected {
    if path.is_dir() {
        return detect_package_dir(path);
    }
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => {
            return Detected::Unsupported {
                detail: "unreadable",
            }
        }
    };
    let mut prefix = [0u8; 8192];
    let n = file.read(&mut prefix).unwrap_or(0);
    let prefix = &prefix[..n];
    if let Some(det) = detect_prefix(path, prefix) {
        return det;
    }
    if looks_zip(prefix) {
        let _ = file.rewind();
        return detect_zip(path, file);
    }
    if looks_cfb(prefix) {
        let _ = file.rewind();
        return detect_cfb(file, path);
    }
    detect_text_like(path, prefix)
}

fn detect_prefix(path: &Path, prefix: &[u8]) -> Option<Detected> {
    if prefix.starts_with(b"%PDF-") {
        return Some(Detected::Pdf);
    }
    if is_binary_magic(prefix) {
        return Some(Detected::Unsupported { detail: "binary" });
    }
    if prefix.starts_with(&[0x1f, 0x8b])
        || prefix.starts_with(b"7z\xbc\xaf'\x1c")
        || prefix.starts_with(b"Rar!")
    {
        return Some(Detected::Unsupported { detail: "archive" });
    }
    if prefix.len() > 262 && &prefix[257..262] == b"ustar" {
        return Some(Detected::Unsupported { detail: "archive" });
    }
    if looks_rtf(prefix) {
        return Some(Detected::Unsupported { detail: "rtf" });
    }
    let _ = path;
    None
}

#[cfg_attr(not(feature = "fuzzing"), allow(dead_code))]
pub fn detect_bytes(path_hint: &str, bytes: &[u8]) -> Detected {
    let hint = Path::new(path_hint);
    if let Some(det) = detect_prefix(hint, &bytes[..bytes.len().min(8192)]) {
        return det;
    }
    if looks_zip(bytes) {
        let cursor = std::io::Cursor::new(bytes);
        return detect_zip(hint, cursor);
    }
    if looks_cfb(bytes) {
        let cursor = std::io::Cursor::new(bytes);
        return detect_cfb(cursor, hint);
    }
    detect_text_like(hint, bytes)
}

fn detect_text_like(path: &Path, prefix: &[u8]) -> Detected {
    let ext = extension(path);
    if is_email_ext(&ext) {
        return Detected::Unsupported { detail: "email" };
    }
    if ext == "epub" {
        return Detected::Unsupported { detail: "epub" };
    }
    if ext == "rtf" || looks_rtf(prefix) {
        return Detected::Unsupported { detail: "rtf" };
    }
    if has_utf16_bom(prefix) || !has_nul(&prefix[..prefix.len().min(8192)]) {
        if !has_utf16_bom(prefix)
            && std::str::from_utf8(prefix).is_err()
            && control_ratio(prefix) > 0.05
        {
            return Detected::Unsupported { detail: "binary" };
        }
        if is_html_ext(&ext)
            || (looks_like_html(prefix)
                && !is_structured_text_ext(&ext)
                && crate::route::language_hint(path).is_none())
        {
            return Detected::Html;
        }
        return Detected::Text(text_kind(&ext));
    }
    Detected::Unsupported { detail: "binary" }
}

fn detect_package_dir(path: &Path) -> Detected {
    let kind = match extension(path).as_str() {
        "pages" => DocType::Pages,
        _ => DocType::Key,
    };
    if package_has_iwork09(path) && !package_has_iwa(path) {
        return Detected::Iwork {
            kind,
            detail: "iwork09",
        };
    }
    if package_has_iwa(path) || package_has_iwork09(path) {
        return Detected::Iwork {
            kind,
            detail: "iwork",
        };
    }
    Detected::Unsupported { detail: "binary" }
}

fn package_has_iwa(path: &Path) -> bool {
    path.join("Index.zip").is_file()
        || std::fs::read_dir(path.join("Index"))
            .map(|rd| {
                rd.flatten().any(|e| {
                    e.path()
                        .extension()
                        .and_then(|x| x.to_str())
                        .is_some_and(|x| x.eq_ignore_ascii_case("iwa"))
                })
            })
            .unwrap_or(false)
}

fn package_has_iwork09(path: &Path) -> bool {
    ["index.apxl", "index.apxl.gz", "index.xml", "index.xml.gz"]
        .iter()
        .any(|n| path.join(n).is_file())
}

fn detect_zip<R: Read + Seek>(path: &Path, reader: R) -> Detected {
    let mut archive = match zip::ZipArchive::new(reader) {
        Ok(a) => a,
        Err(_) => return Detected::Unsupported { detail: "corrupt" },
    };
    if archive.len() > 10_000 {
        return Detected::Unsupported { detail: "archive" };
    }
    let mut names = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        match archive.by_index(i) {
            Ok(entry) => match entry.name() {
                Ok(name) => names.push(name.replace('\\', "/")),
                Err(_) => return Detected::Unsupported { detail: "corrupt" },
            },
            Err(_) => return Detected::Unsupported { detail: "corrupt" },
        }
    }
    let has = |pred: fn(&str) -> bool| names.iter().any(|n| pred(n));
    if has(|n| n == "word/document.xml" || n.ends_with("/word/document.xml")) {
        return Detected::Docx;
    }
    if has(|n| n == "ppt/presentation.xml" || n.ends_with("/ppt/presentation.xml")) {
        return Detected::Pptx;
    }
    if has(|n| n == "xl/workbook.xml" || n.ends_with("/xl/workbook.xml")) {
        return Detected::Unsupported {
            detail: "spreadsheet",
        };
    }
    if names
        .iter()
        .any(|n| n == "EncryptedPackage" || n.ends_with("/EncryptedPackage"))
    {
        return Detected::Encrypted;
    }
    let iwa = names.iter().any(|n| {
        (n.starts_with("Index/") && n.ends_with(".iwa"))
            || n == "Index.zip"
            || n.ends_with("/Index.zip")
    });
    let apxl = names
        .iter()
        .any(|n| n.ends_with("index.apxl") || n.ends_with("index.apxl.gz"));
    if iwa || apxl {
        let kind = match extension(path).as_str() {
            "pages" => DocType::Pages,
            "key" => DocType::Key,
            _ => DocType::Pages,
        };
        return Detected::Iwork {
            kind,
            detail: if iwa { "iwork" } else { "iwork09" },
        };
    }
    Detected::Unsupported { detail: "archive" }
}

fn detect_cfb<R: Read + Seek>(reader: R, path: &Path) -> Detected {
    let comp = match cfb::CompoundFile::open(reader) {
        Ok(c) => c,
        Err(_) => return Detected::Unsupported { detail: "corrupt" },
    };
    let has = |name: &str| comp.exists(name) || comp.exists(format!("/{name}"));
    if has("WordDocument") {
        return Detected::LegacyDoc;
    }
    if has("PowerPoint Document") {
        return Detected::LegacyPpt;
    }
    if has("EncryptedPackage") {
        return Detected::Encrypted;
    }
    if has("Workbook") || has("Book") {
        return Detected::Unsupported {
            detail: "spreadsheet",
        };
    }
    if extension(path) == "msg" {
        return Detected::Unsupported { detail: "email" };
    }
    Detected::Unsupported { detail: "binary" }
}

pub fn is_keynote_name(path: &Path) -> bool {
    let ext_key = extension(path) == "key"
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("key"));
    if !ext_key && !is_key_file_name(path) {
        return false;
    }
    matches!(
        detect(path),
        Detected::Iwork {
            kind: DocType::Key,
            ..
        }
    )
}

fn is_key_file_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("key"))
}

fn looks_zip(prefix: &[u8]) -> bool {
    prefix.starts_with(b"PK\x03\x04")
        || prefix.starts_with(b"PK\x05\x06")
        || prefix.starts_with(b"PK\x07\x08")
}

fn looks_cfb(prefix: &[u8]) -> bool {
    prefix.starts_with(&[0xD0, 0xCF, 0x11, 0xE0])
}

fn looks_rtf(prefix: &[u8]) -> bool {
    let head = &prefix[..prefix.len().min(16)];
    head.starts_with(b"{\\rtf")
}

fn looks_like_html(prefix: &[u8]) -> bool {
    let sample = &prefix[..prefix.len().min(8192)];
    let lower = String::from_utf8_lossy(sample).to_ascii_lowercase();
    lower.contains("<!doctype html")
        || lower.contains("<html")
        || lower.contains("<head")
        || lower.contains("<body")
        || lower.contains("http://www.w3.org/1999/xhtml")
        || lower.contains("https://www.w3.org/1999/xhtml")
}

fn has_nul(prefix: &[u8]) -> bool {
    prefix.contains(&0)
}

fn has_utf16_bom(prefix: &[u8]) -> bool {
    prefix.starts_with(&[0xFF, 0xFE]) || prefix.starts_with(&[0xFE, 0xFF])
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_binary_magic(prefix: &[u8]) -> bool {
    prefix.starts_with(&[0x7f, b'E', b'L', b'F'])
        || prefix.starts_with(&[0xFE, 0xED, 0xFA, 0xCE])
        || prefix.starts_with(&[0xFE, 0xED, 0xFA, 0xCF])
        || prefix.starts_with(&[0xCE, 0xFA, 0xED, 0xFE])
        || prefix.starts_with(&[0xCF, 0xFA, 0xED, 0xFE])
        || prefix.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
        || (prefix.len() >= 2 && prefix[0] == b'M' && prefix[1] == b'Z')
        || prefix.starts_with(b"\x89PNG\r\n\x1a\n")
        || prefix.starts_with(&[0xFF, 0xD8, 0xFF])
        || prefix.starts_with(b"GIF87a")
        || prefix.starts_with(b"GIF89a")
        || prefix.starts_with(b"RIFF")
        || prefix.starts_with(b"\0asm")
        || prefix.starts_with(b"SQLite format 3\0")
        || prefix.starts_with(b"!<arch>\n")
}

fn control_ratio(prefix: &[u8]) -> f32 {
    let sample = &prefix[..prefix.len().min(8192)];
    if sample.is_empty() {
        return 0.0;
    }
    let bad = sample
        .iter()
        .filter(|b| **b < 0x20 && !matches!(**b, b'\t' | b'\n' | b'\r' | 0x0c))
        .count();
    bad as f32 / sample.len() as f32
}

/// Lockfiles, source maps, and minified names. Content checks are separate.
pub fn generated_name(path: &Path) -> Option<&'static str> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    const LOCKS: &[&str] = &[
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "cargo.lock",
        "poetry.lock",
        "pipfile.lock",
        "composer.lock",
        "gemfile.lock",
        "bun.lock",
        "go.sum",
    ];
    if LOCKS.contains(&name.as_str()) {
        return Some("lockfile");
    }
    if name.ends_with(".min.js") || name.ends_with(".min.css") || name.ends_with(".map") {
        return Some("minified");
    }
    None
}

/// After the file has been read. `binary` is always a skip. Generated and
/// minified skips are ignored when `include_generated` is set.
pub fn text_problem(bytes: &[u8], include_generated: bool) -> Option<&'static str> {
    let sample = &bytes[..bytes.len().min(8192)];
    if bytes.contains(&0) && !has_utf16_bom(sample) {
        return Some("binary");
    }
    if std::str::from_utf8(bytes).is_err() && !has_utf16_bom(sample) && control_ratio(sample) > 0.05
    {
        return Some("binary");
    }
    if include_generated {
        return None;
    }
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head).to_ascii_lowercase();
    if text.contains("@generated")
        || (text.contains("code generated") && text.contains("do not edit"))
    {
        return Some("generated");
    }
    let mut line_len = 0usize;
    let mut lines = 0u64;
    let mut total = 0u64;
    for &byte in bytes {
        if byte == b'\n' {
            lines += 1;
            total += line_len as u64;
            line_len = 0;
        } else {
            line_len += 1;
            if line_len > 100_000 {
                return Some("minified");
            }
        }
    }
    if line_len > 0 {
        lines += 1;
        total += line_len as u64;
    }
    if lines > 0 && total / lines > 1_000 {
        return Some("minified");
    }
    None
}

fn text_kind(ext: &str) -> DocType {
    match ext.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdx" => DocType::Markdown,
        "csv" => DocType::Csv,
        "tsv" | "tab" => DocType::Tsv,
        _ => DocType::Text,
    }
}

fn is_html_ext(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "html" | "htm" | "xhtml")
}

fn is_structured_text_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "md" | "markdown" | "mdx" | "csv" | "tsv" | "tab"
    )
}

fn is_email_ext(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "eml" | "msg")
}

/// Read an entire file with a hard cap. Errors as resource limit when over the cap.
#[allow(dead_code)]
pub fn read_limited(path: &Path, cap: u64) -> std::io::Result<Vec<u8>> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > cap {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "too_large",
        ));
    }
    std::fs::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognized_source_paths_keep_html_literals_as_source() {
        let source =
            b"const page = \"<html><head><title>Page</title></head><body>Hello</body></html>\";";
        for path in [
            "render.py",
            "render.PYI",
            "render.rs",
            "render.go",
            "render.js",
            "render.jsx",
            "render.mjs",
            "render.cjs",
            "render.ts",
            "render.tsx",
            "render.java",
            "render.cs",
            "render.c",
            "render.h",
            "render.cpp",
            "render.rb",
            "render.php",
            "render.swift",
            "render.kt",
            "render.scala",
            "render.lua",
            "render.sh",
            "render.bash",
            "Makefile",
            "Dockerfile",
            "Gemfile",
            "Rakefile",
        ] {
            assert_eq!(
                detect_bytes(path, source),
                Detected::Text(DocType::Text),
                "{path}"
            );
        }
    }

    #[test]
    fn source_hint_does_not_override_html_or_binary_detection() {
        let html = b"<!doctype html><html><body>Visible content</body></html>";
        for path in [
            "page.html",
            "page.HTM",
            "page.xhtml",
            "page.unknown",
            "page",
        ] {
            assert_eq!(detect_bytes(path, html), Detected::Html, "{path}");
        }
        assert_eq!(
            detect_bytes("guide.md", html),
            Detected::Text(DocType::Markdown)
        );
        for bytes in [
            b"\x7fELF binary".as_slice(),
            b"\x89PNG\r\n\x1a\n image",
            b"data\0binary",
        ] {
            assert!(matches!(
                detect_bytes("render.py", bytes),
                Detected::Unsupported { detail: "binary" }
            ));
        }
    }

    #[test]
    fn extensions_are_case_insensitive() {
        let dir = std::env::temp_dir().join(format!("kw-sniff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let epub = dir.join("Book.EPUB");
        std::fs::write(&epub, b"not a zip").unwrap();
        assert!(matches!(
            detect(&epub),
            Detected::Unsupported { detail: "epub" }
        ));
        let png = dir.join("pic.bin");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert!(matches!(
            detect(&png),
            Detected::Unsupported { detail: "binary" }
        ));
        assert_eq!(generated_name(Path::new("Cargo.LOCK")), Some("lockfile"));
        assert!(text_problem(b"hello\n", false).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
