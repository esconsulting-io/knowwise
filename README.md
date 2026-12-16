# KnowWise

**KnowWise is a local keyword index for a folder of documents and source code.** One binary, no server, no embeddings, and no API key. A hit is a passage from your files, with the place it was found: a page, a paragraph, a line, or a function.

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

That output is real. It comes from [`fixtures/corpus`](fixtures/corpus).

---

## Highlights

- **Snippets you can cite.** Nothing is generated. A hit is text from the file, plus a locator.
- **Code search that understands names.** `getPrimAtPath` and `get prim at path` both find the definition. Results carry the function, the line range, and the signature.
- **Documents and code in one index.** PDFs, Word, slides, Markdown, HTML, and source. Format comes from the bytes, not a long extension list.
- **Stays on your disk.** The index lives in `<folder>/.knowwise`. Updates are incremental. Search is BM25.
- **Literal and regex search is ripgrep.** KnowWise ranks keywords. For an exact string or a regular expression, use `rg`.

---

## Overview

Point KnowWise at a folder. `knowwise up` indexes it. `knowwise search` returns the best passages. On source code, hits are whole functions when a small scanner can see the definition, and the `find` and `outline` commands jump to a name or list the symbols in a file.

KnowWise is keyword search on purpose. It does not call a model, and it does not embed your files. That keeps it fast, repeatable, and offline. Agents that need a literal string or a regex should run ripgrep, which already does that job well:

```bash
rg -n "pattern" --glob '!vendor/**'
```

The ranking, the code analyzer, the symbol scanner, and the index format are described in [docs/code-search.md](docs/code-search.md). How extraction works is in [docs/design.md](docs/design.md).

### Who it is for

People and agents who already have the files locally and want the right page or the right function in the first few hits, with a locator they can open.

---

## Usage

Index a folder, then search it. `search` looks for `.knowwise` in the current directory and its parents, the way git looks for `.git`.

```bash
knowwise up ~/notes
knowwise search quarterly revenue forecast
knowwise search liability --type pdf,docx
knowwise search getPrimAtPath --lang python --kind definition
knowwise find Query.add_q --lang python
knowwise outline django/db/models/sql/query.py
knowwise cat guide.md#line=10
knowwise cat src/query.py::Query.add_q
```

`search -` reads one query from stdin. With no keywords, search does not read stdin.

| command | what it does |
| --- | --- |
| `knowwise up [--rebuild]` | index the folder; `--rebuild` deletes the old index and starts over |
| `knowwise search` | ranked keyword search |
| `knowwise find NAME` | definitions of a symbol, exact or partial |
| `knowwise outline PATH` | symbols in one file, with line ranges |
| `knowwise cat REF` | the indexed text for a hit id, `path#line=N`, or `path::Symbol` |
| `knowwise route PATH` | why a file was classed as prose or code |
| `knowwise status` | counts, index size, freshness |
| `knowwise extract FILE` | one file as Markdown, text, or JSON, no index required |
| `knowwise formats` | formats, the prose allowlist, and the default ignores |
| `knowwise clean --yes` | delete the `.knowwise` directory |
| `knowwise mcp` | the same tools over stdin and stdout |

When stdout is not a terminal, commands print versioned JSON. Schemas are in [`schemas/`](schemas). `--format` selects `human`, `text`, `md`, `json`, or `jsonl`.

A `--format text` hit is one line:

```text
score  path:line_start-line_end  kind symbol(signature)
```

Upgrading an index built by 0.3.0 is a reindex. The exact error and the command are in [docs/migration-0.4.md](docs/migration-0.4.md).

---

## Install

### Download a release

