//! Tree walk: gitignore semantics, default ignores, secret files, package directories.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::WalkBuilder;

use crate::formats::{default_ignore_text, SECRET_PATTERNS};
use crate::options::UpdateOptions;
use crate::sniff::is_keynote_name;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    pub is_dir_package: bool,
    pub ignored_secret: bool,
}

pub struct WalkOutput {
    pub files: Vec<Candidate>,
    pub errors: Vec<WalkError>,
}

/// A path the walk could not visit, with a typed reason.
#[derive(Debug, Clone)]
pub struct WalkError {
    pub path: String,
    pub reason: crate::ReasonCode,
    pub detail: String,
}

impl WalkError {
    fn new(path: String, reason: crate::ReasonCode, detail: impl Into<String>) -> Self {
        Self {
            path,
            reason,
            detail: detail.into(),
        }
    }

    fn from_io(path: String, err: &std::io::Error) -> Self {
        let reason = if err.kind() == std::io::ErrorKind::PermissionDenied {
            crate::ReasonCode::PermissionDenied
        } else {
            crate::ReasonCode::IoError
        };
        Self::new(path, reason, err.to_string())
    }
}

/// Classify an error from the `ignore` walker by its variant, not its text.
fn classify(err: &ignore::Error) -> (crate::ReasonCode, Option<&Path>) {
    match err {
        ignore::Error::Loop { child, .. } => (crate::ReasonCode::SymlinkLoop, Some(child)),
        ignore::Error::WithPath { path, err } => (classify(err).0, Some(path)),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            classify(err)
        }
        ignore::Error::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
            (crate::ReasonCode::PermissionDenied, None)
        }
        _ => (crate::ReasonCode::IoError, None),
    }
}

