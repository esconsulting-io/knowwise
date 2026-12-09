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

/// A `knowwise` command with no `KNOWWISE_*` settings inherited from the
/// developer's shell, so local configuration cannot change test results.
fn command() -> Command {
    let mut cmd = Command::new(bin());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("KNOWWISE_") {
            cmd.env_remove(key);
        }
    }
    cmd
}

fn run(args: &[&str]) -> std::process::Output {
    command().args(args).output().unwrap()
}

fn run_stdin(args: &[&str], stdin: &str) -> std::process::Output {
    let mut child = command()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn closed_stdout_keeps_command_exit_status_without_panicking() {
    for (args, code) in [
        (&["version"][..], 0),
        (&["formats"][..], 0),
        (&["--format", "text", "formats"][..], 0),
        (&["completions", "bash"][..], 0),
        (&["--format", "json", "unknown-command"][..], 2),
        (
            &["--format", "json", "search", "--limit", "0", "query"][..],
            2,
        ),
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let result = command()
            .args(args)
            .stdout(Stdio::from(writer))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(code), "{args:?}: {stderr}");
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        if code == 0 {
            assert!(stderr.is_empty(), "{args:?}: {stderr}");
        }
    }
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
    assert_schema("up.v1.json", &report);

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
    let hit_id = body["hits"][0]["hit_id"].as_str().unwrap().to_string();
    let cat = run(&[
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "json",
        "cat",
        &hit_id,
    ]);
    assert_eq!(cat.status.code(), Some(0));
    assert_schema("cat.v1.json", &serde_json::from_slice(&cat.stdout).unwrap());
    for file in [
        "contract.docx",
        "deck.pptx",
        "agreement.pdf",
        "policy.html",
        "guide.md",
    ] {
        let extract = run(&[
            "--format",
            "json",
            "extract",
            dir.join(file).to_str().unwrap(),
        ]);
        assert_eq!(extract.status.code(), Some(0), "{file}");
        assert_schema(
            "document.v1.json",
            &serde_json::from_slice(&extract.stdout).unwrap(),
        );
    }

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

/// A running `knowwise mcp` with a reader thread, so a hung server fails a
/// test after a timeout instead of blocking CI.
struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    rx: std::sync::mpsc::Receiver<String>,
    next_id: u64,
    init: serde_json::Value,
}

impl McpSession {
    fn start(root: &std::path::Path) -> Self {
        let mut child = command()
            .args(["--root", root.to_str().unwrap(), "mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            child,
            stdin,
            rx,
            next_id: 1,
            init: serde_json::Value::Null,
        };
        session.init = session.request(
            "initialize",
            serde_json::json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "knowwise-test", "version": "0" }
            }),
        );
        session.notify("notifications/initialized");
        session
    }

    fn notify(&mut self, method: &str) {
        let body = serde_json::json!({ "jsonrpc": "2.0", "method": method });
        writeln!(self.stdin, "{body}").unwrap();
    }

    fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        let body =
            serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(self.stdin, "{body}").unwrap();
        loop {
            let line = self
                .rx
                .recv_timeout(Duration::from_secs(30))
                .expect("mcp server did not answer in 30s");
            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
            if value["id"] == id {
                return value;
            }
        }
    }

    fn call(&mut self, tool: &str, arguments: serde_json::Value) -> serde_json::Value {
        self.request(
            "tools/call",
            serde_json::json!({ "name": tool, "arguments": arguments }),
        )
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Socket inodes the process owns that are listening (TCP state 0A), over IPv4 and IPv6.
#[cfg(target_os = "linux")]
fn listening_sockets(pid: u32) -> Vec<String> {
    let mut owned = std::collections::HashSet::new();
    if let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
        for fd in fds.flatten() {
            if let Ok(target) = std::fs::read_link(fd.path()) {
                let text = target.to_string_lossy().to_string();
                if let Some(rest) = text.strip_prefix("socket:[") {
                    owned.insert(rest.trim_end_matches(']').to_string());
                }
            }
        }
    }
    let mut listening = Vec::new();
    for table in ["tcp", "tcp6"] {
        let text = std::fs::read_to_string(format!("/proc/{pid}/net/{table}")).unwrap_or_default();
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.get(3) == Some(&"0A") && cols.get(9).is_some_and(|i| owned.contains(*i)) {
                listening.push(line.to_string());
            }
        }
    }
    listening
}

