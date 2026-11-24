//! The committed corpus is the output of this generator.

use std::path::Path;
use std::process::Command;

#[test]
fn regenerating_matches_the_committed_corpus() {
    let out = std::env::temp_dir().join(format!("knowwise-fixture-regen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let status = Command::new(env!("CARGO_BIN_EXE_fixture-gen"))
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let committed = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/corpus");
    assert_trees(&out, &committed);
    let _ = std::fs::remove_dir_all(&out);
}

fn assert_trees(left: &Path, right: &Path) {
    let mut left_files = walk(left);
    let mut right_files = walk(right);
    left_files.sort();
    right_files.sort();
    assert_eq!(left_files, right_files, "file lists differ");
    for rel in &left_files {
        let a = left.join(rel);
        let b = right.join(rel);
        if a.is_symlink() || b.is_symlink() {
            assert_eq!(
                std::fs::read_link(&a).unwrap(),
                std::fs::read_link(&b).unwrap(),
                "{rel:?}"
            );
        } else if a.is_file() {
            assert_eq!(
                std::fs::read(&a).unwrap(),
                std::fs::read(&b).unwrap(),
                "{rel:?}"
            );
        }
    }
}

fn walk(root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".knowwise" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap();
                // The committed tree has a symlink. Windows checkouts and the
                // generator's non-Unix fallback are not the same bytes.
                #[cfg(not(unix))]
                if rel == std::path::Path::new("link-to-readme.txt") {
                    continue;
                }
                out.push(rel.to_path_buf());
            }
        }
    }
    out
}
