//! stdio MCP server. Tools call the public library API and nothing else.
//!
//! A failed tool call (bad locator, unknown path, a refused `extract`) comes
//! back as a tool result with `isError: true` and a `knowwise.error/v1` body,
//! so the model can read it and recover. JSON-RPC errors are reserved for the
//! server itself failing. Each call follows the client's cancellation and the
//! server's shutdown through a [`knowwise_core::CancellationToken`].

use std::path::PathBuf;
use std::sync::Arc;

use knowwise_core::{
    parse_types, CancellationToken, CatRef, Index, IndexOptions, RefreshMode, SearchRequest,
    SnippetMode, ERROR_SCHEMA,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::service::RequestContext;
use rmcp::{tool, tool_handler, tool_router, ErrorData, RoleServer, ServerHandler};
use serde::Deserialize;

pub struct KnowWiseServer {
    index: Arc<Index>,
    /// Cancelled when the transport closes, so in-flight work stops instead of
    /// keeping the process alive.
    shutdown: tokio_util::sync::CancellationToken,
}

impl KnowWiseServer {
    pub fn new(index: Index, shutdown: tokio_util::sync::CancellationToken) -> Self {
        Self {
            index: Arc::new(index),
            shutdown,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct SearchParams {
    /// Keywords only. Do not send boolean operators, quotes, phrases, or wildcards.
    query: String,
    /// Hits to return, 1 to 1000.
    #[serde(default = "default_limit")]
    limit: usize,
    /// Hits to skip, for paging.
    #[serde(default)]
    offset: usize,
    /// Only these document types, such as `pdf`, `docx`, `markdown`.
    #[serde(default)]
    types: Vec<String>,
    /// Only paths matching these globs, such as `contracts/*.pdf`.
    #[serde(default)]
    paths: Vec<String>,
    /// Only this language, such as `python` or `rust`.
    #[serde(default)]
    lang: Option<String>,
    /// `definition` keeps symbol chunks. Omit for every chunk.
    #[serde(default)]
    kind: Option<String>,
    /// Snippet window in source lines.
    #[serde(default)]
    context_lines: Option<u32>,
}

fn default_limit() -> usize {
    10
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CatParams {
    /// Hit id (`h_<hex>:<n>`), `path#page=N`, or `path::Class.method`.
    reference: String,
    #[serde(default)]
    context: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ExtractParams {
    /// A file inside the indexed folder, relative to its root (a hit's `path`
    /// works as is). Paths outside the folder and secret files are refused.
    path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct IndexParams {
    #[serde(default)]
    rebuild: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FindSymbolParams {
    /// Definition name, whole (`getPrimAtPath`) or partial (`formfield`).
    name: String,
    /// Symbol kind, such as `function`, `class`, or `method`.
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct OutlineParams {
    /// File path relative to the indexed folder.
    path: String,
}

#[tool_router]
impl KnowWiseServer {
    #[tool(
        name = "search",
        description = "Ranked keyword search over the indexed folder. Identifiers can be given whole (getPrimAtPath) or in parts (get prim at path). This tool does not accept boolean operators, quoted phrases, wildcards, or regular expressions. For a literal or regex search, run rg -n \"pattern\" --glob '!vendor/**'. It returns the same JSON as `knowwise search --format json`."
    )]
    async fn search(
        &self,
        Parameters(params): Parameters<SearchParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |cancel| {
            if params.limit == 0 || params.limit > 1000 {
                return Err(knowwise_core::Error::invalid(
                    "limit must be between 1 and 1000",
                ));
            }
            let mut request = SearchRequest::new(params.query);
            request.limit = params.limit;
            request.offset = params.offset;
            request.path_globs = params.paths;
            for spec in &params.types {
                request.types.extend(parse_types(spec)?);
            }
            request.refresh = RefreshMode::Auto {
                timeout: std::time::Duration::from_secs(10),
            };
            request.snippet = SnippetMode::Chars(240);
            request.lang = params.lang;
            request.kind = params.kind;
            request.context_lines = params.context_lines;
            request.cancel = cancel;
            to_value(index.search(&request)?)
        })
        .await
    }

    #[tool(
        name = "cat",
        description = "Show the indexed text for a hit id, a path with a locator such as file.pdf#page=2, file.docx#paragraph=3, file.md#line=10, or deck.pptx#slide=1, or a symbol such as app.py::Query.add_q."
    )]
    async fn cat(
        &self,
        Parameters(params): Parameters<CatParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |_| {
            let reference = CatRef::parse(&params.reference)?;
            to_value(index.cat(&reference, params.context)?)
        })
        .await
    }

    #[tool(
        name = "extract",
        description = "Extract one file inside the indexed folder to the KnowWise document model. The path is relative to the folder root. Files outside the folder, secret files, and ignored directories are refused."
    )]
    async fn extract(
        &self,
        Parameters(params): Parameters<ExtractParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |_| to_value(index.extract_file(&params.path)?))
            .await
    }

    #[tool(
        name = "status",
        description = "Report index size, document counts, and whether the tree has changed since the last update."
    )]
    async fn status(&self, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |_| to_value(index.status()?)).await
    }

    #[tool(
        name = "index",
        description = "Incrementally update the index for the opened folder (`knowwise up`), keeping the settings it was built with."
    )]
    async fn index(
        &self,
        Parameters(params): Parameters<IndexParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |cancel| {
            // Keep the settings the index was built with (`up --include`,
            // `--types`, walk flags). The defaults would rebuild it.
            let mut opts = index.saved_options();
            opts.rebuild = params.rebuild;
            opts.cancel = cancel;
            to_value(index.update(&opts)?)
        })
        .await
    }

    #[tool(
        name = "find_symbol",
        description = "Find a definition by name or partial name. Returns the file, symbol, kind, signature, and line range. Identifiers can be whole or in parts. This is not a literal or regex search; for that, run rg -n \"pattern\" --glob '!vendor/**'."
    )]
    async fn find_symbol(
        &self,
        Parameters(params): Parameters<FindSymbolParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |_| {
            to_value(index.find_symbol(
                &params.name,
                params.kind.as_deref(),
                params.lang.as_deref(),
                &params.paths,
            )?)
        })
        .await
    }

    #[tool(
        name = "outline",
        description = "List the symbols in one file with line ranges. The list comes from a best-effort line scanner (symbol_source is scanner), not a parser. For a literal or regex search, run rg."
    )]
    async fn outline(
        &self,
        Parameters(params): Parameters<OutlineParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let index = Arc::clone(&self.index);
        self.run(ctx, move |_| to_value(index.outline(&params.path)?))
            .await
    }
}

