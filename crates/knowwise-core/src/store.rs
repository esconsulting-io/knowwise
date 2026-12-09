//! On-disk index layout: VERSION, root.json, manifest, text blobs.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::model::{Document, UpdateReport, INDEX_FORMAT, TOKENIZER_ID};
use crate::options::config_fingerprint;
use crate::options::{SavedOptions, UpdateOptions};

pub const VERSION_NAME: &str = "VERSION";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocMeta {
    pub doc_id: String,
    pub content_hash: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub doc_type: String,
    pub chunks: u32,
    pub best_effort: bool,
    pub title: String,
    /// `prose` or `code`. Empty on a manifest written before routing.
    #[serde(default)]
    pub doc_class: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub docs: std::collections::BTreeMap<String, DocMeta>,
}

#[derive(Debug, Clone)]
pub struct VersionInfo {
    pub format: u32,
    pub tokenizer: String,
    pub fingerprint: String,
}

pub fn read_version(dir: &Path) -> crate::Result<VersionInfo> {
    let text = std::fs::read_to_string(dir.join(VERSION_NAME))?;
    let mut format = None;
    let mut tokenizer = None;
    let mut fingerprint = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("knowwise-index ") {
            format = rest.trim().parse().ok();
        } else if let Some(rest) = line.strip_prefix("tokenizer ") {
            tokenizer = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("schema ") {
            fingerprint = Some(rest.trim().to_string());
        }
    }
    Ok(VersionInfo {
        format: format.unwrap_or(0),
        tokenizer: tokenizer.unwrap_or_default(),
        fingerprint: fingerprint.unwrap_or_default(),
    })
}

pub fn write_version(dir: &Path, opts: &UpdateOptions) -> crate::Result<()> {
    let body = format!(
        "knowwise-index {INDEX_FORMAT}\ntokenizer {TOKENIZER_ID}\nschema {}\n",
        config_fingerprint(opts)
    );
    atomic_write(&dir.join(VERSION_NAME), body.as_bytes())
}

pub fn write_root_json(dir: &Path, root: &Path) -> crate::Result<()> {
    let value = serde_json::json!({ "root": root.display().to_string() });
    atomic_write(&dir.join("root.json"), format!("{value}\n").as_bytes())
}

pub fn read_root_json(dir: &Path) -> crate::Result<PathBuf> {
    let text = std::fs::read_to_string(dir.join("root.json"))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| Error::IncompatibleIndex {
            reason: format!("root.json: {err}"),
        })?;
    let root =
        value
            .get("root")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::IncompatibleIndex {
                reason: "root.json has no root".into(),
            })?;
    Ok(PathBuf::from(root))
}

const OPTIONS_NAME: &str = "options.json";

/// Persist the options the index was built with, so refresh and MCP `index`
/// reuse them instead of the defaults.
pub fn write_options(dir: &Path, opts: &UpdateOptions) -> crate::Result<()> {
    let saved = SavedOptions::from_update(opts);
    let body = serde_json::to_vec_pretty(&saved).map_err(|err| Error::internal(err.to_string()))?;
    atomic_write(&dir.join(OPTIONS_NAME), &body)
}

