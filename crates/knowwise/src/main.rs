//! KnowWise command line. Every command calls `knowwise_core` and nothing private.

mod mcp;
mod output;

use clap::{ArgAction, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{Generator, Shell};
use knowwise_core::{
    parse_duration, parse_include, parse_types, CatRef, ExtractOptions, FormatRegistry, Index,
    IndexLocation, RefreshMode, SearchRequest, SnippetMode, UpdateOptions, ERROR_SCHEMA,
};
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "knowwise", version, about = "Index a folder and search it")]
struct Cli {
    /// Output format: `human` (terminal layout), `text` (one tab-separated record per line),
    /// `md` (Markdown), `json` (one JSON document), or `jsonl` (one JSON value per line;
    /// search prints one hit per line).
    #[arg(long, global = true, value_enum, env = "KNOWWISE_FORMAT")]
    format: Option<OutFormat>,
    #[arg(long, global = true, env = "KNOWWISE_INDEX_DIR")]
    index_dir: Option<PathBuf>,
    #[arg(long, global = true, env = "KNOWWISE_ROOT")]
    root: Option<PathBuf>,
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
    #[arg(short, long, global = true, action = ArgAction::SetTrue)]
    quiet: bool,
    #[arg(
        long,
        global = true,
        value_enum,
        env = "KNOWWISE_LOG",
        default_value = "text"
    )]
    log_format: LogFormat,
    #[arg(long, global = true, value_enum, default_value = "auto")]
    color: ColorChoice,
    #[arg(long, global = true, env = "KNOWWISE_THREADS")]
    threads: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum LogFormat {
    Text,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum ColorChoice {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum OutFormat {
    Human,
    Json,
    Jsonl,
    Md,
    Text,
}

#[derive(Subcommand)]
enum Command {
    /// Build or refresh the index.
    Up {
        path: Option<PathBuf>,
        #[arg(long)]
        rebuild: bool,
        #[arg(long)]
        max_file_size: Option<u64>,
        #[arg(long)]
        types: Option<String>,
        #[arg(long)]
        include: Option<String>,
        #[arg(long)]
        hidden: bool,
        #[arg(long)]
        no_ignore: bool,
        #[arg(long)]
        no_default_ignores: bool,
        #[arg(long)]
        follow_symlinks: bool,
        #[arg(long)]
        allow_outside_root: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        timeout_per_file: Option<String>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        no_auto_rebuild: bool,
        #[arg(long)]
        no_store_text: bool,
        #[arg(long)]
        memory_limit: Option<u64>,
        #[arg(long)]
        lock_timeout: Option<String>,
        /// Index lockfiles, source maps, minified files, and generated headers.
        #[arg(long)]
        include_generated: bool,
    },
    /// Keyword search. Punctuation is ignored. There is no query syntax.
    ///
    /// Pass `-` as the only keyword to read one query from stdin. With no
    /// keywords, stdin is not read.
    Search {
        /// Keywords. Pass `-` alone to read the query from stdin.
        query: Vec<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long)]
        r#type: Vec<String>,
        #[arg(long)]
        path: Vec<String>,
        #[arg(long)]
        snippet_chars: Option<usize>,
        #[arg(long)]
        snippet_lines: Option<usize>,
        #[arg(long)]
        full_chunk: bool,
        #[arg(long)]
        dedupe_docs: bool,
        #[arg(long)]
        no_refresh: bool,
        #[arg(long, env = "KNOWWISE_REFRESH_TIMEOUT")]
        refresh_timeout: Option<String>,
        #[arg(long)]
        explain: bool,
        /// Only this language, such as `python` or `rust`.
        #[arg(long)]
        lang: Option<String>,
        /// `definition` keeps symbol chunks. `any` is the default.
        #[arg(long)]
        kind: Option<String>,
        /// Snippet window in source lines.
        #[arg(long)]
        context_lines: Option<u32>,
        /// Do not down-rank test paths.
        #[arg(long)]
        no_demote_tests: bool,
    },
    /// Definitions by name or partial name. For a literal or regex search, use ripgrep.
    Find {
        name: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        path: Vec<String>,
    },
    /// Symbols in one file, from the line scanner.
    Outline { path: PathBuf },
    /// Print how a file would be routed (prose or code, language, chunker).
    Route { path: PathBuf },
    /// Print indexed text for a hit id or `path#page=N`.
    ///
    /// With no reference, or `-`, read one reference per line from stdin.
    Cat {
        /// Hit id (`h_<hex>:<n>`) or `path#page=N`. Reads stdin when omitted or `-`.
        reference: Option<String>,
        #[arg(long, default_value_t = 0)]
        context: u32,
    },
    /// Extract one file.
    Extract {
        path: PathBuf,
        /// Format for this file, overriding the global `--format`.
        /// `md` is Markdown, `text` is the plain text of each block, and `human` prefixes each block with its locator.
        #[arg(long, value_enum)]
        format: Option<OutFormat>,
        #[arg(long)]
        include: Option<String>,
    },
    /// Index summary.
    Status,
    /// Delete the index directory.
    Clean {
        #[arg(long)]
        yes: bool,
    },
    /// List supported formats and default ignores.
    Formats,
    /// Print the version.
    Version,
    /// Serve the index over MCP on stdin/stdout.
    Mcp,
    /// Print a shell completion script.
    Completions { shell: Shell },
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => return ExitCode::from(clap_failure(&err)),
    };
    init_tracing(&cli);
    let format = desired_format(cli.format);
    // The MCP server owns stdout for JSON-RPC, so its errors go to stderr.
    let error_format = if matches!(cli.command, Command::Mcp) {
        OutFormat::Human
    } else {
        format
    };
    let code = match run(cli, format, &mut io::stdout()) {
        Ok(code) => code,
        Err(err) => {
            emit_error(&err, error_format);
            err.code()
        }
    };
    ExitCode::from(code.clamp(0, 255) as u8)
}

