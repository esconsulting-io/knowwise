//! CLI exit codes, JSON schemas, and the stdio MCP handshake.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_knowwise"))
}

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/corpus")
}

fn run(args: &[&str]) -> std::process::Output {
    Command::new(bin()).args(args).output().unwrap()
}

fn schema(name: &str) -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn assert_schema(name: &str, instance: &serde_json::Value) {
    jsonschema::validate(&schema(name), instance).unwrap_or_else(|err| {
        panic!("{name} rejected {instance}: {err}");
    });
}

#[test]
fn missing_index_is_exit_3_with_the_documented_sentence() {
    let dir = std::env::temp_dir().join(format!("knowwise-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let output = run(&["--root", dir.to_str().unwrap(), "search", "anything"]);
    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = format!(
        "no KnowWise index found for {} (looked for .knowwise/ in this directory and its parents, or --index-dir). Run: knowwise up [PATH]",
        dir.display()
    );
    assert!(stderr.contains(&expected), "{stderr}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["error"], "no_index");
    assert_schema("error.v1.json", &body);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_json_matches_the_schema_and_empty_queries_exit_1() {
    let dir = std::env::temp_dir().join(format!("knowwise-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_corpus(&dir);
    let up = run(&["--format", "json", "up", dir.to_str().unwrap()]);
    assert_eq!(
        up.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&up.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&up.stdout).unwrap();
    assert_eq!(report["schema"], "knowwise.up/v1");

    let search = run(&[
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "json",
        "search",
        "--no-refresh",
        "indemnification",
    ]);
    assert_eq!(
        search.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&search.stderr)
    );
    let body: serde_json::Value = serde_json::from_slice(&search.stdout).unwrap();
    assert_schema("search.v1.json", &body);

    let status = run(&[
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "json",
        "status",
    ]);
    assert_eq!(status.status.code(), Some(0));
    let status_body: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_schema("status.v1.json", &status_body);

    let empty = run(&[
        "--root",
        dir.to_str().unwrap(),
        "search",
        "--no-refresh",
        "zzzzqqqqnotpresent",
    ]);
    assert_eq!(empty.status.code(), Some(1));

    let bad = run(&[
        "--root",
        dir.to_str().unwrap(),
        "search",
        "--snippet-chars",
        "40",
        "--snippet-lines",
        "2",
        "indemnification",
    ]);
    assert_eq!(bad.status.code(), Some(2));

    let huge = run(&[
        "--root",
        dir.to_str().unwrap(),
        "search",
        "--limit",
        "1001",
        "indemnification",
    ]);
    assert_eq!(huge.status.code(), Some(2));

    let formats = run(&["formats", "--format", "json"]);
    assert_eq!(formats.status.code(), Some(0));
    let formats_body: serde_json::Value = serde_json::from_slice(&formats.stdout).unwrap();
    let text = formats_body.to_string();
    assert!(text.contains(".env"));
    assert!(text.contains("*.pem"));
    assert!(text.contains("html"));

    let clean = run(&["--root", dir.to_str().unwrap(), "clean"]);
    assert_eq!(clean.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_stdio_lists_tools_and_does_not_listen() {
    let dir = std::env::temp_dir().join(format!("knowwise-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_corpus(&dir);
    assert!(run(&["up", dir.to_str().unwrap()]).status.success());

    let mut child = Command::new(bin())
        .args(["--root", dir.to_str().unwrap(), "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut owned_sockets = std::collections::HashSet::new();
    if let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", child.id())) {
        for fd in fds.flatten() {
            if let Ok(target) = std::fs::read_link(fd.path()) {
                let text = target.to_string_lossy();
                if let Some(rest) = text.strip_prefix("socket:[") {
                    owned_sockets.insert(rest.trim_end_matches(']').to_string());
                }
            }
        }
    }
    let tcp = std::fs::read_to_string(format!("/proc/{}/net/tcp", child.id())).unwrap_or_default();
    let listening = tcp.lines().any(|line| {
        let mut cols = line.split_whitespace();
        let _sl = cols.next();
        let _local = cols.next();
        let _remote = cols.next();
        let state = cols.next();
        let inode = line.split_whitespace().nth(9);
        state == Some("0A") && inode.is_some_and(|inode| owned_sockets.contains(inode))
    });
    assert!(
        !listening,
        "mcp owns a listening socket:\n{tcp}\nowned={owned_sockets:?}"
    );

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25","capabilities":{{}},"clientInfo":{{"name":"knowwise-test","version":"0"}}}}}}"#
    )
    .unwrap();
    let init = wait_line(&mut lines);
    let init: serde_json::Value = serde_json::from_str(&init).unwrap();
    assert_eq!(init["id"], 1, "{init}");
    assert!(
        init["result"]["serverInfo"]["name"]
            .as_str()
            .unwrap_or("")
            .contains("KnowWise")
            || init["result"].is_object(),
        "{init}"
    );

    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{{}}}}"#
    )
    .unwrap();
    let tools = wait_line(&mut lines);
    assert!(tools.contains("search"), "{tools}");
    assert!(
        tools.contains("boolean") || tools.contains("keyword"),
        "{tools}"
    );

    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"search","arguments":{{"query":"hundred dollars","limit":5}}}}}}"#
    )
    .unwrap();
    let call = wait_line(&mut lines);
    assert!(call.contains("agreement.pdf"), "{call}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = Duration::from_secs(1);
}

fn wait_line(lines: &mut impl Iterator<Item = std::io::Result<String>>) -> String {
    lines.next().unwrap().unwrap()
}

fn copy_corpus(dst: &std::path::Path) {
    fn rec(src: &std::path::Path, dst: &std::path::Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".knowwise" {
                continue;
            }
            let to = dst.join(entry.file_name());
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                rec(&entry.path(), &to);
            } else if kind.is_symlink() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(std::fs::read_link(entry.path()).unwrap(), &to).unwrap();
            } else {
                std::fs::copy(entry.path(), to).unwrap();
            }
        }
    }
    rec(&corpus(), dst);
}

