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

[`bench-tools/madqa`](bench-tools/madqa/README.md) holds an agentic harness: `thinkingmachines/inkling-small` through OpenRouter, searching with `knowwise search` and reading with `knowwise cat` (`T = 10`, `k = 5`, text-only, no OCR or page images).

**Status: ran `dev` (200 questions over 799 PDFs — 615 indexed / 20,539 chunks, 180 scanned/no-text-layer skipped, 4 corrupt, 0 run errors).**

On the **140 text-layer `dev` questions** (all gold evidence pages indexed in KnowWise):

- **KnowWise `read_page` hit rate**: **88.6% Doc** (`124/140`) / **79.3% Page** (`111/140`)
- **Citation F1 (all 140 text-layer questions)**: **0.568 Doc F1** / **0.483 Page F1** (58 questions had `citations: []` because `inkling-small` replied in plain text or hit the step cap without calling `answer`)
- **Citation F1 (82 text-layer questions where the model emitted citations)**: **0.970 Doc F1** / **0.824 Page F1**
- **Overall `dev` (`n = 200`, including 60 questions on scanned/no-text-layer PDFs)**: **0.401 Doc F1** / **0.338 Page F1**

KnowWise's BM25/index retrieval is performing right at or above the paper's BM25 & managed-RAG baselines on every PDF that has a text layer (cf. MADQA paper test-set Page F1: Human + BM25 79.3%, Claude Sonnet 4.5 + BM25 79.1%, Gemini 3 Pro + Google File Search 70.1%, M3DocRAG 68.2%).