Prebuilt binaries for Linux (static, x86_64 and aarch64) and macOS (x86_64 and Apple silicon) are attached to each [GitHub release](https://github.com/esconsulting-io/knowwise/releases), with a `SHA256SUMS.txt`. The latest tagged release is 0.4.0.

Download the archive for your platform and `SHA256SUMS.txt` from the same
release. For Apple silicon, verify the selected archive before extracting it.

```bash
archive=knowwise-v0.4.0-aarch64-apple-darwin.tar.gz
awk -v archive="$archive" '$2 == archive' SHA256SUMS.txt | shasum -a 256 -c - &&
  tar -xzf "$archive"
```

After the checksum reports `OK` and extraction finishes, install the binary.

```bash
sudo mv knowwise /usr/local/bin/
knowwise version
```

On Linux, use the matching `*-unknown-linux-musl.tar.gz` archive and replace
`shasum -a 256 -c -` with `sha256sum -c -`.

### Build from source

You need Rust 1.89 or newer.

```bash
git clone https://github.com/esconsulting-io/knowwise
cd knowwise
cargo install --path crates/knowwise
knowwise version
```

---

## Use it from an AI agent

`knowwise mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on stdin and stdout. It does not open a port. Run `knowwise up` once before connecting.

```bash
claude mcp add knowwise -- knowwise --root ~/src/project mcp
```

```json
{
  "mcpServers": {
    "knowwise": {
      "command": "knowwise",
      "args": ["--root", "/absolute/path/to/project", "mcp"]
    }
  }
}
```

The tools are `search`, `find_symbol`, `outline`, `cat`, `extract`, `status`, and `index`.

KnowWise is ranked keyword search. Give an identifier whole (`getPrimAtPath`) or in parts (`get prim at path`). For a literal string or a regex, run ripgrep:

```bash
rg -n "pattern" --glob '!vendor/**'
```

---

## Use it as a Rust library

The CLI and the MCP server call only the public API of [`knowwise-core`](crates/knowwise-core).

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

```bash
cargo run -p knowwise-core --example embed -- ./fixtures/corpus "liability cap"
```

The full API is in [docs/library-api.md](docs/library-api.md).

---

## What gets indexed

KnowWise decides from the bytes whether a file is text. A short allowlist of real prose (Markdown, HTML, PDF, Word, slides, `.txt`, and names like `README` and `LICENSE`) keeps the English stemmer. Every other text file, including source, JSON, YAML, CSV, TOML, and logs, is indexed as code: the whole identifier and its parts, no stemming, and the stemmed field as well so a misrouted file is still found.

| format | locator |
| --- | --- |
| PDF (text layer) | page and line |
| Word `.docx` | paragraph |
| PowerPoint `.pptx` | slide, including notes |
| Markdown, HTML, plain prose | line, and a heading path when there is one |
| Source and other code-like text | line range and symbol, when the scanner finds a definition |

Scanned PDFs, encrypted files, legacy `.doc` and `.ppt`, spreadsheets, and archives are reported and skipped. Secrets (`.env`, `*.pem`, `id_rsa*`, `credentials*.json`) are skipped unless you re-include them. Generated files, lockfiles, minified bundles, and `vendor/`, `dist/`, and `build/` are skipped unless you pass `--include-generated` or turn off the default ignores.

The rules, with the reasons, are in [docs/code-search.md](docs/code-search.md). `knowwise formats` prints the allowlist and the ignores. `knowwise route PATH` prints the decision for one file.

---

## Benchmarks

On the fixture corpus a query is about 1.5 ms. Indexing 10,000 small text files takes about 6.7 s on a 4-core container (`bench/perf/run.sh --count 10000`). A second `up` with nothing changed is about 0.1 s.

Code-search quality is measured on SWE-bench Lite issue localization, 274 instances. KnowWise 0.4.0 scores file Acc@5 of 64.60 and function Acc@10 of 39.78. The original target was 72. That target was missed, and 64.60 was accepted on 2026-12-09. On the same instances KnowWise 0.3.0 scores 46.35 and the ripgrep heuristic scores 44.16. Published BM25 is 61.68. The table is in [docs/benchmark.md](docs/benchmark.md), the decision is in [docs/decisions.md](docs/decisions.md), and the harness is in [bench/codesearch/README.md](bench/codesearch/README.md). The document-QA harness is in [bench/madqa/README.md](bench/madqa/README.md).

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

An index from 0.3.0 or earlier exits 4 until you reindex. See [docs/migration-0.4.md](docs/migration-0.4.md).

---

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

| path | contents |
| --- | --- |
| `crates/knowwise-core` | discovery, extraction, the code analyzer, the symbol scanner, the index |
| `crates/knowwise` | the CLI and the MCP server |
| `crates/fixture-gen` | regenerates `fixtures/corpus` |
| `schemas/` | JSON Schemas for machine-readable output |
| `bench/` | perf, MADQA, and the code-search harness |
| `fuzz/` | cargo-fuzz targets, including the sniffer |

---

## Contributing

Bug reports, fixes, and new extractors are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and report security issues privately as described in [SECURITY.md](SECURITY.md). Changes are recorded in [CHANGELOG.md](CHANGELOG.md).

Questions and proposals belong in a [GitHub discussion or issue](https://github.com/esconsulting-io/knowwise/issues).

## License

Apache-2.0. See [LICENSE](LICENSE).
