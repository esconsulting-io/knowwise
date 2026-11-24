//! stdio MCP server. Tools call the public library API and nothing else.

use std::path::PathBuf;
use std::sync::Arc;

use knowwise_core::{
    CatRef, Index, IndexOptions, LocatorSpec, RefreshMode, SearchRequest, SnippetMode,
};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::{Deserialize, Serialize};

pub struct KnowWiseServer {
    index: Arc<Index>,
}

impl KnowWiseServer {
    pub fn new(index: Index) -> Self {
        Self {
            index: Arc::new(index),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct SearchParams {
    /// Keywords only. Do not send boolean operators, quotes, phrases, or wildcards.
    query: String,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    10
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CatParams {
    /// Hit id (`h_<hex>:<n>`) or a path (`notes.pdf#page=2`).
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

#[derive(Debug, Serialize, JsonSchema)]
struct ToolError {
    error: String,
    message: String,
}

#[tool_router]
impl KnowWiseServer {
    #[tool(
        name = "search",
        description = "Keyword search over the indexed folder. Pass plain keywords. This tool does not accept boolean operators, quoted phrases, or wildcards. It returns the same JSON as `knowwise search --format json`."
    )]
    async fn search(
        &self,
        Parameters(params): Parameters<SearchParams>,
    ) -> Result<Json<serde_json::Value>, ErrorData> {
        let index = Arc::clone(&self.index);
        let value = spawn_json(move || {
            let mut request = SearchRequest::new(params.query);
            request.limit = params.limit.min(1000);
            request.refresh = RefreshMode::Auto {
                timeout: std::time::Duration::from_secs(10),
            };
            request.snippet = SnippetMode::Chars(240);
            index
                .search(&request)
                .map(|response| serde_json::to_value(response).unwrap_or(serde_json::Value::Null))
        })
        .await?;
        Ok(Json(value))
    }

    #[tool(
        name = "cat",
        description = "Show the indexed text for a hit id or a path with a locator such as file.pdf#page=2, file.docx#paragraph=3, file.md#line=10, or deck.pptx#slide=1."
    )]
    async fn cat(
        &self,
        Parameters(params): Parameters<CatParams>,
    ) -> Result<Json<serde_json::Value>, ErrorData> {
        let index = Arc::clone(&self.index);
        let value = spawn_json(move || {
            let reference =
                parse_cat_ref(&params.reference).map_err(knowwise_core::Error::invalid)?;
            index
                .cat(&reference, params.context)
                .map(|result| serde_json::to_value(result).unwrap_or(serde_json::Value::Null))
        })
        .await?;
        Ok(Json(value))
    }

    #[tool(
        name = "extract",
        description = "Extract one file inside the indexed folder to the KnowWise document model. The path is relative to the folder root. Files outside the folder, secret files, and ignored directories are refused."
    )]
    async fn extract(
        &self,
        Parameters(params): Parameters<ExtractParams>,
    ) -> Result<Json<serde_json::Value>, ErrorData> {
        let index = Arc::clone(&self.index);
        let path = params.path;
        let value = spawn_json(move || {
            index
                .extract_file(&path)
                .map(|doc| serde_json::to_value(doc).unwrap_or(serde_json::Value::Null))
        })
        .await?;
        Ok(Json(value))
    }

    #[tool(
        name = "status",
        description = "Report index size, document counts, and whether the tree has changed since the last update."
    )]
    async fn status(&self) -> Result<Json<serde_json::Value>, ErrorData> {
        let index = Arc::clone(&self.index);
        let value = spawn_json(move || {
            index
                .status()
                .map(|report| serde_json::to_value(report).unwrap_or(serde_json::Value::Null))
        })
        .await?;
        Ok(Json(value))
    }

    #[tool(
        name = "index",
        description = "Incrementally update the index for the opened folder (`knowwise up`)."
    )]
    async fn index(
        &self,
        Parameters(params): Parameters<IndexParams>,
    ) -> Result<Json<serde_json::Value>, ErrorData> {
        let index = Arc::clone(&self.index);
        let value = spawn_json(move || {
            // Keep the settings the index was built with (`up --include`,
            // `--types`, walk flags). The defaults would rebuild it.
            let mut opts = index.saved_options();
            opts.rebuild = params.rebuild;
            index
                .update(&opts)
                .map(|report| serde_json::to_value(report).unwrap_or(serde_json::Value::Null))
        })
        .await?;
        Ok(Json(value))
    }
}

#[tool_handler(
    name = "KnowWise",
    version = "0.2.0",
    instructions = "Keyword search over a local folder. Queries are keywords only: no boolean operators, quotes, or wildcards."
)]
impl ServerHandler for KnowWiseServer {}

async fn spawn_json(
    work: impl FnOnce() -> knowwise_core::Result<serde_json::Value> + Send + 'static,
) -> Result<serde_json::Value, ErrorData> {
    let joined = tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| ErrorData::internal_error(err.to_string(), None))?;
    match joined {
        Ok(value) => Ok(value),
        Err(err) => Err(ErrorData::internal_error(
            serde_json::to_string(&ToolError {
                error: err.name().to_string(),
                message: err.to_string(),
            })
            .unwrap_or_else(|_| err.to_string()),
            None,
        )),
    }
}

pub fn create_index(root: PathBuf, index_dir: Option<PathBuf>) -> knowwise_core::Result<Index> {
    let mut options = IndexOptions::default();
    if let Some(dir) = index_dir {
        options = options.index_dir(dir);
    }
    Index::create(root, options)
}

fn parse_cat_ref(reference: &str) -> Result<CatRef, String> {
    if let Some(rest) = reference.strip_prefix("h_") {
        if rest.contains(':') {
            return Ok(CatRef::HitId(reference.to_string()));
        }
    }
    if let Some((path, spec)) = reference.split_once('#') {
        let spec = parse_spec(spec)?;
        return Ok(CatRef::Located {
            path: path.to_string(),
            spec,
        });
    }
    Ok(CatRef::Path(reference.to_string()))
}

fn parse_spec(spec: &str) -> Result<LocatorSpec, String> {
    let (kind, value) = spec
        .split_once('=')
        .ok_or_else(|| format!("locator must look like page=1, got {spec}"))?;
    let n: u32 = value
        .parse()
        .map_err(|_| format!("locator value is not a number: {spec}"))?;
    Ok(match kind {
        "page" => LocatorSpec::Page(n),
        "paragraph" => LocatorSpec::Paragraph(n),
        "line" => LocatorSpec::Line(n),
        "slide" => LocatorSpec::Slide(n),
        other => return Err(format!("unknown locator `{other}`")),
    })
}

pub async fn serve(index: Index) -> Result<(), String> {
    use rmcp::transport::io::stdio_pipes;
    use rmcp::ServiceExt;
    let server = KnowWiseServer::new(index);
    let running = server
        .serve(stdio_pipes())
        .await
        .map_err(|err| err.to_string())?;
    running.waiting().await.map_err(|err| err.to_string())?;
    Ok(())
}