#[test]
fn mcp_stdio_lists_tools_and_does_not_listen() {
    let dir = std::env::temp_dir().join(format!("knowwise-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_corpus(&dir);
    assert!(run(&["up", dir.to_str().unwrap()]).status.success());

    let mut session = McpSession::start(&dir);
    assert_eq!(
        session.init["result"]["serverInfo"]["name"], "KnowWise",
        "{}",
        session.init
    );
    // Checked after the handshake, when the server is fully up.
    #[cfg(target_os = "linux")]
    {
        let listening = listening_sockets(session.child.id());
        assert!(listening.is_empty(), "mcp listens: {listening:?}");
    }

    let tools = session.request("tools/list", serde_json::json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for want in ["search", "cat", "extract", "status", "index"] {
        assert!(names.contains(&want), "{names:?}");
    }
    let search_tool = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "search")
        .unwrap();
    assert!(
        search_tool["description"]
            .as_str()
            .unwrap()
            .contains("boolean operators"),
        "{search_tool}"
    );

    let call = session.call(
        "search",
        serde_json::json!({ "query": "hundred dollars", "limit": 5 }),
    );
    assert_eq!(call["result"]["isError"], false, "{call}");
    let body = &call["result"]["structuredContent"];
    assert_schema("search.v1.json", body);
    assert_eq!(body["hits"][0]["path"], "agreement.pdf", "{body}");
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exit_codes_4_5_and_6() {
    let dir = std::env::temp_dir().join(format!("knowwise-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_corpus(&dir);
    let root = dir.to_str().unwrap();

    // 6: --strict and a file failed (the corpus has broken.pdf).
    let strict = run(&["up", root, "--strict"]);
    assert_eq!(strict.status.code(), Some(6));

    // 5: another writer holds the lock past --lock-timeout.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(".knowwise").join("lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let locked = run(&["up", root, "--lock-timeout", "0"]);
    assert_eq!(locked.status.code(), Some(5));
    drop(lock);

    // 4: an index written by a newer KnowWise is refused, never rebuilt.
    let version = dir.join(".knowwise").join("VERSION");
    let text = std::fs::read_to_string(&version).unwrap();
    let newer: String = text
        .lines()
        .map(|line| {
            if line.starts_with("knowwise-index ") {
                "knowwise-index 999".to_string()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&version, newer).unwrap();
    let refused = run(&[
        "--root",
        root,
        "--format",
        "json",
        "search",
        "indemnification",
    ]);
    assert_eq!(refused.status.code(), Some(4));
    let body: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(body["error"], "incompatible_index");
    assert_schema("error.v1.json", &body);
    let _ = std::fs::remove_dir_all(&dir);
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
    let mut session = McpSession::start(&dir);

    let inside = session.call("extract", serde_json::json!({ "path": "notes.txt" }));
    assert_eq!(inside["result"]["isError"], false, "{inside}");
    assert_schema("document.v1.json", &inside["result"]["structuredContent"]);
    assert!(inside.to_string().contains("liability cap"), "{inside}");

    let outside_path = outside.join("private.txt");
    let refused = session.call(
        "extract",
        serde_json::json!({ "path": outside_path.to_str().unwrap() }),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        !refused.to_string().contains("OUTSIDE-SECRET-MARKER"),
        "{refused}"
    );
    assert!(refused.to_string().contains("outside"), "{refused}");
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn help_and_version_exit_0_and_usage_errors_exit_2() {
    assert_eq!(run(&["--version"]).status.code(), Some(0));
    assert_eq!(run(&["--help"]).status.code(), Some(0));
    assert_eq!(run(&["search", "--help"]).status.code(), Some(0));

    let bad = run(&["--format", "json", "search", "--no-such-flag"]);
    assert_eq!(bad.status.code(), Some(2));
    let body: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(body["error"], "invalid_request");
    assert_schema("error.v1.json", &body);

    let bad_color = run(&["--color", "sometimes", "status"]);
    assert_eq!(bad_color.status.code(), Some(2));
}

#[test]
fn argument_errors_win_over_a_missing_index_and_follow_format() {
    let dir = std::env::temp_dir().join(format!("knowwise-noindex-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.to_str().unwrap();
    let limit = run(&["--root", root, "search", "x", "--limit", "1001"]);
    assert_eq!(limit.status.code(), Some(2));

    // --format human on a pipe: the error is text on stderr, stdout is empty.
    let human = run(&["--root", root, "--format", "human", "status"]);
    assert_eq!(human.status.code(), Some(3));
    assert!(
        human.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&human.stdout)
    );
    assert!(!human.stderr.is_empty());

    // The MCP server keeps stdout for JSON-RPC, even when it cannot start.
    let mcp = command()
        .args(["--root", root, "mcp"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(mcp.status.code(), Some(3));
    assert!(
        mcp.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&mcp.stdout)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jsonl_prints_one_hit_per_line() {
    let dir = small_root("jsonl");
    std::fs::write(dir.join("more.txt"), "another liability note\n").unwrap();
    assert!(run(&["up", dir.to_str().unwrap()]).status.success());
    let out = run(&[
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "jsonl",
        "search",
        "liability",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    for line in lines {
        let hit: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(hit["hit_id"].as_str().unwrap().starts_with("h_"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_tool_failures_are_is_error_results() {
    let dir = small_root("mcp-errors");
    assert!(run(&["up", dir.to_str().unwrap()]).status.success());
    let mut session = McpSession::start(&dir);
    assert_eq!(
        session.init["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION"),
        "{}",
        session.init
    );
    let failed = session.call(
        "cat",
        serde_json::json!({ "reference": "notes.txt#chapter=2" }),
    );
    assert!(failed.get("error").is_none(), "{failed}");
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_schema("error.v1.json", &failed["result"]["structuredContent"]);
    assert_eq!(
        failed["result"]["structuredContent"]["error"], "invalid_request",
        "{failed}"
    );
    let too_many = session.call(
        "search",
        serde_json::json!({ "query": "liability", "limit": 5000 }),
    );
    assert_eq!(too_many["result"]["isError"], true, "{too_many}");
    let paged = session.call(
        "search",
        serde_json::json!({ "query": "liability", "types": ["text"], "paths": ["*.txt"] }),
    );
    assert_eq!(
        paged["result"]["structuredContent"]["total_hits"], 1,
        "{paged}"
    );
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

fn stdout_ok(args: &[&str]) -> String {
    let out = run(args);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{args:?}\nstderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn human_text_and_md_are_different_formats() {
    let dir = small_root("formats-out");
    std::fs::write(
        dir.join("guide.md"),
        "# Liability\n\nThe cap is forty dollars.\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    stdout_ok(&["--format", "json", "up", root]);

    let up_json = stdout_ok(&["--format", "json", "up", root]);
    let up_jsonl = stdout_ok(&["--format", "jsonl", "up", root]);
    let up_human = stdout_ok(&["--format", "human", "up", root]);
    let up_text = stdout_ok(&["--format", "text", "up", root]);
    let up_md = stdout_ok(&["--format", "md", "up", root]);
    assert!(up_json.trim_start().starts_with('{'), "{up_json}");
    assert!(serde_json::from_str::<serde_json::Value>(&up_json).is_ok());
    assert!(serde_json::from_str::<serde_json::Value>(&up_jsonl).is_ok());
    assert_ne!(up_human, up_text);
    assert_ne!(up_human, up_md);
    assert_ne!(up_text, up_md);
    assert_ne!(up_human, up_json);
    assert!(!up_human.trim_start().starts_with('{'), "{up_human}");
    assert!(up_human.contains("indexed"), "{up_human}");
    assert!(up_text.contains("files_indexed\t"), "{up_text}");
    assert!(up_md.contains("# Update"), "{up_md}");

    let search = |fmt: &str| {
        stdout_ok(&[
            "--root",
            root,
            "--format",
            fmt,
            "search",
            "--no-refresh",
            "liability",
        ])
    };
    let human = search("human");
    let text = search("text");
    let md = search("md");
    let json = search("json");
    let jsonl = search("jsonl");
    let body: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(body["schema"], "knowwise.search/v1");
    let hits = body["hits"].as_array().unwrap();
    assert!(hits.len() >= 2, "{json}");
    assert_ne!(json, jsonl);
    assert_eq!(
        jsonl.lines().filter(|line| !line.is_empty()).count(),
        hits.len()
    );
    for line in jsonl.lines() {
        let hit: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(hit.get("schema").is_none(), "{hit}");
        assert!(hit["hit_id"].as_str().unwrap().starts_with("h_"));
    }
    assert_ne!(human, text);
    assert_ne!(human, md);
    assert_ne!(text, md);
    assert!(human.contains("\n  "), "{human}");
    assert!(human.contains('\t'), "{human}");
    assert!(!human.contains("line:"), "{human}");
    assert!(!human.trim_start().starts_with('{'));
    assert_eq!(
        text.lines().filter(|line| !line.is_empty()).count(),
        hits.len()
    );
    assert!(text.contains("line:"), "{text}");
    assert!(text.contains('\t'), "{text}");
    assert!(!text.contains("## "), "{text}");
    assert!(md.contains("# Search"), "{md}");
    assert!(md.contains("## "), "{md}");
    assert!(md.contains("line:"), "{md}");
    assert!(md.contains("**"), "{md}");
    assert_eq!(human.lines().count(), hits.len() * 2, "{human}");

    let hit = &hits[0];
    let hit_id = hit["hit_id"].as_str().unwrap();
    let path = hit["path"].as_str().unwrap();
    let cat = |fmt: &str| stdout_ok(&["--root", root, "--format", fmt, "cat", hit_id]);
    let cat_human = cat("human");
    let cat_text = cat("text");
    let cat_md = cat("md");
    let cat_json = cat("json");
    assert!(cat_json.trim_start().starts_with('{'));
    assert_ne!(cat_human, cat_text);
    assert_ne!(cat_human, cat_md);
    assert_ne!(cat_text, cat_md);
    assert!(cat_human.contains(path), "{cat_human}");
    assert!(cat_human.contains("line:"), "{cat_human}");
    assert!(!cat_human.contains("<!--"), "{cat_human}");
    assert!(!cat_text.contains(path), "{cat_text}");
    assert!(!cat_text.contains("<!--"), "{cat_text}");
    assert!(
        cat_text.to_lowercase().contains("cap") || cat_text.to_lowercase().contains("liability")
    );
    assert!(cat_md.starts_with("# "), "{cat_md}");
    assert!(cat_md.contains(path), "{cat_md}");

    let guide = dir.join("guide.md");
    let guide = guide.to_str().unwrap();
    let ex_human = stdout_ok(&["--format", "human", "extract", guide]);
    let ex_text = stdout_ok(&["--format", "text", "extract", guide]);
    let ex_md = stdout_ok(&["--format", "md", "extract", guide]);
    let ex_json = stdout_ok(&["--format", "json", "extract", guide]);
    assert!(ex_json.trim_start().starts_with('{'));
    assert_ne!(ex_human, ex_text);
    assert_ne!(ex_human, ex_md);
    assert_ne!(ex_text, ex_md);
    assert!(ex_human.contains("line:"), "{ex_human}");
    assert!(ex_md.contains("# Liability"), "{ex_md}");
    assert!(!ex_text.contains('#'), "{ex_text}");
    assert!(ex_text.contains("Liability"), "{ex_text}");
    assert!(ex_text.contains("forty dollars"), "{ex_text}");

    let pdf = corpus().join("agreement.pdf");
    let pdf_human = stdout_ok(&["--format", "human", "extract", pdf.to_str().unwrap()]);
    let pdf_text = stdout_ok(&["--format", "text", "extract", pdf.to_str().unwrap()]);
    assert!(pdf_human.contains("page:"), "{pdf_human}");
    assert!(!pdf_text.contains("page:"), "{pdf_text}");
    assert_ne!(pdf_human, pdf_text);

    let docx = corpus().join("contract.docx");
    let docx_human = stdout_ok(&["--format", "human", "extract", docx.to_str().unwrap()]);
    assert!(docx_human.contains("paragraph:"), "{docx_human}");

    let pptx = corpus().join("deck.pptx");
    let pptx_human = stdout_ok(&["--format", "human", "extract", pptx.to_str().unwrap()]);
    assert!(pptx_human.contains("slide:"), "{pptx_human}");

    let status_human = stdout_ok(&["--root", root, "--format", "human", "status"]);
    let status_text = stdout_ok(&["--root", root, "--format", "text", "status"]);
    let status_md = stdout_ok(&["--root", root, "--format", "md", "status"]);
    assert_ne!(status_human, status_text);
    assert_ne!(status_human, status_md);
    assert_ne!(status_text, status_md);
    assert!(status_human.contains("document"), "{status_human}");
    assert!(!status_human.trim_start().starts_with('{'));
    assert!(status_text.contains("documents\t"), "{status_text}");
    assert!(status_md.contains("# Status"), "{status_md}");

    let formats_human = stdout_ok(&["formats", "--format", "human"]);
    let formats_text = stdout_ok(&["formats", "--format", "text"]);
    let formats_md = stdout_ok(&["formats", "--format", "md"]);
    assert_ne!(formats_human, formats_text);
    assert_ne!(formats_human, formats_md);
    assert_ne!(formats_text, formats_md);
    assert!(formats_human.contains("markdown"), "{formats_human}");
    assert!(formats_human.contains(".md"), "{formats_human}");
    assert!(!formats_human.trim_start().starts_with('{'));
    assert!(
        formats_text
            .lines()
            .any(|line| line.starts_with("format\tmarkdown\t")),
        "{formats_text}"
    );
    assert!(
        formats_text
            .lines()
            .any(|line| line.starts_with("ignore\tsecret\t.env")),
        "{formats_text}"
    );
    assert!(formats_md.contains("# Formats"), "{formats_md}");
    assert!(formats_md.contains("| markdown |"), "{formats_md}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_and_cat_read_stdin_when_the_argument_is_omitted() {
    let dir = small_root("stdin");
    let root = dir.to_str().unwrap();

    // A missing cat reference is a usage error before the index is opened.
    // A search with no keywords does not read stdin.
    let missing_cat = run(&["--root", root, "--format", "human", "cat"]);
    assert_eq!(missing_cat.status.code(), Some(2));
    assert!(missing_cat.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing_cat.stderr).contains("stdin"));

    assert!(run(&["up", root]).status.success());

    let from_args = run(&[
        "--root",
        root,
        "--format",
        "json",
        "search",
        "--no-refresh",
        "liability",
        "cap",
    ]);
    let args_body: serde_json::Value = serde_json::from_slice(&from_args.stdout).unwrap();

    // No `-`: the pipe is not the query, even when it holds keywords.
    let ignored = run_stdin(
        &["--root", root, "--format", "json", "search", "--no-refresh"],
        "liability\ncap\n",
    );
    assert_eq!(ignored.status.code(), Some(1));
    let ignored_body: serde_json::Value = serde_json::from_slice(&ignored.stdout).unwrap();
    assert_eq!(ignored_body["query"], "");
    assert!(ignored_body["hits"].as_array().unwrap().is_empty());

    let dashed = run_stdin(
        &[
            "--root",
            root,
            "--format",
            "json",
            "search",
            "--no-refresh",
            "-",
        ],
        "  liability   cap  ",
    );
    assert_eq!(dashed.status.code(), Some(0));
    let dashed_body: serde_json::Value = serde_json::from_slice(&dashed.stdout).unwrap();
    assert_eq!(dashed_body["query"], "liability cap");
    assert_eq!(dashed_body["hits"], args_body["hits"]);
    assert_schema("search.v1.json", &dashed_body);

    // Keywords on the command line win over a pipe.
    let args_win = run_stdin(
        &[
            "--root",
            root,
            "--format",
            "json",
            "search",
            "--no-refresh",
            "zzzznotfound",
        ],
        "liability",
    );
    assert_eq!(args_win.status.code(), Some(1));

    let cat_stdin = run_stdin(&["--root", root, "--format", "json", "cat"], "notes.txt\n");
    assert_eq!(cat_stdin.status.code(), Some(0));
    let cat_body: serde_json::Value = serde_json::from_slice(&cat_stdin.stdout).unwrap();
    assert_schema("cat.v1.json", &cat_body);
    assert!(cat_body["markdown"]
        .as_str()
        .unwrap()
        .contains("liability cap"));

    let cat_lines = run_stdin(
        &["--root", root, "--format", "text", "cat", "-"],
        "\nnotes.txt\nnotes.txt#line=1\n",
    );
    assert_eq!(
        cat_lines.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&cat_lines.stderr)
    );
    let text = String::from_utf8_lossy(&cat_lines.stdout);
    assert_eq!(text.matches("liability cap").count(), 2, "{text}");

    let cat_many = run_stdin(
        &["--root", root, "--format", "json", "cat"],
        "notes.txt\nnotes.txt#line=1\n",
    );
    assert_eq!(cat_many.status.code(), Some(0));
    let cat_many_body: serde_json::Value = serde_json::from_slice(&cat_many.stdout).unwrap();
    let cat_many_hits = cat_many_body.as_array().unwrap();
    assert_eq!(cat_many_hits.len(), 2);
    for hit in cat_many_hits {
        assert_schema("cat.v1.json", hit);
    }

    let cat_failed = run_stdin(
        &["--root", root, "--format", "human", "cat"],
        "notes.txt\nmissing.txt\n",
    );
    assert_eq!(cat_failed.status.code(), Some(2));
    assert!(
        cat_failed.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&cat_failed.stdout)
    );
    assert!(String::from_utf8_lossy(&cat_failed.stderr).contains("missing.txt"));

    let cat_failed_json = run_stdin(
        &["--root", root, "--format", "json", "cat"],
        "notes.txt\nmissing.txt\n",
    );
    assert_eq!(cat_failed_json.status.code(), Some(2));
    let cat_err: serde_json::Value = serde_json::from_slice(&cat_failed_json.stdout).unwrap();
    assert_eq!(cat_err["error"], "invalid_request");
    assert!(!String::from_utf8_lossy(&cat_failed_json.stdout).contains("one hundred"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn markdown_search_count_includes_the_offset() {
    let dir = small_root("offset");
    let root = dir.to_str().unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.join(name), "offsetword appears here\n").unwrap();
    }
    assert!(run(&["up", root]).status.success());
    let page = |offset: &str| {
        stdout_ok(&[
            "--root",
            root,
            "--format",
            "md",
            "search",
            "--no-refresh",
            "--limit",
            "1",
            "--offset",
            offset,
            "offsetword",
        ])
    };
    let first = page("0");
    let second = page("1");
    assert!(first.contains("1 of 3 hits"), "{first}");
    assert!(second.contains("2 of 3 hits"), "{second}");
    assert_ne!(first, second);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_symbol_and_outline_over_mcp_and_cli() {
    let dir = std::env::temp_dir().join(format!("knowwise-symbols-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.py"),
        "class Query:\n    def add_q(self, q):\n        return q\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    assert!(run(&["up", root]).status.success());

    let found = stdout_ok(&[
        "--root", root, "--format", "json", "find", "--lang", "python", "add_q",
    ]);
    let body: serde_json::Value = serde_json::from_str(&found).unwrap();
    assert_eq!(body["schema"], "knowwise.find/v1");
    assert_eq!(body["hits"][0]["symbol"], "Query.add_q");
    assert_eq!(body["hits"][0]["parent"], "Query");
    assert_eq!(body["hits"][0]["path"], "app.py");

    let outline = stdout_ok(&["--root", root, "--format", "json", "outline", "app.py"]);
    let outline: serde_json::Value = serde_json::from_str(&outline).unwrap();
    assert_eq!(outline["symbol_source"], "scanner");
    assert!(outline["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["symbol"] == "Query.add_q"));

    let route = stdout_ok(&["--root", root, "--format", "json", "route", "app.py"]);
    let route: serde_json::Value = serde_json::from_str(&route).unwrap();
    assert_eq!(route["class"], "code");
    assert_eq!(route["analyzer"], "code-v1");

    let mut session = McpSession::start(&dir);
    let tools = session.request("tools/list", serde_json::json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"find_symbol"), "{names:?}");
    assert!(names.contains(&"outline"), "{names:?}");
    let search_tool = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "search")
        .unwrap();
    let description = search_tool["description"].as_str().unwrap();
    assert!(description.contains("boolean operators"), "{description}");
    assert!(description.contains("rg -n"), "{description}");

    let call = session.call(
        "find_symbol",
        serde_json::json!({ "name": "add_q", "lang": "python" }),
    );
    assert_eq!(call["result"]["isError"], false, "{call}");
    let hit = &call["result"]["structuredContent"]["hits"][0];
    assert_eq!(hit["symbol"], "Query.add_q");
    assert_eq!(hit["parent"], "Query");

    let outlined = session.call("outline", serde_json::json!({ "path": "app.py" }));
    assert_eq!(outlined["result"]["isError"], false, "{outlined}");
    assert_eq!(
        outlined["result"]["structuredContent"]["symbol_source"],
        "scanner"
    );
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}