#[tool_handler(
    name = "KnowWise",
    instructions = "Ranked keyword search over a local folder. Identifiers can be whole or in parts. Queries have no boolean operators, quotes, or wildcards. For a literal or regex search, run rg -n \"pattern\" --glob '!vendor/**'."
)]
impl ServerHandler for KnowWiseServer {}

impl KnowWiseServer {
    /// Run blocking library work off the async runtime. The work gets a
    /// cancellation token that trips when the client cancels this request or
    /// the server shuts down. Library errors become `isError` tool results.
    async fn run(
        &self,
        ctx: RequestContext<RoleServer>,
        work: impl FnOnce(CancellationToken) -> knowwise_core::Result<serde_json::Value>
            + Send
            + 'static,
    ) -> Result<CallToolResult, ErrorData> {
        let cancel = CancellationToken::new();
        let watcher = {
            let cancel = cancel.clone();
            let request = ctx.ct.clone();
            let shutdown = self.shutdown.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = request.cancelled() => {}
                    _ = shutdown.cancelled() => {}
                }
                cancel.cancel();
            })
        };
        let joined = tokio::task::spawn_blocking(move || work(cancel)).await;
        watcher.abort();
        match joined {
            Ok(Ok(value)) => Ok(CallToolResult::structured(value)),
            Ok(Err(err)) => Ok(CallToolResult::structured_error(error_body(&err))),
            Err(err) => Err(ErrorData::internal_error(err.to_string(), None)),
        }
    }
}

fn to_value<T: serde::Serialize>(value: T) -> knowwise_core::Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|err| knowwise_core::Error::internal(err.to_string()))
}

/// The same `knowwise.error/v1` body the CLI prints.
fn error_body(err: &knowwise_core::Error) -> serde_json::Value {
    serde_json::json!({
        "schema": ERROR_SCHEMA,
        "error": err.name(),
        "message": err.to_string(),
        "hint": err.hint(),
    })
}

pub fn create_index(root: PathBuf, index_dir: Option<PathBuf>) -> knowwise_core::Result<Index> {
    let mut options = IndexOptions::default();
    if let Some(dir) = index_dir {
        options = options.index_dir(dir);
    }
    Index::create(root, options)
}

pub async fn serve(index: Index) -> Result<(), String> {
    use rmcp::transport::io::stdio_pipes;
    use rmcp::ServiceExt;
    let shutdown = tokio_util::sync::CancellationToken::new();
    let server = KnowWiseServer::new(index, shutdown.clone());
    let running = server
        .serve(stdio_pipes())
        .await
        .map_err(|err| err.to_string())?;
    let result = running.waiting().await.map_err(|err| err.to_string());
    // The client is gone: stop any update or refresh still running.
    shutdown.cancel();
    result.map(|_| ())
}