/// `--help` and `--version` are successes (exit 0). A usage error exits 2,
/// and when the output is JSON it is also printed as `knowwise.error/v1`.
fn clap_failure(err: &clap::Error) -> u8 {
    if !err.use_stderr() {
        let _ = err.print();
        return 0;
    }
    let _ = err.print();
    if matches!(format_from_args(), OutFormat::Json | OutFormat::Jsonl) {
        let message = err.render().to_string();
        let first = message
            .lines()
            .next()
            .unwrap_or("")
            .trim_start_matches("error: ");
        let body = serde_json::json!({
            "schema": ERROR_SCHEMA,
            "error": "invalid_request",
            "message": first,
            "hint": "run `knowwise --help`",
        });
        let _ = writeln!(io::stdout(), "{body}");
    }
    2
}

/// The output format when argument parsing failed: `--format X` if it can
/// still be read, then `KNOWWISE_FORMAT`, then the terminal check.
fn format_from_args() -> OutFormat {
    let args: Vec<String> = std::env::args().collect();
    let mut flag = None;
    for (i, arg) in args.iter().enumerate() {
        let value = if let Some(v) = arg.strip_prefix("--format=") {
            Some(v.to_string())
        } else if arg == "--format" {
            args.get(i + 1).cloned()
        } else {
            None
        };
        if let Some(v) = value {
            flag = OutFormat::from_str(&v, true).ok();
        }
    }
    if flag.is_none() {
        flag = std::env::var("KNOWWISE_FORMAT")
            .ok()
            .and_then(|v| OutFormat::from_str(&v, true).ok());
    }
    desired_format(flag)
}

