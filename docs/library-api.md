# knowwise-core 0.4

This is the public API. The CLI and the MCP server use these entry points and nothing else. cargo-semver-checks compares it with `main`.

0.4 adds `UpdateOptions.page_overlap_tokens` (tokens kept from each side of a PDF page break and indexed as an extra chunk; `0` keeps every chunk inside one page). Option structs stay exhaustive, so that field is a breaking addition and the version moved from 0.3.

0.3 was a breaking release for embedders:

- Output types (`SearchResponse`, `Hit`, `UpdateReport`, `StatusReport`, `RefreshInfo`, `FreshnessReport`, `CatResult`, `FileOutcome`, `TypeCount`, `LineRange`, `FormatInfo`, `IgnoreLists`, `ProgressEvent`, `FormatsReport`, `FormatRow`, `IgnoreReport`) and the request enums (`IndexLocation`, `LockFailure`, `RefreshMode`, `SnippetMode`, `CatRef`, `LocatorSpec`) are `#[non_exhaustive]`, so fields and variants can be added in minor releases. Read their fields; do not build them with struct literals, and give `match` a wildcard arm.
- Option structs (`UpdateOptions`, `SearchRequest`, `IndexOptions`, `RefreshOptions`, `ExtractOptions`) stay exhaustive so `..Default::default()` keeps working. A new field in one of them is a minor-version bump.
- `LockFailure`, `FormatsReport`, `FormatRow`, `IgnoreReport` and every schema constant are re-exported.
- `CatRef::parse` reads `h_<hex>:<n>`, `path`, and `path#page=N` the way the CLI does.
- The index format is 3; older indexes are rebuilt by the next update.

```rust
let index = knowwise_core::Index::create(root, knowwise_core::IndexOptions::default())?;
let report = index.update(&knowwise_core::UpdateOptions::default())?;
let fresh = index.freshness()?;
let refresh = index.refresh(&knowwise_core::RefreshOptions::default())?;
let mut request = knowwise_core::SearchRequest::new("limitation of liability");
let response = index.search(&request)?;
let page = index.cat(&knowwise_core::CatRef::Path("notes.pdf".into()), 0)?;
let same = index.cat(&knowwise_core::CatRef::parse("notes.pdf#page=2")?, 0)?;
let document = knowwise_core::extract(path, &knowwise_core::ExtractOptions::default())?;
let confined = index.extract_file("notes/agreement.pdf")?; // refuses paths outside the root
let opts = index.saved_options(); // the options the index was last built with
let markdown = knowwise_core::to_markdown(&document);
let formats = knowwise_core::FormatRegistry::default();
let _ = formats.formats();
let _ = formats.default_ignores();
let _ = formats.report();
```

`Index::saved_options` returns `UpdateOptions` with the settings the last update used; pass it (with your own `rebuild`, threads, or deadline) to keep an index as `up` configured it. `Index::extract_file` is the confined form of `extract` for paths that come from an untrusted caller.

`Index::open` takes an `IndexLocation` (a directory, or a start path to discover). `Index` is `Send + Sync`. Methods are synchronous. There is no tokio in this crate and no process-global rayon pool; extraction uses a pool built for that call.

`Error` is `#[non_exhaustive]` and has `code()`, `name()`, and `hint()`. `Error::invalid` and `Error::internal` are public. A bad file is a `FileOutcome` on the report, not an `Err`. Library code does not exit the process.

`CancellationToken` is an `Arc<AtomicBool>`. The progress callback is `Arc<dyn Fn(ProgressEvent) + Send + Sync>`.

The JSON types are serde types. `SearchResponse`, `UpdateReport`, `StatusReport`, `CatResult`, `Document` and the error body have schemas in `schemas/` (`search`, `up`, `status`, `cat`, `document`, `error`), and the CLI tests validate every command's output, and the MCP results, against them. `formats --json` has no schema yet.

Features, all on by default: `pdf`, `office`, `html`, `iwork`, `serde`. Turning `serde` off does not compile. `unstable-extractors` declares an `Extractor` trait and is outside semver. `fuzzing` exposes `fuzz_input`.

`examples/embed.rs` is the small embedding sample and is built in CI.

```bash
cargo run -p knowwise-core --example embed -- ./notes "liability cap"
```
