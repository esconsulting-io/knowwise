# KnowWise

KnowWise indexes a folder and searches it. One static binary, no services.

```bash
knowwise up ./notes
knowwise search limitation of liability
knowwise cat agreement.pdf#page=1
```

`up` writes a tantivy index at `<folder>/.knowwise`. `search` returns the file and the place in it: a PDF page, a Word paragraph, a slide, or a source line. Queries are keywords. Punctuation is dropped. There is no query syntax.

When stdout is not a terminal the commands print JSON. `--format human` or `--format json` overrides that. A search that finds no index exits 3 and does not build one.

```bash
knowwise mcp
```

speaks MCP on stdin and stdout. The tools are `search`, `cat`, `extract`, `status`, and `index`.

The library is `knowwise-core`. The CLI and the MCP server call that crate and nothing private. The entry points are in [docs/library-api.md](docs/library-api.md). How the index is built is in [docs/design.md](docs/design.md). What M0 checked, and where the build differs from the requirements, is in [docs/m0-spike.md](docs/m0-spike.md).

```bash
cargo test
python3 bench/madqa/run.py --dry-run --variant A
```

The benchmark harness does not download MADQA. The command that does, and the command that scores a real split, are in [bench/madqa/README.md](bench/madqa/README.md).

## MADQA

[`bench-tools/madqa`](bench-tools/madqa/README.md) holds an agentic harness: `inkling-small` through OpenRouter, searching with `knowwise search` and reading with `knowwise cat`.

**Status: not run.** There are no results yet. The harness is built and checked on `fixtures/corpus` (the agent searched, read a page, and answered correctly with the right citation), and the questions and the official scoring code download fine. The 800 source PDFs could not be fetched: DocumentCloud's hosts (`s3.documentcloud.org`, `assets.documentcloud.org`) answer automated requests from this environment with a Cloudflare 403 page. Once the PDFs are in `bench-tools/madqa/data/pdfs/`, the commands in that README produce the dev-split numbers, and this section is where they go.