#[allow(clippy::field_reassign_with_default)]
fn run(cli: Cli, format: OutFormat, stdout: &mut impl Write) -> knowwise_core::Result<i32> {
    match cli.command {
        Command::Up {
            path,
            rebuild,
            max_file_size,
            types,
            include,
            hidden,
            no_ignore,
            no_default_ignores,
            follow_symlinks,
            allow_outside_root,
            dry_run,
            timeout_per_file,
            strict,
            no_auto_rebuild,
            no_store_text,
            memory_limit,
            lock_timeout,
            include_generated,
        } => {
            let root = path
                .or(cli.root.clone())
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let index = mcp::create_index(root, cli.index_dir.clone())?;
            let mut opts = UpdateOptions::default();
            opts.rebuild = rebuild;
            opts.hidden = hidden;
            opts.no_ignore = no_ignore;
            opts.no_default_ignores = no_default_ignores;
            opts.follow_symlinks = follow_symlinks;
            opts.allow_outside_root = allow_outside_root;
            opts.dry_run = dry_run;
            opts.no_auto_rebuild = no_auto_rebuild;
            opts.store_text = !no_store_text;
            opts.include_generated = include_generated;
            if let Some(n) = cli.threads {
                opts.threads = n;
            }
            if let Some(size) = max_file_size {
                opts.max_file_size = size;
            }
            if let Some(limit) = memory_limit {
                opts.memory_limit = limit;
            }
            if let Some(spec) = types {
                opts.types = Some(parse_types(&spec)?);
            }
            if let Some(spec) = include {
                let (comments, deletions) = parse_include(&spec)?;
                opts.include_comments = comments;
                opts.include_deletions = deletions;
            }
            if let Some(spec) = timeout_per_file {
                opts.timeout_per_file = parse_duration(&spec)?;
            }
            if let Some(spec) = lock_timeout {
                opts.lock_timeout = parse_duration(&spec)?;
            }
            let cancel = install_cancel();
            opts.cancel = cancel;
            let report = index.update(&opts)?;
            let written = output::emit_update(stdout, &report, format);
            Ok(output_exit_code(
                written,
                if strict && report.files_failed > 0 {
                    6
                } else {
                    0
                },
            ))
        }
        Command::Search {
            query,
            limit,
            offset,
            r#type,
            path,
            snippet_chars,
            snippet_lines,
            full_chunk,
            dedupe_docs,
            no_refresh,
            refresh_timeout,
            explain,
            lang,
            kind,
            context_lines,
            no_demote_tests,
        } => {
            // Bad arguments are reported before the index is opened, so they
            // exit 2 even where there is no index.
            if limit == 0 || limit > 1000 {
                return Err(knowwise_core::Error::invalid(
                    "--limit must be between 1 and 1000",
                ));
            }
            let query = search_query(query)?;
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let mut request = SearchRequest::new(query);
            request.limit = limit;
            request.offset = offset;
            request.path_globs = path;
            request.dedupe_docs = dedupe_docs;
            request.explain = explain;
            request.lang = lang;
            request.kind = kind;
            request.context_lines = context_lines;
            request.demote_tests = !no_demote_tests;
            if let Some(n) = cli.threads {
                request.threads = n;
            }
            for spec in r#type {
                request.types.extend(parse_types(&spec)?);
            }
            let modes = snippet_chars.is_some() as u8
                + snippet_lines.is_some() as u8
                + u8::from(full_chunk);
            if modes > 1 {
                return Err(knowwise_core::Error::invalid(
                    "--snippet-chars, --snippet-lines, and --full-chunk are mutually exclusive",
                ));
            }
            if let Some(n) = snippet_chars {
                request.snippet = SnippetMode::Chars(n);
            } else if let Some(n) = snippet_lines {
                request.snippet = SnippetMode::Lines(n);
            } else if full_chunk {
                request.snippet = SnippetMode::FullChunk;
            }
            let no_refresh =
                no_refresh || std::env::var("KNOWWISE_NO_REFRESH").ok().as_deref() == Some("1");
            if no_refresh {
                request.refresh = RefreshMode::Disabled;
            } else if let Some(spec) = refresh_timeout {
                request.refresh = RefreshMode::Auto {
                    timeout: parse_duration(&spec)?,
                };
            }
            request.cancel = install_cancel();
            let response = index.search(&request)?;
            let written = output::emit_search(stdout, &response, offset, format);
            Ok(output_exit_code(
                written,
                i32::from(response.hits.is_empty()),
            ))
        }
        Command::Find {
            name,
            kind,
            lang,
            path,
        } => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let response = index.find_symbol(&name, kind.as_deref(), lang.as_deref(), &path)?;
            let written = output::emit_find(stdout, &response, format);
            Ok(output_exit_code(
                written,
                i32::from(response.hits.is_empty()),
            ))
        }
        Command::Outline { path } => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let rel = path.display().to_string();
            let report = index.outline(&rel)?;
            let written = output::emit_outline(stdout, &report, format);
            Ok(output_exit_code(written, 0))
        }
        Command::Route { path } => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let rel = path.display().to_string();
            let report = index.explain_route(&rel)?;
            let written = output::emit_route(stdout, &report, format);
            Ok(output_exit_code(written, 0))
        }
        Command::Cat { reference, context } => {
            let references = cat_references(reference)?;
            let parsed = references
                .iter()
                .map(|reference| CatRef::parse(reference))
                .collect::<knowwise_core::Result<Vec<_>>>()?;
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            // Resolve every reference before printing, so a later failure
            // does not leave earlier results on stdout.
            let mut results = Vec::with_capacity(parsed.len());
            for cat_ref in &parsed {
                results.push(index.cat(cat_ref, context)?);
            }
            let written = output::emit_cats(stdout, &results, format);
            Ok(output_exit_code(written, 0))
        }
        Command::Extract {
            path,
            format: extract_format,
            include,
        } => {
            let mut opts = ExtractOptions::default();
            if let Some(spec) = include {
                let (comments, deletions) = parse_include(&spec)?;
                opts.include_comments = comments;
                opts.include_deletions = deletions;
            }
            let document = knowwise_core::extract(&path, &opts)?;
            let format = extract_format.unwrap_or(format);
            let written = output::emit_document(stdout, &path, &document, format);
            Ok(output_exit_code(written, 0))
        }
        Command::Status => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let report = index.status()?;
            let written = output::emit_status(stdout, &report, format);
            Ok(output_exit_code(written, 0))
        }
        Command::Clean { yes } => {
            if !yes && std::io::stdin().is_terminal() {
                eprint!("delete the index directory? [y/N] ");
                let _ = std::io::stderr().flush();
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer).ok();
                if !matches!(answer.trim(), "y" | "Y" | "yes") {
                    return Err(knowwise_core::Error::invalid("clean cancelled"));
                }
            } else if !yes {
                return Err(knowwise_core::Error::invalid(
                    "clean requires --yes when stdin is not a terminal",
                ));
            }
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            index.clean()?;
            Ok(0)
        }
        Command::Formats => {
            let report = FormatRegistry::default().report();
            let written = output::emit_formats(stdout, &report, format);
            Ok(output_exit_code(written, 0))
        }
        Command::Version => {
            let written = writeln!(stdout, "knowwise {}", knowwise_core::VERSION);
            Ok(output_exit_code(written, 0))
        }
        Command::Mcp => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|err| knowwise_core::Error::internal(err.to_string()))?;
            runtime
                .block_on(mcp::serve(index))
                .map_err(knowwise_core::Error::internal)?;
            Ok(0)
        }
        Command::Completions { shell } => {
            let mut cmd = Cli::command().bin_name("knowwise");
            cmd.build();
            let written = shell
                .try_generate(&cmd, stdout)
                .and_then(|()| stdout.flush());
            Ok(output_exit_code(written, 0))
        }
    }
}

