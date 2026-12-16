# Design

KnowWise walks a folder, extracts text with a position for each block, and stores those blocks in a tantivy 0.27 index. Search is BM25 over English tokens. A hit is mapped back to the block it came from.

## Layout

```text
<root>/.knowwise/
  VERSION
  root.json
  config.toml
  options.json
  manifest.bin
  last-run.json
  lock
  .gitignore
  tantivy/
  text/ab/<blake3>.lz4
```

`--index-dir` moves the directory. It must be new, empty, or an existing KnowWise index, and it may not be the indexed folder or one of its parents; anything else is refused with exit 2 rather than chmodded or given a `.gitignore`. `root.json` stores the absolute root. Search walks parents until it finds `.knowwise`, the same way git finds `.git`. A discovered `.knowwise` always indexes the folder that contains it: `root.json` is only trusted with an explicit `--index-dir`, so a cloned tree cannot point an index at another directory.

`VERSION` is the source of truth for the fingerprint (tokenizer ids, routing table, scanner version, schema, chunk sizes, include flags, max file size, memory limit, type filter). `config.toml` is a human-readable copy. Editing it does not change behavior. `options.json` records the options of the last update (the fingerprinted settings plus the walk flags `--hidden`, `--no-ignore`, `--no-default-ignores`, `--follow-symlinks`, `--allow-outside-root`, `--include-generated`, and the per-file timeout). Search-time refresh, freshness checks, and the MCP `index` tool reuse it, so they never rebuild or re-walk an index with defaults `up` did not use. `up` itself uses exactly the flags it is given. A fingerprint mismatch inside the current format rebuilds the index unless `--no-auto-rebuild` is set. An index written by 0.3.0 or earlier (format 3 or below) is not rebuilt silently: search and `up` exit 4 and tell you to run `knowwise up --rebuild`. See [migration-0.4.md](migration-0.4.md). A newer format is refused with exit 4 and is never rebuilt.

The index directory is mode `0700` on Unix. It contains a `.gitignore` of `*`. A world-readable directory and a network filesystem (Linux `/proc/mounts`: nfs, cifs, smb, sshfs, rclone, 9p) produce a warning. Writes stay inside the index directory.

## Tokenizer

Prose uses `en-v1`: Unicode word boundaries, lowercase, ASCII fold, English Snowball stem. Stopwords are kept. BM25 uses k1 = 1.2 and b = 0.75. On prose fields the boosts are title ×2, body ×1, path ×0.5, and a prose file never receives a code-field score, so those rankings match 0.3.0. Code-class files also use `code-v1` (no stem, whole identifier plus parts) and `path_v2`. The query is a disjunction-max of the prose side and the code side. The full scheme is in [code-search.md](code-search.md). There is no `QueryParser`. A query of only punctuation matches nothing. Literal and regex search is ripgrep, not a KnowWise query mode.

Hits are ordered by score descending, then path, then chunk ordinal. At most 10,000 candidates are collected. `--type` and `--path` filters are a constant-score doc-id set inside the query, so the cap counts only matching documents and filtering does not change scores. Candidates are checked against the manifest with fast fields (`doc_id`, `content_hash`, `chunk_ord`); stored chunk text is read only for the page that is returned. Search and update work on cloned index handles, so a long commit does not block a search in the same process (the MCP server).

## Chunks

Prose blocks in the same container are packed greedily into chunks of up to 512 tokens. Code-class files are chunked on symbol boundaries when the line scanner finds definitions, and on blank lines, indentation, and braces otherwise. See [code-search.md](code-search.md). A block larger than 512 tokens is split on lines, then words. A container is a page, a slide, a part, or a heading, so a chunk does not cross a page or a heading. Each chunk stores a line map: for every block in it, the chunk lines it occupies and its source locator. After retrieval the locator is narrowed to a window of about five lines through that map, so skipped blank lines and empty paragraphs do not shift it. A DOCX or PPTX paragraph is not split by the narrowing. Snippets default to 240 characters centered on the densest run of matches, and do not start or end inside a word. A snippet word matches when the en-v1 analyzer turns it into a query term (equality, not prefix), the same rule search uses. `--snippet-lines` and `--full-chunk` are alternatives. Highlights are `[start, end)` Unicode scalar offsets into the snippet. The ellipsis is U+2026.

`doc_id` is the BLAKE3 of the relative path. `hit_id` is `h_<16 hex>:<chunk ordinal>`. A prefix that matches more than one file is refused. `content_hash` is the BLAKE3 of the file bytes.

## Incremental updates