pub fn walk(root: &Path, index_dir: Option<&Path>, opts: &UpdateOptions) -> WalkOutput {
    let root = normalize_root(root);
    let knowwise_ignore = load_knowwiseignore(&root);
    let secret = secret_matcher(&root);
    let mut builder = WalkBuilder::new(&root);
    builder
        .standard_filters(true)
        .hidden(false)
        // `.gitignore` is applied as a custom ignore file so it works in a
        // folder that is not a git checkout. The built-in git ignore walker
        // only engages inside a repository.
        .git_ignore(false)
        .git_global(!opts.no_ignore)
        .git_exclude(!opts.no_ignore)
        .ignore(!opts.no_ignore)
        .parents(true)
        .follow_links(opts.follow_symlinks)
        .threads(opts.threads.max(1))
        .add_custom_ignore_filename(".knowwiseignore");
    if !opts.no_ignore {
        builder.add_custom_ignore_filename(".gitignore");
    }

    // Built-in directory and junk ignores are matched in memory. They used to
    // be written to a temp file, which followed symlinks in a shared /tmp and
    // silently dropped the defaults when that write failed.
    let default_ignore = if opts.no_default_ignores {
        Gitignore::empty()
    } else {
        default_matcher(&root)
    };

    let index_dir_canon = index_dir.and_then(|p| std::fs::canonicalize(p).ok());
    let root_canon = std::fs::canonicalize(&root).unwrap_or(root.clone());
    let root_for_filter = root.clone();
    let root_canon_for_filter = root_canon.clone();
    let index_for_filter = index_dir_canon.clone();
    let index_hint = index_dir.map(|p| p.to_path_buf());
    let whitelist_for_filter = knowwise_ignore.clone();
    let prune_outside = opts.follow_symlinks && !opts.allow_outside_root;
    let pruned: std::sync::Arc<std::sync::Mutex<Vec<WalkError>>> = Default::default();
    let pruned_for_filter = std::sync::Arc::clone(&pruned);
    builder.filter_entry(move |entry| {
        let path = entry.path();
        if inside_index(
            &root_for_filter,
            path,
            index_hint.as_deref(),
            index_for_filter.as_deref(),
        ) {
            return false;
        }
        let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
        if matches!(
            match_rel(&default_ignore, &root_for_filter, path, is_dir),
            ignore::Match::Ignore(_)
        ) && !matches!(
            match_rel(&whitelist_for_filter, &root_for_filter, path, is_dir),
            ignore::Match::Whitelist(_)
        ) {
            return false;
        }
        // A followed symlink to a directory outside the root is pruned here,
        // so the walk never descends into it (a link to `/` would otherwise
        // walk the whole filesystem).
        if prune_outside && is_dir && entry.path_is_symlink() {
            if let Ok(canon) = std::fs::canonicalize(path) {
                if !canon.starts_with(&root_canon_for_filter) {
                    if let Ok(mut list) = pruned_for_filter.lock() {
                        list.push(WalkError::new(
                            rel_of(&root_for_filter, path),
                            crate::ReasonCode::OutsideRoot,
                            format!("links to {}", canon.display()),
                        ));
                    }
                    return false;
                }
            }
        }
        !ancestor_package(&root_for_filter, path)
    });

    let mut files = Vec::new();
    let mut errors = Vec::new();

    for result in builder.build() {
        let entry = match result {
            Ok(entry) => entry,
            Err(err) => {
                let (reason, at) = classify(&err);
                let path = at
                    .map(|p| rel_of(&root, p))
                    .unwrap_or_else(|| root.display().to_string());
                errors.push(WalkError::new(path, reason, err.to_string()));
                continue;
            }
        };
        let path = entry.path();
        if path == root {
            continue;
        }
        let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
        // Directory cycles under --follow-symlinks are reported by the walker
        // itself as `ignore::Error::Loop`. A directory reached twice through
        // two links that do not form a cycle is not a loop.
        if is_dir && !is_package_dir(path) {
            continue;
        }
        if entry.file_type().is_some_and(|t| t.is_symlink()) && !opts.follow_symlinks {
            continue;
        }
        if opts.follow_symlinks && !opts.allow_outside_root {
            if let Ok(canon) = std::fs::canonicalize(path) {
                if !canon.starts_with(&root_canon) {
                    errors.push(WalkError::new(
                        rel_of(&root, path),
                        crate::ReasonCode::OutsideRoot,
                        format!("links to {}", canon.display()),
                    ));
                    continue;
                }
            }
        }
        let rel = rel_of(&root, path);
        if rel.is_empty() || rel.split('/').any(|c| c == ".knowwise") {
            continue;
        }
        let hidden = rel
            .split('/')
            .any(|c| c.starts_with('.') && c != "." && c != "..");
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(err) => {
                errors.push(WalkError::from_io(rel, &err));
                continue;
            }
        };
        let whitelisted = matches!(
            match_rel(&knowwise_ignore, &root, path, is_dir),
            ignore::Match::Whitelist(_)
        );
        let secret_hit = !opts.no_default_ignores
            && !whitelisted
            && matches!(
                match_rel(&secret, &root, path, false),
                ignore::Match::Ignore(_)
            );
        let keynote_exception = secret_hit && is_keynote_name(path);
        if secret_hit && !keynote_exception {
            files.push(Candidate {
                rel_path: rel,
                abs_path: path.to_path_buf(),
                size: meta.len(),
                mtime_ns: mtime_ns(&meta),
                is_dir_package: false,
                ignored_secret: true,
            });
            continue;
        }
        if hidden && !opts.hidden && !whitelisted && !keynote_exception {
            continue;
        }
        if matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some(".knowwiseignore" | ".gitignore" | ".ignore")
        ) {
            continue;
        }
        let size = if is_package_dir(path) {
            dir_size(path)
        } else {
            meta.len()
        };
        files.push(Candidate {
            rel_path: rel,
            abs_path: path.to_path_buf(),
            size,
            mtime_ns: mtime_ns(&meta),
            is_dir_package: is_package_dir(path),
            ignored_secret: false,
        });
    }

    if let Ok(mut list) = pruned.lock() {
        errors.append(&mut list);
    }
    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    files.dedup_by(|a, b| a.rel_path == b.rel_path);
    WalkOutput { files, errors }
}

fn normalize_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn rel_of(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn is_package_dir(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("pages" | "key")
    )
}

fn ancestor_package(root: &Path, path: &Path) -> bool {
    let mut cur = path.parent();
    while let Some(p) = cur {
        if p == root {
            return false;
        }
        if is_package_dir(p) {
            return true;
        }
        cur = p.parent();
    }
    false
}

fn inside_index(
    root: &Path,
    path: &Path,
    index_dir: Option<&Path>,
    index_canon: Option<&Path>,
) -> bool {
    let _ = root;
    if let Some(dir) = index_canon {
        if path.starts_with(dir) {
            return true;
        }
    }
    if let Some(dir) = index_dir {
        if path.starts_with(dir) {
            return true;
        }
    }
    false
}

fn dir_size(path: &Path) -> u64 {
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

/// Match `path` (absolute, under `root`) against `ig`, checking each parent
/// directory too, so a pattern like `.env` also covers `.env/secrets.txt`.
fn match_rel<'a>(
    ig: &'a Gitignore,
    root: &Path,
    path: &Path,
    is_dir: bool,
) -> ignore::Match<&'a ignore::gitignore::Glob> {
    match path.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => ig.matched_path_or_any_parents(rel, is_dir),
        _ => ignore::Match::None,
    }
}

fn default_matcher(root: &Path) -> Gitignore {
    let mut b = GitignoreBuilder::new(root);
    for line in default_ignore_text().lines() {
        let _ = b.add_line(None, line);
    }
    b.build().unwrap_or_else(|_| Gitignore::empty())
}

