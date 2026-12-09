# Code-search benchmark

How KnowWise 0.4.0 is measured, and which number is the gate. The harness lives in [`bench/codesearch`](../bench/codesearch/README.md). It does not download data by itself. The commands are in that README. Repos and indexes stay out of this git repo.

## The gate

SWE-bench Lite issue localization, on the 274 instances where the gold patch edits at least one function that already exists. Query is the issue title and body, capped at 4,000 characters. Gold files and functions come from `edit_functions` in [`czlll/SWE-bench_Lite`](https://huggingface.co/datasets/czlll/SWE-bench_Lite). [`princeton-nlp/SWE-bench_Lite`](https://huggingface.co/datasets/princeton-nlp/SWE-bench_Lite) is the cross-check for instance ids, problem statements, and `base_commit`.

Acc@k means every gold location for that instance sits inside the top k. That is the SweRank and LocAgent definition, not "at least one".

**The only pass/fail number is file Acc@5 of at least 72** on those 274 instances. Published plain BM25 is 61.68, so 72 is ten points above that.

## What is reported and not gated

| measure | role |
| --- | --- |
| File Acc@1, Acc@3, Acc@5 | Acc@5 is the gate. Acc@1 and Acc@3 are context. |
| Function Acc@5, function Acc@10 | Reported. This is where scanner mistakes show up. |
| MRR of the first gold file | Reported. |
| KnowWise 0.3.0 on the same 274 | Reported as the before-and-after. |
| ripgrep heuristic | Reported. Identifier-shaped and quoted terms from the issue, files ranked by how many distinct terms match (`rg -c`), ties broken by hit count. Functions are the enclosing scanner symbol. |
| p50 and p95 query time | Reported. **Soft guardrail:** p50 over 100 ms on a 10k-file repo is called out. It does not fail the gate. |
| Index size and index time | Reported. **Soft guardrail:** an index over 2× the 0.3.0 size on the same tree is called out. It does not fail the gate. |

Published points, from SweRank Table 1 on SWE-bench Lite, for context only:

| retriever | file Acc@5 | function Acc@10 |
| --- | --- | --- |
| BM25 | 61.68 | 36.86 |
| Jina-Code-v2 | 80.29 | 52.19 |
| CodeRankEmbed | 84.67 | 58.76 |
| LocAgent | 94.16 | 77.37 |

A file's score is the best score among its hits. A function hit contributes its `symbol_path`. Ties break by path, then by line, the same way the index orders hits.

## Ablations

Each step adds one layer, on the same instances:

| step | what is on |
| --- | --- |
| B0 | KnowWise 0.3.0 as released |
| B1 | content routing and the `code-v1` analyzer |
| B2 | symbol chunks from the line scanner |
| B3 | symbol and path fields, test demotion, identifier boosts on long queries |

0.4.0 ships B3. The harness records B0 from the 0.3.0 binary and B3 from the current binary. B1 and B2 are the same binary with features compiled in; they are not separate releases. When a middle step is not split out, the report says so.

## Other checks

**Harness sanity.** A file-level BM25 (`bm25s` or `rank_bm25`) over the same instances should land near 61.7 file Acc@5. If it does not, the harness is wrong and the KnowWise number is not comparable to the paper.

**Tokenizer check.** On CoIR CodeSearchNet subsets (Go, Python, Java, Ruby, JavaScript, PHP), natural-language queries, NDCG@10 for `en-v1`, whitespace, `code-v1` whole-plus-parts, and parts only. This is where the Python snake_case caveat is checked. It is not a gate.

**Identifier lookup.** Definitions drawn from the same repos: exact name, name parts, a partial name, and the file stem. Recall@1 and recall@3, and how much text the caller has to read, against ripgrep (which also returns references). Not a gate.

**Not used for the gate.** LocBench (`czlll/Loc-Bench_V1`) is the tuning set, and only if its repos do not overlap SWE-bench Lite. RepoQA is a long-context generation task, not retrieval. No derived corpus is committed.

## How a run is set up

Twelve Python repos are bare mirrors. Each instance is a `git worktree` at `base_commit`. One KnowWise index per instance, in a directory outside the tree (`--index-dir`). Search uses `--no-refresh` so timing is the query, not a walk. The issue text is capped at 4,000 characters. No model writes the query.

Licenses of SWE-bench and the upstream repos apply to those checkouts. Do not commit them.

## Measured (2026-12-09)

274 instances. KnowWise 0.4.0 is the B3 binary. KnowWise 0.3.0 is B0. B1 and B2 were not built as separate binaries. The file-level BM25 sanity check was not run. The ripgrep column is the harness heuristic (the same ranking rule as `rg -c -F` per term), not a live `rg` process. Query time is the library timer for the capped issue text at `--limit 200`.

| system | file Acc@1 | file Acc@3 | file Acc@5 | function Acc@5 | function Acc@10 | MRR | query p50 | query p95 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| KnowWise 0.3.0 | 21.17 | 39.42 | 46.35 | 18.25 | 21.53 | 0.330 | 283 ms | 430 ms |
| KnowWise 0.4.0 | 43.43 | 57.30 | 64.60 | 35.77 | 39.78 | 0.527 | 196 ms | 223 ms |
| ripgrep heuristic |  |  | 44.16 |  |  |  |  |  |
| published BM25 |  |  | 61.68 |  | 36.86 |  |  |  |
| gate |  |  | 72 |  |  |  |  |  |

File Acc@5 of 64.60 misses the gate of 72. It is 18.2 points above KnowWise 0.3.0 on the same instances and about 2.9 points above the published BM25 figure.

Index size, incremental index per repo, median bytes: 144 MB (0.3.0) and 152 MB (0.4.0), ratio 1.08. The largest cold index of a repo grew by 1.46× (pytest). That is under the 2× guardrail. One incremental index reached 2.40× a smaller 0.3.0 snapshot of a different commit; that is not a cold rebuild of the same tree.

Issue-text query p50 is 196 ms, over the 100 ms guardrail. On the django index, short lookups were lower: `FilePathField formfield` 24 ms, `QuerySet` 52 ms, `get_model` 84 ms. The summaries are `bench/codesearch/results/b0.json` and `results/b3.json`.