fn small_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("knowwise-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("notes.txt"),
        "The aggregate liability cap is one hundred dollars.\n",
    )
    .unwrap();
    std::fs::canonicalize(&dir).unwrap()
}

#[test]
fn cat_prints_a_hit_and_a_path() {
    let dir = small_root("cat");
    assert!(run(&["up", dir.to_str().unwrap()]).status.success());
    let root = dir.to_str().unwrap();
    let search = run(&["--root", root, "--format", "json", "search", "liability"]);
    assert_eq!(search.status.code(), Some(0));
    let body: serde_json::Value = serde_json::from_slice(&search.stdout).unwrap();
    let hit_id = body["hits"][0]["hit_id"].as_str().unwrap().to_string();
    for reference in [hit_id.as_str(), "notes.txt", "notes.txt#line=1"] {
        let out = run(&["--root", root, "--format", "human", "cat", reference]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "cat {reference}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("liability cap"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_extract_refuses_paths_outside_the_root() {
    let dir = small_root("mcp-extract");
    let outside = small_root("mcp-extract-outside");
    std::fs::write(outside.join("private.txt"), "OUTSIDE-SECRET-MARKER\n").unwrap();
    assert!(run(&["up", dir.to_str().unwrap()]).status.success());

    let mut child = Command::new(bin())
        .args(["--root", dir.to_str().unwrap(), "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // Read on a thread so a hung server fails the test instead of hanging CI.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let response = |id: u64| -> serde_json::Value {
        loop {
            let line = rx
                .recv_timeout(Duration::from_secs(30))
                .expect("mcp server did not answer in 30s");
            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
            if value["id"] == id {
                return value;
            }
        }
    };
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25","capabilities":{{}},"clientInfo":{{"name":"knowwise-test","version":"0"}}}}}}"#
    )
    .unwrap();
    response(1);
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();

    let call = |stdin: &mut std::process::ChildStdin, id: u64, path: &str| {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": "extract", "arguments": { "path": path } }
        });
        writeln!(stdin, "{request}").unwrap();
    };
    call(&mut stdin, 2, "notes.txt");
    let inside = response(2);
    assert!(inside.to_string().contains("liability cap"), "{inside}");

    let outside_path = outside.join("private.txt");
    call(&mut stdin, 3, outside_path.to_str().unwrap());
    let refused = response(3);
    assert!(
        !refused.to_string().contains("OUTSIDE-SECRET-MARKER"),
        "{refused}"
    );
    assert!(refused.to_string().contains("outside"), "{refused}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}