/// A downstream reader may close normally. Preserve the command's own exit
/// status in that case. Other output failures use the documented I/O exit code.
fn output_exit_code(written: io::Result<()>, code: i32) -> i32 {
    match written {
        Ok(()) => code,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => code,
        Err(err) => {
            let _ = writeln!(io::stderr(), "could not write to stdout: {err}");
            knowwise_core::Error::from(err).code()
        }
    }
}

/// Keywords from the arguments. A lone `-` reads one query from stdin
/// (newlines are spaces). No keywords is an empty query: stdin is left
/// alone, so a shell `while read` loop is not consumed.
fn search_query(words: Vec<String>) -> knowwise_core::Result<String> {
    if !(words.len() == 1 && words[0] == "-") {
        return Ok(words.join(" "));
    }
    let raw = read_stdin("pipe the query on stdin")?;
    let query = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return Err(knowwise_core::Error::invalid("pipe the query on stdin"));
    }
    Ok(query)
}

/// One reference from the argument, or one reference per non-empty line
/// from stdin when the argument is absent or `-`.
fn cat_references(reference: Option<String>) -> knowwise_core::Result<Vec<String>> {
    if let Some(reference) = reference.filter(|reference| reference != "-") {
        return Ok(vec![reference]);
    }
    let raw = read_stdin("pass a hit id or path, or pipe one reference per line on stdin")?;
    let references: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if references.is_empty() {
        return Err(knowwise_core::Error::invalid(
            "pass a hit id or path, or pipe one reference per line on stdin",
        ));
    }
    Ok(references)
}

