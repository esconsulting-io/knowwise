# KnowWise

**KnowWise turns any folder of text files and documents into a queryable knowledge base.**

Point it at a folder of PDFs, Word files, slide decks, Markdown, HTML, and plain text. Each result tells you which file matched and where in it: the page, paragraph, slide, or line. You get one binary with no server, no database, no embeddings, and no API key.

```console
$ knowwise up ./contracts
$ knowwise search limitation of liability
8.350   guide.md
  Liability The markdown indemnification cap is forty dollars.
6.858   contract.docx
  Second page limitation of liability.
4.699   agreement.pdf
  Master Services Agreement Limitation of Liability. The aggregate liability cap is one hundred dollars.
```

The output above is real. It comes from [`fixtures/corpus`](fixtures/corpus), the test folder in this repo.

---

## Contents

- [Why KnowWise](#why-knowwise)
- [Install](#install)
- [Usage](#usage)
- [Use it from an AI agent (MCP)](#use-it-from-an-ai-agent-mcp)
- [Use it as a Rust library](#use-it-as-a-rust-library)
- [What gets indexed](#what-gets-indexed)
- [Architecture](#architecture)
- [Document QA benchmark](#document-qa-benchmark)
- [Exit codes](#exit-codes)
- [Development](#development)
- [Contributing](#contributing)

---

## Why KnowWise

**Snippets you can trust.** A hit is a passage from your file, not a paraphrase. It comes with the place it was found: `agreement.pdf` page 1, `contract.docx` paragraph 3, `guide.md` line 3 under *Policies › Liability*. Chunks never cross a page or heading boundary, so a snippet never mixes two sections. Nothing is generated, so nothing is made up. Whatever reads the results, a person or an LLM, can quote them and cite them.

**Fast enough to run on every question.** Search reads a local [tantivy](https://github.com/quickwit-oss/tantivy) index. On the fixture corpus a query takes about 1.5 ms. On a 4-core Linux container, with 10,000 small text files:

| operation | time |
| --- | --- |
| first index (`knowwise up`) | ~6.7 s |
| re-run `up` with nothing changed | ~0.1 s |
| `search --no-refresh`, including process start | ~40 ms |
| `search` with the freshness check | ~100 ms |

Repeat with `bench/perf/run.sh --count 10000`.

**Never stale, never rebuilt from scratch.** Before each search, KnowWise checks whether any file changed and indexes only those files. This takes at most `--refresh-timeout`, 10 s by default. If you edit a document and search again, the hit reflects your edit. Unchanged files are skipped by size and mtime. A renamed file keeps its stored text.

**Self-contained.** There is one binary and the index sits in `<folder>/.knowwise`. It has no daemon, no Docker, no Python, no network listener, and no cloud calls. Your documents stay on your disk.

**Safe defaults.** Secrets like `.env`, `*.pem`, `id_rsa*`, and `credentials*.json` are skipped unless you re-include them. `.gitignore` and `.knowwiseignore` are respected. Corrupt, encrypted, or oversized files are reported and do not abort the run.

**Built for scripts and agents.** When stdout is a pipe, every command prints versioned JSON, with schemas in [`schemas/`](schemas). Exit codes mean one thing each. Nothing prompts and nothing pages. `knowwise mcp` gives any MCP client the same search.

> **Keyword search, on purpose.** Queries are plain keywords, stemmed (`liability` matches `liabilities`) and ranked with BM25. There are no boolean operators, quoted phrases, or wildcards, and no semantic matching. Search behaves the same every time and runs locally.

---

## Install

### Download a release

Prebuilt binaries for Linux (static, x86_64 and aarch64) and macOS (x86_64 and Apple silicon) are attached to each [GitHub release](https://github.com/esconsulting-io/knowwise/releases), with a `SHA256SUMS.txt`. Unpack the archive and put `knowwise` on your `PATH`:

```bash
tar -xzf knowwise-v0.3.0-aarch64-apple-darwin.tar.gz
sudo mv knowwise /usr/local/bin/
knowwise version
```

### Build from source

You need Rust 1.89 or newer.

```bash
git clone https://github.com/esconsulting-io/knowwise
cd knowwise
cargo install --path crates/knowwise
knowwise version
```

---

## Usage

### Index a folder

```bash
knowwise up ~/notes          # creates ~/notes/.knowwise
```

Run `up` again whenever you like. It only touches files that changed. Use `--rebuild` to start over and `--dry-run` to see what would be indexed.

### Search

`search` finds the index the way git finds `.git`: it looks in the current directory, then in each parent.

```bash
cd ~/notes
knowwise search quarterly revenue forecast
knowwise search liability --type pdf,docx         # only these formats
knowwise search liability --path 'contracts/**'   # only these paths
knowwise search liability --limit 3 --dedupe-docs # top 3, one hit per file
echo 'quarterly revenue forecast' | knowwise search -
```

Pass `-` as the only keyword to read one query from stdin. Newlines are spaces, same as passing the words as arguments. With no keywords, search does not read stdin.

To search from somewhere else, use `--root`:

```bash
knowwise --root ~/notes search onboarding checklist
```

### Pipe it

When stdout is not a terminal, output is JSON (`knowwise.search/v1`). `--format` selects the shape:

| `--format` | search output |
| --- | --- |
| `human` | terminal layout: score, path, and snippet |
| `text` | one tab-separated line per hit: score, path, locator, hit id, snippet |
| `md` | Markdown, with the locator and the matched words marked |
| `json` | one `knowwise.search/v1` document |
| `jsonl` | one hit per line |

`up`, `status`, `formats`, `cat`, and `extract` take the same five names. `extract --format md` is Markdown you can save, `extract --format text` is the plain text of each block, and `extract --format human` puts the locator in front of each block. A locator looks like `line:3`, `page:1 line:4`, `paragraph:3`, or `slide:2`.

```console
$ knowwise search liability | jq -r '.hits[] | "\(.path)\t\(.locator.page // .locator.paragraph_start // .locator.line_start)"'
guide.md	3
contract.docx	3
agreement.pdf	1
```

A single hit looks like this:

```json
{
  "rank": 1,
  "hit_id": "h_0801f575:1",
  "score": 8.349999,
  "path": "guide.md",
  "doc_type": "markdown",
  "title": "Liability",
  "locator": {
    "kind": "markdown",
    "line_start": 3,
    "line_end": 3,
    "heading_path": ["Policies", "Liability"]
  },
  "snippet": "Liability\nThe markdown indemnification cap is forty dollars.",
  "highlights": [[0, 9]],
  "more_hits_in_doc": 0
}
```

`highlights` are `[start, end)` character offsets into `snippet`. To change the snippet, use `--snippet-chars N`, `--snippet-lines N`, or `--full-chunk`.

### Read around a hit

```bash
knowwise cat h_0801f575:1              # a hit id from search
knowwise cat agreement.pdf#page=1      # a PDF page
knowwise cat contract.docx#paragraph=3
knowwise cat deck.pptx#slide=2
knowwise cat guide.md#line=10
echo 'guide.md#line=3' | knowwise cat
printf '%s\n' 'agreement.pdf#page=1' 'guide.md#line=3' | knowwise cat
```

With no reference, or `-`, `cat` reads one reference per line from stdin. A terminal or an empty pipe is a usage error. Every reference is resolved before anything is printed. `--format json` prints one object for one reference and one JSON array for several. `--format jsonl` prints one object per line.

### Other commands

| command | what it does |
| --- | --- |
| `knowwise status` | document counts, index size, and whether the tree changed since the last update |
| `knowwise extract FILE` | convert one file to Markdown, text, or JSON without an index |
| `knowwise formats` | supported formats and default ignore patterns |
| `knowwise clean --yes` | delete the `.knowwise` directory |
| `knowwise completions bash` | print a shell completion script (also zsh, fish, …) |

---

## Use it from an AI agent (MCP)

`knowwise mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io) server over stdin and stdout. It has no HTTP port. The tools are `search`, `cat`, `extract`, `status`, and `index`. The agent gets grounded, citable passages from your files instead of guessing.

**Claude Code:**

```bash
claude mcp add knowwise -- knowwise --root ~/notes mcp
```

**Any MCP client** (Claude Desktop, Cursor, and others):

```json
{
  "mcpServers": {
    "knowwise": {
      "command": "knowwise",
      "args": ["--root", "/absolute/path/to/notes", "mcp"]
    }
  }
}
```

Run `knowwise up` on the folder once before you connect.

---

## Use it as a Rust library

The CLI and the MCP server use only the public API of [`knowwise-core`](crates/knowwise-core), so anything they do, your program can do too. The library is synchronous, `Index` is `Send + Sync`, and it brings no async runtime.

```rust
use knowwise_core::{Index, IndexOptions, SearchRequest, UpdateOptions};

fn main() -> knowwise_core::Result<()> {
    let index = Index::create("./notes", IndexOptions::default())?;
    index.update(&UpdateOptions::default())?;

    let response = index.search(&SearchRequest::new("limitation of liability"))?;
    for hit in &response.hits {
        println!("{:.2}  {}  {}", hit.score, hit.path, hit.snippet);
    }
    Ok(())
}
```

A runnable version is in [`examples/embed.rs`](examples/embed.rs):

```bash
cargo run -p knowwise-core --example embed -- ./fixtures/corpus "liability cap"
```

The full API is in [docs/library-api.md](docs/library-api.md).

---

## What gets indexed

| format | the locator in each hit |
| --- | --- |
| PDF (text layer) | page and line |
| Word `.docx` | paragraph, plus an approximate page when the file records page breaks |
| PowerPoint `.pptx` | slide, including speaker notes |
| Markdown | line and heading path |
| HTML | line (visible text only, no scripts or hidden nodes) |
| Plain text, CSV, TSV | line |

KnowWise detects formats from the file's bytes, not its extension. A `.txt` that is really a PDF gets indexed as a PDF.

The following files are reported and skipped, but are not failures: scanned PDF pages with no text layer (no OCR), encrypted files, legacy `.doc`/`.ppt`, spreadsheets, archives, email, and Pages/Keynote. `knowwise up` lists each one with a reason.

---

## Architecture

```text
                 ┌──────────────┐   ┌──────────────┐
                 │ knowwise CLI │   │ knowwise mcp │      thin front-ends
                 └──────┬───────┘   └──────┬───────┘
                        └────────┬─────────┘
                                 ▼
┌────────────────────────── knowwise-core ───────────────────────────┐
│                                                                    │
│  discover ──► sniff ──► extract ──► chunk ──► index (tantivy, BM25)│
│  walk +       bytes,    text plus   ≤512 tokens,                   │
│  ignores      not ext   a locator   never crosses                  │
│                         per block   a page/heading                 │
│                                                                    │
│  search ──► freshness check ──► BM25 ──► map hit back to its block │
│             (stat, then BLAKE3)          narrow it, build snippet  │
└────────────────────────────────────────────────────────────────────┘
                                 │
                                 ▼
                      <folder>/.knowwise/
                        tantivy/        inverted index
                        text/<hash>.lz4 extracted text per file
                        manifest.bin    path → hash, size, mtime
```

- **Extraction** turns each file into blocks of text. Each block has a precise locator: a PDF page and line, a DOCX paragraph, a PPTX slide, or a source line.
- **Chunking** packs blocks into chunks of 32–512 tokens inside one container (a page, slide, or heading section). After a hit, the locator is narrowed to a window of about five lines around the match.
- **Ranking** is BM25 (k1 = 1.2, b = 0.75) over an English analyzer (lowercase, ASCII-fold, Snowball stem). Title ×2, body ×1, path ×0.5. Ties are broken by path, then chunk order, so results come out in the same order every time.
- **Updates** are incremental and crash-safe. The manifest is written only after the index commits, and search only returns documents that are in the manifest.
- **Concurrency.** `up` holds an exclusive lock. Searches never take a lock. If a refresh cannot take the lock, the search runs on the last committed snapshot.

The full design, including why each major dependency was chosen, is in [docs/design.md](docs/design.md).

### Repository layout

| path | contents |
| --- | --- |
| `crates/knowwise-core` | the library: discovery, extraction, chunking, index, search |
| `crates/knowwise` | the CLI and the MCP server |
| `crates/fixture-gen` | regenerates `fixtures/corpus` deterministically |
| `schemas/` | JSON Schemas for the `search`, `up`, `status`, `cat`, `extract` (document), and error output |
| `bench/` | perf script and the optional MADQA document-QA harness |
| `fuzz/` | cargo-fuzz targets for the PDF, ZIP, CFB, and HTML parsers |

---

## Document QA benchmark

[`bench/madqa`](bench/madqa/README.md) is an optional harness that runs the [MADQA](https://huggingface.co/datasets/OxRML/MADQA) document-QA dataset with an LLM agent that can only use `knowwise search` and `knowwise cat`. On the `dev` split, for questions whose evidence is in a PDF with a text layer, the agent read a gold evidence document in 88.6% of questions and a gold evidence page in 79.3%. The full results, method, and caveats are in [bench/madqa/README.md](bench/madqa/README.md).

---

## Exit codes

| code | meaning |
| --- | --- |
| 0 | success (a search with at least one hit) |
| 1 | search found no hits |
| 2 | usage error |
| 3 | no index found (run `knowwise up`) |
| 4 | index made by an incompatible version |
| 5 | `up` could not take the lock |
| 6 | `up --strict` and a file failed |
| 10 | I/O error |
| 70 | internal error |
| 130 | interrupted |

---

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

The MADQA harness does not download the dataset by itself. To fetch it and score a real split, see [bench/madqa/README.md](bench/madqa/README.md).

## Contributing

Bug reports, fixes, and new extractors are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and report security issues privately as described in [SECURITY.md](SECURITY.md). Changes are recorded in [CHANGELOG.md](CHANGELOG.md).

## License

Apache-2.0. See [LICENSE](LICENSE).
