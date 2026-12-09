# knowwise-core library API

This is the public API. The CLI and the MCP server use these entry points and nothing else. cargo-semver-checks compares it with `main`.

Output types and request enums are `#[non_exhaustive]`, so fields and variants can be added in minor releases. Read their fields; do not build them with struct literals, and give `match` a wildcard arm. Option structs (`UpdateOptions`, `SearchRequest`, `IndexOptions`, `RefreshOptions`, `ExtractOptions`) stay exhaustive so `..Default::default()` keeps working; a new field in one of them is a minor-version bump. While the version is 0.x, that bump is the minor number: 0.3.0 to 0.4.0. `cargo semver-checks` compares this crate with `origin/main` and allows the 0.4.0 breaks because of that bump. See [CHANGELOG.md](../CHANGELOG.md) for what changed between releases.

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
let found = index.find_symbol("Query.add_q", None, Some("python"), &[])?;
let outline = index.outline("src/lib.rs")?;
let route = index.explain_route("src/lib.rs")?;
let formats = knowwise_core::FormatRegistry::default();
let _ = formats.formats();
let _ = formats.default_ignores();
let _ = formats.report();
```

`Index::saved_options` returns `UpdateOptions` with the settings the last update used; pass it (with your own `rebuild`, threads, or deadline) to keep an index as `up` configured it. `Index::extract_file` is the confined form of `extract` for paths that come from an untrusted caller. `Index::find_symbol` searches definition names. `Index::outline` runs the symbol scanner on one file. `Index::explain_route` reports prose versus code and why. `SearchRequest` adds `lang`, `kind`, `context_lines`, and `demote_tests`. `CatRef` accepts `path::Symbol`. Code-search behavior is specified in [code-search.md](code-search.md). An index from format 3 or earlier returns `Error::IncompatibleIndex` until `update` is called with `rebuild: true`.

`Index::open` takes an `IndexLocation` (a directory, or a start path to discover). `Index` is `Send + Sync`. Methods are synchronous. There is no tokio in this crate and no process-global rayon pool; extraction uses a pool built for that call.

`Error` is `#[non_exhaustive]` and has `code()`, `name()`, and `hint()`. `Error::invalid` and `Error::internal` are public. A bad file is a `FileOutcome` on the report, not an `Err`. Library code does not exit the process.

`CancellationToken` is an `Arc<AtomicBool>`. The progress callback is `Arc<dyn Fn(ProgressEvent) + Send + Sync>`.

The JSON types are serde types. `SearchResponse`, `UpdateReport`, `StatusReport`, `CatResult`, `Document` and the error body have schemas in `schemas/` (`search`, `up`, `status`, `cat`, `document`, `error`), and the CLI tests validate every command's output, and the MCP results, against them. `formats --json` has no schema yet.

Features, all on by default: `pdf`, `office`, `html`, `iwork`, `serde`. Turning `serde` off does not compile. `unstable-extractors` declares an `Extractor` trait and is outside semver. `fuzzing` exposes `fuzz_input`.

`examples/embed.rs` is the small embedding sample and is built in CI.

```bash
cargo run -p knowwise-core --example embed -- ./notes "liability cap"
```