Unchanged size and mtime skip the file. A same-size mtime change is checked with the content hash; a matching hash updates the stored mtime and does not re-extract. Packages are always rehashed. The same hash updates metadata only. A new hash re-extracts, deletes the old `doc_id`, and adds the new chunks. A rename that keeps the bytes reuses the stored blob. Deleted paths are removed. A file that used to index and now fails loses its old chunks. The manifest is written after the tantivy commit, via a unique temp file, fsync, rename, and a directory fsync. Commits are batched. Segments merge in the background by tantivy's log merge policy; a full merge runs only after a first build or rebuild, or when more than 8 segments exist, so an incremental refresh costs what changed. A failed file is hashed once. A file's old chunks are deleted in the same commit as its new ones. When the deadline or cancellation stops an update, files not yet extracted or committed keep their old manifest entry, so the next refresh sees them as stale. Each chunk stores the file's content hash, and search only returns hits whose `doc_id` and content hash match the manifest, so a crash between commit and manifest cannot return a hit that `cat` cannot load. Stored text blobs are lz4-compressed JSON. Blobs that no file refers to any more are not garbage-collected on an incremental update. `knowwise up --rebuild` removes the index directory contents, including those blobs, and indexes from scratch. `knowwise clean --yes` followed by `knowwise up` does the same.

`up` takes an exclusive lock and waits `--lock-timeout` (default 30s), then exits 5. Search does not lock for a read. A refresh that cannot lock reports `skipped_locked` and searches the snapshot it already has. A directory that is not writable reports `skipped_readonly`.

## Refresh

`search` checks freshness and, if the tree changed, updates for at most `--refresh-timeout` (default 10s). That cap is per search, not a timer. Files are not started after the deadline. A file already being extracted finishes, up to its own per-file timeout. A freshness check that only finds revised mtimes records them under a non-blocking writer lock, and skips that when the lock is held. On timeout the newest committed snapshot is searched and the response says `refresh.status = partial`, `stale = true`. `--no-refresh` and `KNOWWISE_NO_REFRESH=1` set `status = disabled` and `stale = null`. A timeout of 0 checks and does not update. A missing index is exit 3:

```text
no KnowWise index found for <root> (looked for .knowwise/ in this directory and its parents, or --index-dir). Run: knowwise up [PATH]
```

When stdout is JSON the same failure is `knowwise.error/v1` with `"error": "no_index"`.

For automation, inspect the JSON freshness fields before treating matches as
current. With `--no-refresh`, the existing index is searched without a
freshness check and `stale` is `null`. Use `--refresh-timeout 0` to check
whether files changed while leaving the index unchanged for extraction. If
changes need indexing, the response can still contain existing hits with
`stale: true` and `refresh.status: partial`. A normal search can then refresh
the index and return `stale: false`.

```bash
knowwise --format json search --refresh-timeout 0 'quarterly forecast'
```

## What gets indexed

Text, Markdown, CSV, and TSV are read as text. HTML is visible text plus a GitHub-flavored table on extract. A hidden void element (`<img aria-hidden="true">`) hides only itself; a hidden element hides its whole subtree, including nested elements of the same name. Markdown heading lines are counted incrementally; setext underlines and closing `#` runs are not text, and `# ...` inside a code fence is not a heading or a title. DOCX paragraphs are numbered in body order. Text comes from `w:t` runs only, with their whitespace, so field codes (`w:instrText`) are not indexed and a space stored as its own run is kept. Entity and character references (`&amp;`, `&#8217;`) are resolved. A paragraph styled `Title`, `Heading1`-`Heading9`, or with an outline level is a heading; it sets the heading path and starts a new container. Nested tables report the outer cell. A `page_hint` is set only when a rendered or explicit page break was seen, and it is marked approximate. PPTX follows `presentation.xml` order; without a slide list, slide parts are ordered by number and masters and layouts are skipped. Shapes are sorted title placeholder first, then position. Speaker notes, headers, footers, and footnotes are indexed. Comments and tracked deletions are not, unless `--include comments,deletions`. Insertions are indexed.

PDF uses the text layer only. A page classified as scanned is listed in `no_text_pages` and is not a hard failure. Encrypted files are skipped.

Legacy `.doc` and `.ppt` (CFB `WordDocument` or `PowerPoint Document`) are `legacy_unsupported`. Spreadsheets are `unsupported`. Archives and email are `unsupported` and are not opened. Office and iWork packages are recognized by their internal files, not as archives. Pages and Keynote are detected and not extracted.

Sniffing looks at bytes before the extension. A `.txt` that is a PDF is a PDF. A `.doc` that is HTML is HTML.

## Ignores

Default directories: `.git/`, `.knowwise/`, `node_modules/`, `target/`, `.venv/`, `__pycache__/`, `.DS_Store`. Secret names: `.env`, `.env.*`, `*.pem`, `*.p12`, `*.pfx`, `id_rsa*`, `id_ed25519*`, `.npmrc`, `.pypirc`, `.netrc`, `credentials*.json`, `*.key`. `*.key` is kept when the bytes are a Keynote package. `.knowwiseignore` uses gitignore syntax and can re-include a secret (`!.env.keep`). A re-included hidden file is indexed. Secret names match case-insensitively (`SERVER.KEY`) and through parent directories (`.env/notes.txt`). The built-in lists are matched in memory; nothing is written outside the index directory. `--no-default-ignores` drops the built-in lists. `--no-ignore` drops VCS ignore files. `formats --json` lists the patterns.

Symlinks are not followed unless `--follow-symlinks`. Cycles are tracked by device and inode. The walk does not leave the root unless `--allow-outside-root`. A followed symlink to a directory outside the root is pruned and reported as `outside_root`; the walk does not descend into it.

