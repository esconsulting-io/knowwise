# Decisions

Recorded choices for KnowWise 0.4.0. The design they refer to is in [code-search.md](code-search.md). The measurement is in [benchmark.md](benchmark.md).

## 2026-12-08

1. **No tree-sitter.** Symbol boundaries come from a line scanner (keywords, indentation, brace balance). `find_symbol` and `outline` use that output. The minimum Rust version stays 1.89.
2. **One quality target.** File Acc@5 of at least 72 on the 274-instance SWE-bench Lite localization subset (ten points above the published BM25 score of 61.68). Function Acc@10 is reported only. Query latency and index size are reported, with soft call-outs at p50 over 100 ms on a 10,000-file repo and at an index over 2× the 0.3.0 size of the same tree.
3. **Routing.** Logs, JSON, YAML, CSV, and TOML are code-class and are also indexed with the English stemmer. The prose allowlist is only true prose formats. Text versus binary is decided from the bytes.
4. **No exact or regex search in KnowWise.** That stays with ripgrep. The README and the MCP tool descriptions say so.
5. **Breaking 0.4.0.** Format 4 requires a reindex. An old index exits 4 with the rebuild command. It is not rebuilt silently.

## 2026-12-09

The file Acc@5 target of 72 was missed. The measured score is **64.60** on the same 274 instances (KnowWise 0.3.0 scored 46.35, the harness ripgrep heuristic scored 44.16, published BM25 is 61.68). **That 64.60 result was accepted.** 72 is not a release gate for 0.4.0.

The numbers, and what the run did not measure, are in [benchmark.md](benchmark.md).
