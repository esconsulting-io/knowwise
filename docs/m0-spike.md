# M0 spike

Checked against the crates on disk and the public registries while M1 and M2 were built. Items that changed the design are listed as deviations at the end.

## pdf_oxide

`pdf_oxide` 0.3.78 is MIT OR Apache-2.0. Text positions come from `extract_spans_with_reading_order` and `TextSpan.bbox`. `classify_page` distinguishes a text layer from a scanned page without the OCR features. Encrypted files surface as `is_encrypted && !is_authenticated` or `Error::EncryptedPdf`.

The default feature set is the one KnowWise enables (`icc` via `qcms`, `legacy-crypto` via `md-5`). These features stay off: `ocr`, `gpu`, `icc-lcms2`, `fips`, `table-ml`, `tsa-client`, `rendering`. The crates `ort`, `lcms2`, `aws-lc-rs`, `pdfium-render`, and `ureq` are not dependencies of KnowWise. `qcms` is MIT.

Empirically, `bbox.y` is PDF user space: a larger y is higher on the page. Lines are sorted top to bottom. Columns are split when a span starts more than 36pt to the right of the previous column.

## HTML positions

`html5ever` 0.40 reports a line number on each token and does not report a byte offset. `html5gum` 0.9 `DefaultEmitter::new_with_span` reports a byte span. KnowWise uses html5gum. Line numbers are derived from those spans. Byte offsets are recorded only when the file is UTF-8 without a BOM. Visible text drops `script`, `style`, `template`, `noscript`, comments, and nodes hidden by attribute or inline style.

## rmcp

`rmcp` 3.11 with features `server`, `macros`, and `transport-io`. No default features, so no HTTP client. The stdio transport is newline-delimited JSON-RPC. The initialize handshake in the tests uses protocol `2025-11-25`, which is the latest version that still has `initialize`. The crate's latest protocol version does not.

The server is `KnowWise`. Tool descriptions say the search is keyword-only. The Linux test reads `/proc/<pid>/net/tcp` and fails if any socket is in state `0A` (listen).

## Names

`knowwise` and `knowwise-core` were free on crates.io (HTTP 404) and free on npm. There is no Homebrew formula named `knowwise`. The GitHub login `knowwise` already exists, and so do unrelated repositories. This project lives at `esconsulting-io/knowwise`. Nothing was published.

## Locks, compression, iWork

`std::fs::File::lock` / `try_lock` / `unlock` stabilized in Rust 1.89. The workspace `rust-version` is 1.89. The `fs4` crate is not used. A lock error is treated as contention when its display text contains "would block".

Stored document blobs use `lz4_flex` (pure Rust). The requirements allow that in place of libzstd. Tantivy 0.27 still links `zstd-sys` for its own sstables. The text store does not.

For a later Pages/Keynote extractor, the `iwork` crate 0.4 (MIT, `Document::open` and `text_storages`) is the one to use. `litchi` 0.0.1 is not. M1/M2 only detect an iWork package (`Index/*.iwa`, `Index.zip`, or `index.apxl`) and report it as unsupported. A `.key` that sniffs as Keynote is not treated as a secret.

## Filesystem notify

There is no `notify` watcher. Freshness is a stat pass: size and mtime, then BLAKE3 when those differ. The requirements mark a watcher as optional.

## Deviations

- HTML parsing is html5gum, because html5ever has no byte offsets.
- Stored blobs are lz4_flex. Tantivy's own index still contains zstd.
- The progress callback is `Arc<dyn Fn(ProgressEvent) + Send + Sync>`. An `FnMut` cannot live in that `Arc`.
- The `serde` feature cannot be turned off in 0.2. The on-disk manifest and the public JSON types are the same structs, and disabling it is a compile error.
- Discovery walks with `ignore` sequentially. A parallel visitor could not share the path filters cleanly, and the corpus is small enough that the walk is not the cost.
- `Page` and `Key` locator variants exist so the JSON enum can grow. No extractor produces them.
- Office XML uses `zip` 9.8 (the 2.6 line is GHSA-m665-v7pm-7grj, patched in 9.0.5) and `quick-xml` 0.42 (0.37 is RUSTSEC-2026-0194 and RUSTSEC-2026-0195). `ZipFile::name` returns a `Result` in zip 9. Default zip features stay off; only `deflate` is enabled.
- A per-file timeout is a `recv_timeout` on a detached thread. Dropping the handle does not kill `pdf_oxide`.
- Search collects at most 10,000 candidates, then sorts by score, path, and chunk. `total_hits` is the filtered count before pagination.
- The CLI, the MCP server, and the library landed together. M2 was not a later extraction of the library.
- Rust 1.89, not 1.88, because `File::lock` is 1.89.
- NFS and SMB are warned about on Linux via `/proc/mounts`. macOS and Windows are best-effort.
- Index adds run on one tantivy writer thread, then segments are merged, so a 1-thread build and a 4-thread build produce the same scores.
