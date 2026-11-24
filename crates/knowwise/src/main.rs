//! KnowWise command line. Every command calls `knowwise_core` and nothing private.

mod mcp;

use clap::{ArgAction, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use knowwise_core::{
    parse_duration, parse_include, parse_types, CatRef, ExtractOptions, FormatRegistry, Index,
    IndexLocation, LocatorSpec, RefreshMode, SearchRequest, SnippetMode, UpdateOptions,
    ERROR_SCHEMA,
};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "knowwise", version, about = "Index a folder and search it")]
struct Cli {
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
    #[arg(long, global = true, env = "KNOWWISE_LOG", default_value = "text")]
    log_format: String,
    #[arg(long, global = true, default_value = "auto")]
    color: String,
    #[arg(long, global = true, env = "KNOWWISE_THREADS")]
    threads: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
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
    },
    /// Keyword search. Punctuation is ignored. There is no query syntax.
    Search {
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
    },
    /// Print indexed text for a hit id or `path#page=N`.
    Cat {
        reference: String,
        #[arg(long, default_value_t = 0)]
        context: u32,
    },
    /// Extract one file.
    Extract {
        path: PathBuf,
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
        Err(err) => {
            let _ = err.print();
            return ExitCode::from(2);
        }
    };
    init_tracing(&cli);
    let code = match run(cli) {
        Ok(code) => code,
        Err(err) => {
            let format = desired_format(None);
            emit_error(&err, format);
            err.code()
        }
    };
    ExitCode::from(code.clamp(0, 255) as u8)
}

#[allow(clippy::field_reassign_with_default)]
fn run(cli: Cli) -> knowwise_core::Result<i32> {
    let format = desired_format(cli.format);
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
            emit(&report, format);
            if strict && report.files_failed > 0 {
                Ok(6)
            } else {
                Ok(0)
            }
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
        } => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            if limit > 1000 {
                return Err(knowwise_core::Error::invalid("--limit cannot exceed 1000"));
            }
            let mut request = SearchRequest::new(query.join(" "));
            request.limit = limit;
            request.offset = offset;
            request.path_globs = path;
            request.dedupe_docs = dedupe_docs;
            request.explain = explain;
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
            let response = index.search(&request)?;
            emit(&response, format);
            if response.hits.is_empty() {
                Ok(1)
            } else {
                Ok(0)
            }
        }
        Command::Cat { reference, context } => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let cat_ref = parse_reference(&reference)?;
            let result = index.cat(&cat_ref, context)?;
            match format {
                OutFormat::Json | OutFormat::Jsonl => emit(&result, format),
                _ => println!("{}", result.markdown),
            }
            Ok(0)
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
            match format {
                OutFormat::Text => {
                    for block in &document.blocks {
                        println!("{}", block.text);
                    }
                }
                OutFormat::Json | OutFormat::Jsonl => emit(&document, format),
                _ => print!("{}", knowwise_core::to_markdown(&document)),
            }
            Ok(0)
        }
        Command::Status => {
            let index = open_for_search(cli.root.clone(), cli.index_dir.clone())?;
            let report = index.status()?;
            emit(&report, format);
            Ok(0)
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
            emit(&report, format);
            Ok(0)
        }
        Command::Version => {
            println!("knowwise {}", knowwise_core::VERSION);
            Ok(0)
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
            let mut cmd = Cli::command();
            clap_complete::generate(shell, &mut cmd, "knowwise", &mut std::io::stdout());
            Ok(0)
        }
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

fn emit<T: serde::Serialize>(value: &T, format: OutFormat) {
    match format {
        OutFormat::Json => {
            println!(
                "{}",
                serde_json::to_string(value).unwrap_or_else(|_| "{}".into())
            );
        }
        OutFormat::Jsonl => {
            println!(
                "{}",
                serde_json::to_string(value).unwrap_or_else(|_| "{}".into())
            );
        }
        OutFormat::Human | OutFormat::Md | OutFormat::Text => {
            if let Ok(json) = serde_json::to_value(value) {
                print_human(&json);
            }
        }
    }
}

fn print_human(json: &serde_json::Value) {
    if let Some(hits) = json.get("hits").and_then(|v| v.as_array()) {
        if hits.is_empty() {
            eprintln!("no hits");
            return;
        }
        for hit in hits {
            let path = hit.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let score = hit.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let snippet = hit.get("snippet").and_then(|v| v.as_str()).unwrap_or("");
            println!("{score:.3}\t{path}");
            println!("  {snippet}");
        }
        return;
    }
    println!("{}", serde_json::to_string_pretty(json).unwrap_or_default());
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
        println!("{body}");
    } else if !matches!(err, knowwise_core::Error::NoIndex { .. }) {
        eprintln!("{err}");
        if let Some(hint) = err.hint() {
            eprintln!("{hint}");
        }
    }
}

fn parse_reference(reference: &str) -> knowwise_core::Result<CatRef> {
    if reference.starts_with("h_") && reference.contains(':') {
        return Ok(CatRef::HitId(reference.to_string()));
    }
    if let Some((path, spec)) = reference.split_once('#') {
        let (kind, value) = spec.split_once('=').ok_or_else(|| {
            knowwise_core::Error::invalid(format!("locator must look like page=1, got {spec}"))
        })?;
        let n: u32 = value.parse().map_err(|_| {
            knowwise_core::Error::invalid(format!("locator value is not a number: {spec}"))
        })?;
        let spec = match kind {
            "page" => LocatorSpec::Page(n),
            "paragraph" => LocatorSpec::Paragraph(n),
            "line" => LocatorSpec::Line(n),
            "slide" => LocatorSpec::Slide(n),
            other => {
                return Err(knowwise_core::Error::invalid(format!(
                    "unknown locator `{other}`"
                )))
            }
        };
        return Ok(CatRef::Located {
            path: path.to_string(),
            spec,
        });
    }
    Ok(CatRef::Path(reference.to_string()))
}

fn install_cancel() -> knowwise_core::CancellationToken {
    let token = knowwise_core::CancellationToken::new();
    let cloned = token.clone();
    let _ = ctrlc::set_handler(move || cloned.cancel());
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
    let no_color = cli.color == "never" || std::env::var_os("NO_COLOR").is_some();
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .with_ansi(!no_color && std::io::stderr().is_terminal());
    if cli.log_format == "json" {
        let _ = builder.json().try_init();
    } else {
        let _ = builder.try_init();
    }
}