/// The saved build options, or `None` for an index written before 0.3.
pub fn read_options(dir: &Path) -> Option<SavedOptions> {
    let bytes = std::fs::read(dir.join(OPTIONS_NAME)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn write_config_mirror(dir: &Path, opts: &UpdateOptions) -> crate::Result<()> {
    let types = opts
        .types
        .as_ref()
        .map(|t| t.iter().map(|d| d.as_str()).collect::<Vec<_>>().join(","))
        .unwrap_or_else(|| "*".into());
    let body = format!(
        "# Human-readable mirror. VERSION is authoritative; editing this file does nothing.\n\
tokenizer = \"{TOKENIZER_ID}\"\n\
index_format = {INDEX_FORMAT}\n\
schema = \"{}\"\n\
max_file_size = {}\n\
memory_limit = {}\n\
store_text = {}\n\
include_comments = {}\n\
include_deletions = {}\n\
types = \"{types}\"\n",
        config_fingerprint(opts),
        opts.max_file_size,
        opts.memory_limit,
        opts.store_text,
        opts.include_comments,
        opts.include_deletions,
    );
    atomic_write(&dir.join("config.toml"), body.as_bytes())
}

pub fn load_manifest(dir: &Path) -> crate::Result<Manifest> {
    let path = dir.join("manifest.bin");
    if !path.exists() {
        return Ok(Manifest::default());
    }
    let bytes = std::fs::read(&path)?;
    let Some(payload) = bytes.strip_prefix(b"KWMF") else {
        return Err(Error::IncompatibleIndex {
            reason: "manifest.bin magic".into(),
        });
    };
    let (body, hash) = payload.split_at(payload.len().saturating_sub(32));
    if hash.len() != 32 || blake3::hash(body).as_bytes() != hash {
        return Err(Error::IncompatibleIndex {
            reason: "manifest.bin checksum".into(),
        });
    }
    postcard::from_bytes(body).map_err(|err| Error::IncompatibleIndex {
        reason: format!("manifest.bin: {err}"),
    })
}

pub fn store_manifest(dir: &Path, manifest: &Manifest) -> crate::Result<()> {
    let body = postcard::to_allocvec(manifest).map_err(|err| Error::internal(err.to_string()))?;
    let hash = blake3::hash(&body);
    let mut bytes = Vec::with_capacity(4 + body.len() + 32);
    bytes.extend_from_slice(b"KWMF");
    bytes.extend_from_slice(&body);
    bytes.extend_from_slice(hash.as_bytes());
    atomic_write(&dir.join("manifest.bin"), &bytes)
}

/// A content hash is 64 lowercase hex characters (BLAKE3). Anything else is
/// refused so a crafted manifest cannot point a blob read outside `text/`.
pub fn is_content_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn blob_path(dir: &Path, content_hash: &str) -> crate::Result<PathBuf> {
    if !is_content_hash(content_hash) {
        return Err(Error::IncompatibleIndex {
            reason: "manifest has an invalid content hash".into(),
        });
    }
    Ok(dir
        .join("text")
        .join(&content_hash[..2])
        .join(format!("{content_hash}.lz4")))
}

const BLOB_MAGIC: &[u8; 4] = b"KWT2";

/// Blobs are JSON under lz4. The document model uses internally tagged enums
/// and skipped optional fields, which a positional format cannot read back.
pub fn save_document(dir: &Path, content_hash: &str, document: &Document) -> crate::Result<()> {
    let body = serde_json::to_vec(document).map_err(|err| Error::internal(err.to_string()))?;
    let compressed = lz4_flex::compress_prepend_size(&body);
    let mut bytes = Vec::with_capacity(4 + compressed.len());
    bytes.extend_from_slice(BLOB_MAGIC);
    bytes.extend_from_slice(&compressed);
    let path = blob_path(dir, content_hash)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic_write(&path, &bytes)
}

pub fn load_document(dir: &Path, content_hash: &str) -> crate::Result<Document> {
    let bytes = std::fs::read(blob_path(dir, content_hash)?)?;
    let corrupt = |reason: String| Error::IncompatibleIndex {
        reason: format!("text blob {content_hash}: {reason}"),
    };
    let Some(payload) = bytes.strip_prefix(BLOB_MAGIC) else {
        return Err(corrupt("bad magic".into()));
    };
    let raw =
        lz4_flex::decompress_size_prepended(payload).map_err(|err| corrupt(err.to_string()))?;
    serde_json::from_slice(&raw).map_err(|err| corrupt(err.to_string()))
}

pub fn write_last_run(dir: &Path, report: &UpdateReport) -> crate::Result<()> {
    let body = serde_json::to_vec_pretty(report).map_err(|err| Error::internal(err.to_string()))?;
    atomic_write(&dir.join("last-run.json"), &body)
}

pub fn read_last_run(dir: &Path) -> Option<UpdateReport> {
    let bytes = std::fs::read(dir.join("last-run.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Write via a unique temp file, fsync, rename, then fsync the directory so
/// the rename itself survives a crash.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> crate::Result<()> {
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}-{n}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        sync_parent(path);
        Ok(())
    })();
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    let _ = path;
}

pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(meta) = ent.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}