fn read_stdin(missing: &str) -> knowwise_core::Result<String> {
    if std::io::stdin().is_terminal() {
        return Err(knowwise_core::Error::invalid(missing));
    }
    let mut raw = String::new();
    match std::io::stdin().read_to_string(&mut raw) {
        Ok(_) => Ok(raw),
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
            Err(knowwise_core::Error::invalid("stdin is not valid UTF-8"))
        }
        Err(err) => Err(err.into()),
    }
}

fn open_for_search(
    root: Option<PathBuf>,
    index_dir: Option<PathBuf>,
) -> knowwise_core::Result<Index> {
    if let Some(dir) = index_dir {
        return Index::open(IndexLocation::Dir(dir));
    }
    let start =
        root.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    match Index::open(IndexLocation::Discover { start: start.clone() }) {
        Err(knowwise_core::Error::NoIndex { root, .. }) => Err(knowwise_core::Error::NoIndex {
            root,
            hint: format!(
                "no KnowWise index found for {} (looked for .knowwise/ in this directory and its parents, or --index-dir). Run: knowwise up [PATH]",
                start.display()
            ),
        }),
        other => other,
    }
}

fn desired_format(flag: Option<OutFormat>) -> OutFormat {
    if let Some(flag) = flag {
        return flag;
    }
    if std::env::var("KNOWWISE_FORMAT").ok().as_deref() == Some("json") {
        return OutFormat::Json;
    }
    if std::io::stdout().is_terminal() {
        OutFormat::Human
    } else {
        OutFormat::Json
    }
}

fn emit_error(err: &knowwise_core::Error, format: OutFormat) {
    if let knowwise_core::Error::NoIndex { hint, .. } = err {
        eprintln!("{hint}");
    }
    if matches!(format, OutFormat::Json | OutFormat::Jsonl) {
        let body = serde_json::json!({
            "schema": ERROR_SCHEMA,
            "error": err.name(),
            "message": err.to_string(),
            "hint": err.hint(),
        });
        let _ = writeln!(io::stdout(), "{body}");
    } else if !matches!(err, knowwise_core::Error::NoIndex { .. }) {
        eprintln!("{err}");
        if let Some(hint) = err.hint() {
            eprintln!("{hint}");
        }
    }
}

/// Ctrl-C or SIGTERM cancels the running operation, which stops at the next
/// file or batch and exits 130. A second signal exits 130 at once, without
/// waiting for a file that is still being extracted.
fn install_cancel() -> knowwise_core::CancellationToken {
    let token = knowwise_core::CancellationToken::new();
    let cloned = token.clone();
    let _ = ctrlc::set_handler(move || {
        if cloned.is_cancelled() {
            std::process::exit(130);
        }
        cloned.cancel();
    });
    token
}

fn init_tracing(cli: &Cli) {
    if cli.quiet {
        return;
    }
    let filter = if cli.verbose >= 2 {
        "debug"
    } else if cli.verbose == 1 {
        "info"
    } else {
        "warn"
    };
    let ansi = match cli.color {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal()
        }
    };
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .with_ansi(ansi);
    if cli.log_format == LogFormat::Json {
        let _ = builder.json().try_init();
    } else {
        let _ = builder.try_init();
    }
}
