# knowwise-core 0.2

This is the public API. The CLI and the MCP server use these entry points and nothing else. The 0.2.0 signatures are the semver baseline; `main` did not have the crate yet, so cargo-semver-checks starts from this commit.

```rust
let index = knowwise_core::Index::create(root, knowwise_core::IndexOptions::default())?;
let report = index.update(&knowwise_core::UpdateOptions::default())?;
let fresh = index.freshness()?;
let refresh = index.refresh(&knowwise_core::RefreshOptions::default())?;
let mut request = knowwise_core::SearchRequest::new("limitation of liability");
let response = index.search(&request)?;
let page = index.cat(&knowwise_core::CatRef::Path("notes.pdf".into()), 0)?;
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

The JSON types (`SearchResponse`, `UpdateReport`, `StatusReport`, `CatResult`, `Document`, and the rest) are serde types and match the schemas in `schemas/`.

Features, all on by default: `pdf`, `office`, `html`, `iwork`, `serde`. Turning `serde` off does not compile in 0.2. `unstable-extractors` declares an `Extractor` trait and is outside semver. `fuzzing` exposes `fuzz_input`.

`examples/embed.rs` is the small embedding sample and is built in CI.

```bash
cargo run -p knowwise-core --example embed -- ./notes "liability cap"
```
