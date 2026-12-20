# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows [Semantic Versioning](https://semver.org/). While the version is 0.x, a minor release can break the `knowwise-core` API; such changes are listed here.

## [Unreleased]

### Fixed

- Keep short code definitions as separate symbol hits so `find` and `cat path::symbol` retain every function and method identity. A changed scanner fingerprint marks older layouts for the existing current-format rebuild policy, retaining saved indexing options.

## [0.4.0]

KnowWise 0.4.0. The index format is 4. An index from 0.3.0 or earlier is not rebuilt automatically. See [docs/migration-0.4.md](docs/migration-0.4.md).

On SWE-bench Lite localization (274 instances) file Acc@5 is 64.60 and function Acc@10 is 39.78. The original target of 72 was missed. That 64.60 result was accepted on 2026-12-09. See [docs/benchmark.md](docs/benchmark.md) and [docs/decisions.md](docs/decisions.md).

### Added

- Code analyzer `code-v1`: whole identifiers and their parts, no stemming, so `AddTranslateOp` and `get prim at path` match.
- Content routing. Text versus binary is decided from bytes. A short prose allowlist keeps the English stemmer. Logs, JSON, YAML, CSV, TSV, and TOML are code-class and are also stored in the stemmed field.
- Line-based symbol scanner (no tree-sitter). Chunks follow definitions. Hits can carry `symbol`, `kind`, `language`, `signature`, and a line range.
- `knowwise find` and MCP `find_symbol`. `knowwise outline` and MCP `outline`. `knowwise route`. `cat` accepts `path::Class.method`. `search` accepts `--lang` and `--kind`.
- `path_v2`, so a query for the file stem matches `query_utils.py`.
- Default skips for `vendor/`, `dist/`, `build/`, minified files, source maps, lockfiles, and generated headers (`--include-generated` puts them back). Test paths are demoted, not dropped (`--no-demote-tests`).
- Long queries keep identifier-shaped terms and cap the rest.
- Benchmark harness under `bench/codesearch/` for SWE-bench Lite localization.

### Changed

- **Breaking:** index format 4. `knowwise up` on an older index exits 4 with `index at <path> was built by an older KnowWise (format N). Run: knowwise up --rebuild [<path>]`. `--rebuild` deletes the old index and builds a new one. A fingerprint change inside format 4 still rebuilds automatically.
- CSV and TSV stay types `csv` and `tsv` and are indexed with `code-v1` plus the stemmed field.
- MCP and README tell agents to use ripgrep for a literal string or a regex. KnowWise does not grow an exact or regex mode.
- Extension checks in the sniffer are case-insensitive.
- Minimum Rust version remains 1.89.

### Fixed

- Apply the symbol-kind filter before the result limit in `knowwise find` and MCP `find_symbol`, so other kinds cannot crowd matching definitions out of the results.
- Return the requested method's chunk for `cat path::Class.method` when its line also falls inside an enclosing class chunk.

- `serde_json` 1.0.157 (RUSTSEC-2026-0659). KnowWise does not deserialize JSON maps with boolean keys; the bump clears `cargo deny`.
- Decode source files for `outline` with the same encoding detection used by indexing, including UTF-16 byte-order marks.
- Accept filenames such as `meeting #1.md` in `cat`, including references ending in an explicit line locator.
- Include the enclosing symbol in structured `find` and MCP `find_symbol` results for nested definitions.
- Exit cleanly when a CLI pipeline closes stdout before all output is written.

## [0.3.0]

First public release.

### Added

- `knowwise` CLI: `up`, `search`, `cat`, `status`, `extract`, `formats`, `clean`, and `completions`, with versioned JSON output when stdout is not a terminal.
- `knowwise mcp`: a Model Context Protocol server over stdio with `search`, `cat`, `extract`, `status`, and `index` tools.
- `knowwise-core`: the embeddable, synchronous library that the CLI and the MCP server are built on.
- Extraction with locators for PDF (text layer), DOCX, PPTX, Markdown, HTML, plain text, CSV, and TSV.
- Incremental, crash-safe updates and a bounded freshness refresh before each search.
- JSON Schemas for every machine-readable output in `schemas/`.
- Release binaries for Linux (static, x86_64 and aarch64) and macOS (signed, x86_64 and aarch64).

### API stability notes

- Output types (`SearchResponse`, `Hit`, `UpdateReport`, `StatusReport`, `RefreshInfo`, `FreshnessReport`, `CatResult`, `FileOutcome`, `TypeCount`, `LineRange`, `FormatInfo`, `IgnoreLists`, `ProgressEvent`, `FormatsReport`, `FormatRow`, `IgnoreReport`) and the request enums (`IndexLocation`, `LockFailure`, `RefreshMode`, `SnippetMode`, `CatRef`, `LocatorSpec`) are `#[non_exhaustive]`.
- Option structs (`UpdateOptions`, `SearchRequest`, `IndexOptions`, `RefreshOptions`, `ExtractOptions`) are exhaustive so `..Default::default()` works. A new field in one of them is a minor-version bump.
- The on-disk index format is 3. Indexes from pre-release builds are rebuilt by the next `knowwise up`.

[Unreleased]: https://github.com/esconsulting-io/knowwise/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/esconsulting-io/knowwise/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/esconsulting-io/knowwise/releases/tag/v0.3.0