/// Secret names are matched case-insensitively (`SERVER.KEY`, `cert.PEM`).
fn secret_matcher(root: &Path) -> Gitignore {
    let mut b = GitignoreBuilder::new(root);
    b.case_insensitive(true).ok();
    for pat in SECRET_PATTERNS {
        let _ = b.add_line(None, pat);
    }
    b.build().unwrap_or_else(|_| Gitignore::empty())
}

fn load_knowwiseignore(root: &Path) -> Gitignore {
    let mut files = Vec::new();
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(false)
        .follow_links(false);
    for ent in builder.build().flatten() {
        if ent.file_name() == ".knowwiseignore" {
            files.push(ent.into_path());
        }
    }
    files.sort();
    let mut b = GitignoreBuilder::new(root);
    for f in files {
        let _ = b.add(f);
    }
    b.build().unwrap_or_else(|_| Gitignore::empty())
}

/// Warn when the index directory sits on a network filesystem whose locks are advisory at best.
pub fn network_filesystem_warning(path: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else {
            return None;
        };
        let mut best: Option<(usize, String)> = None;
        for line in mounts.lines() {
            let mut parts = line.split_whitespace();
            let _dev = parts.next();
            let Some(mnt) = parts.next() else { continue };
            let Some(fstype) = parts.next() else { continue };
            let mnt = mnt.replace("\\040", " ");
            if canon.starts_with(&mnt)
                && (best.as_ref().map(|(n, _)| mnt.len() > *n).unwrap_or(true))
            {
                best = Some((mnt.len(), fstype.to_string()));
            }
        }
        if let Some((_, fstype)) = best {
            let network = matches!(
                fstype.as_str(),
                "nfs" | "nfs4" | "cifs" | "smb" | "smbfs" | "fuse.sshfs" | "fuse.rclone" | "9p"
            ) || fstype.starts_with("nfs");
            if network {
                return Some(format!(
                    "index directory is on {fstype}; advisory locks may not be reliable on this filesystem"
                ));
            }
        }
    }
    let _ = path;
    None
}

pub fn dir_is_world_readable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            return meta.permissions().mode() & 0o004 != 0;
        }
    }
    let _ = path;
    false
}

pub fn restrict_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    let _ = path;
}

/// Resolve a path an untrusted caller (the MCP `extract` tool) asked for and
/// refuse anything the indexer itself would not read: paths outside the root
/// (including through symlinks), the index directory, non-regular files,
/// files over `max_file_size`, secret names, and default-ignored directories.
/// Relative paths resolve against the root, so a hit's `path` works as is.
pub(crate) fn confine_path(
    root: &Path,
    index_dir: &Path,
    requested: &str,
    opts: &UpdateOptions,
) -> crate::Result<PathBuf> {
    let refuse = |why: &str| crate::Error::invalid(format!("cannot extract {requested}: {why}"));
    let root_canon = normalize_root(root);
    let requested_path = Path::new(requested);
    let joined = if requested_path.is_absolute() {
        requested_path.to_path_buf()
    } else {
        root_canon.join(requested_path)
    };
    let canon = std::fs::canonicalize(&joined).map_err(|_| refuse("no such file"))?;
    if !canon.starts_with(&root_canon) {
        return Err(refuse("the path is outside the indexed root"));
    }
    let index_canon = std::fs::canonicalize(index_dir).unwrap_or_else(|_| index_dir.into());
    if canon.starts_with(&index_canon)
        || rel_of(&root_canon, &canon)
            .split('/')
            .any(|c| c == ".knowwise")
    {
        return Err(refuse("the path is inside the index directory"));
    }
    let meta = std::fs::metadata(&canon).map_err(|_| refuse("no such file"))?;
    let package = is_package_dir(&canon);
    if !meta.is_file() && !package {
        return Err(refuse("not a regular file"));
    }
    let size = if package {
        dir_size(&canon)
    } else {
        meta.len()
    };
    if size > opts.max_file_size {
        return Err(refuse("the file is larger than max_file_size"));
    }
    if !opts.no_default_ignores {
        let whitelist = load_knowwiseignore(&root_canon);
        let whitelisted = matches!(
            match_rel(&whitelist, &root_canon, &canon, package),
            ignore::Match::Whitelist(_)
        );
        if !whitelisted {
            let secret = secret_matcher(&root_canon);
            if matches!(
                match_rel(&secret, &root_canon, &canon, false),
                ignore::Match::Ignore(_)
            ) && !is_keynote_name(&canon)
            {
                return Err(refuse("the name matches a secret-file pattern"));
            }
            if matches!(
                match_rel(&default_matcher(&root_canon), &root_canon, &canon, package),
                ignore::Match::Ignore(_)
            ) {
                return Err(refuse("the path is in a default-ignored directory"));
            }
        }
    }
    Ok(canon)
}