The default max file size is 256 MiB. Per-file work is capped at 30s and at the memory limit. A panic in an extractor is caught and recorded. Zip archives are capped at 10,000 entries, 64 MiB uncompressed per entry, and a 100:1 ratio. Only XML and relationship parts count toward the total cap, because only those are read; embedded media does not. FIFOs, sockets, and devices are not read. A file that cannot be opened is `permission_denied` or `io_error`, which are failures.

## Output and exit codes

Stdout is results. Stderr is logs. Nothing prompts and nothing pages. Progress is emitted only when stderr is a terminal. `clean` without `--yes` exits 2 when stdin is not a terminal. `--help` and `--version` exit 0. A usage error exits 2 and, when the output is JSON, is also printed as `knowwise.error/v1`. Errors follow `--format`: JSON on stdout for `json` and `jsonl`, or text on stderr otherwise. Argument checks such as `--limit` run before the index is opened. `--format human` is the terminal layout. `--format text` is one tab-separated record per line (a search hit is score, path, locator, hit id, snippet; `cat` and `extract` print the passage itself). `--format md` is Markdown. `--format json` is one JSON document. `--format jsonl` prints one search hit per line, and one JSON document for the other commands. Locators look like `line:3`, `page:1 line:4`, `paragraph:3`, or `slide:2`. An approximate page hint is `page:~2`. `search -` reads one query from stdin and treats newlines as spaces. A search with no keywords does not read stdin. `cat` with no reference, or with `-`, reads one reference per line from stdin and exits 2 when that pipe is a terminal or empty. Every `cat` reference is resolved before anything is printed. `--format json` for several references is one JSON array; one reference stays one object. `--format jsonl` is one object per line. `knowwise mcp` never writes an error to stdout. Ctrl-C or SIGTERM cancels `up` or a search refresh at the next file and exits 130; a second signal exits 130 at once.

If a downstream reader closes stdout early, the CLI stops writing and keeps the command’s normal exit code.

| code | meaning |
| --- | --- |
| 0 | success, including a search with at least one hit |
| 1 | search with no hits |
| 2 | usage |
| 3 | no index |
| 4 | incompatible index |
| 5 | `up` could not take the lock |
| 6 | `up --strict` and a file failed |
| 10 | I/O |
| 70 | internal |
| 130 | interrupted |

Skips (legacy, unsupported, too large, encrypted, ignored secret) are not failures. Corrupt, timeout, resource limit, panic, permission, and I/O are failures.

## MCP

`knowwise mcp` serves the official `rmcp` stdio transport. Tools run on `spawn_blocking` and call the library. The server keeps the index open. There is no HTTP listener. A failed tool call returns a tool result with `isError: true` and a `knowwise.error/v1` body; JSON-RPC errors are only for the server failing. `search` accepts `limit` (1-1000), `offset`, `types`, `paths`, `lang`, `kind`, and `context_lines`. `find_symbol` and `outline` are the definition lookup and the per-file symbol list. Tool descriptions tell the agent to use ripgrep for a literal string or a regex. Each call stops when the client cancels it or the transport closes. The server reports the crate version. The `extract` tool calls `Index::extract_file`: the path resolves against the root, and paths outside it (also through a symlink), the index directory, secret names, default-ignored directories, non-regular files, and files over `max_file_size` are refused. The CLI `extract` command is not confined. The `index` tool and search refresh use `options.json`.

## Dependency choices

- **PDF** is `pdf_oxide` with its default features only (`icc` via `qcms`, `legacy-crypto` via `md-5`). OCR, GPU, ML table detection, rendering, and network features stay off, so `ort`, `lcms2`, `aws-lc-rs`, `pdfium-render`, and `ureq` are not dependencies. Lines are sorted top to bottom in PDF user space, and a column is split when a span starts more than 36pt to the right of the previous one. A per-file timeout is a `recv_timeout` on a detached thread; it stops waiting for the extractor but cannot kill it.
- **HTML** is parsed with `html5gum`, because it reports byte spans; `html5ever` reports only line numbers. Line numbers are derived from the spans. Byte offsets are recorded only for UTF-8 files without a BOM.
- **Office XML** uses `zip` with only the `deflate` feature, and `quick-xml`.
- **MCP** is `rmcp` with `server`, `macros`, and `transport-io` and no default features, so there is no HTTP client or listener. A Linux test fails if the server opens a listening socket.
- **Stored text** is compressed with `lz4_flex` (pure Rust). Tantivy still links zstd for its own index files.
- **Locks** use `std::fs::File::lock`, which is why the minimum Rust version is 1.89.
- **Freshness** is a stat pass (size and mtime, then BLAKE3). There is no filesystem watcher.
- **Discovery** walks with `ignore` sequentially; the walk is not the cost of an update.
- **Index adds** run on one tantivy writer thread before segments merge, so a 1-thread and a 4-thread build produce the same scores.
- **The `serde` feature** cannot be turned off: the on-disk manifest and the public JSON types are the same structs.
- **`Page` and `Key` locators** exist so the JSON enum can grow when Pages and Keynote extraction lands. No extractor produces them yet; the `iwork` crate is the likely basis.
