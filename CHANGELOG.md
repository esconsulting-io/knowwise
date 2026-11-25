# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows [Semantic Versioning](https://semver.org/). While the version is 0.x, a minor release can break the `knowwise-core` API; such changes are listed here.

## [Unreleased]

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

[Unreleased]: https://github.com/esconsulting-io/knowwise/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/esconsulting-io/knowwise/releases/tag/v0.3.0
