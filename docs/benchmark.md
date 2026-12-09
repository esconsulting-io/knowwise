# Code-search benchmark

How KnowWise 0.4.0 was measured. The harness lives in [`bench/codesearch`](../bench/codesearch/README.md). It does not download data by itself. The commands are in that README. Repos and indexes stay out of this git repo. The acceptance of the result is recorded in [decisions.md](decisions.md).

## The measurement

SWE-bench Lite issue localization, on the 274 instances where the gold patch edits at least one function that already exists. Query is the issue title and body, capped at 4,000 characters. Gold files and functions come from `edit_functions` in [`czlll/SWE-bench_Lite`](https://huggingface.co/datasets/czlll/SWE-bench_Lite). [`princeton-nlp/SWE-bench_Lite`](https://huggingface.co/datasets/princeton-nlp/SWE-bench_Lite) is the cross-check for instance ids, problem statements, and `base_commit`.

Acc@k means every gold location for that instance sits inside the top k. That is the SweRank and LocAgent definition, not "at least one".

The original target was file Acc@5 of at least 72 on those 274 instances. Published plain BM25 is 61.68, so 72 was ten points above that. The measured file Acc@5 is 64.60. That misses 72. The 64.60 result was accepted on 2026-12-09, and 72 is not a release gate for 0.4.0.

## What else is reported

| measure | role |
| --- | --- |
| File Acc@1, Acc@3, Acc@5 | Acc@5 was the original target. Acc@1 and Acc@3 are context. |
| Function Acc@5, function Acc@10 | Reported. This is where scanner mistakes show up. |
| MRR of the first gold file | Reported. |
| KnowWise 0.3.0 on the same 274 | Reported as the before-and-after. |
| ripgrep heuristic | Reported. Identifier-shaped and quoted terms from the issue, files ranked by how many distinct terms match (`rg -c`), ties broken by hit count. Functions are the enclosing scanner symbol. |
| p50 and p95 query time | Reported. A p50 over 100 ms on a 10,000-file repo was a soft call-out in the plan. This run does not time that repo. |
| Index size and index time | Reported. An index over 2× the 0.3.0 size of the same tree was a soft call-out in the plan. |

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

0.4.0 ships B3. The harness records B0 from the v0.3.0 binary and B3 from this branch. B1 and B2 were not built as separate binaries, so this report has no numbers for those steps.

## Other checks

**Harness sanity.** A file-level BM25 (`bm25s` or `rank_bm25`) over the same instances should land near 61.7 file Acc@5. If it does not, the harness is wrong and the KnowWise number is not comparable to the paper. That check was not run for the numbers below (`--skip-bm25`).

**Tokenizer check.** On CoIR CodeSearchNet subsets (Go, Python, Java, Ruby, JavaScript, PHP), natural-language queries, NDCG@10 for `en-v1`, whitespace, `code-v1` whole-plus-parts, and parts only. This is where the Python snake_case caveat is checked. It was not run.

**Identifier lookup.** Definitions drawn from the same repos: exact name, name parts, a partial name, and the file stem. Recall@1 and recall@3, and how much text the caller has to read, against ripgrep (which also returns references). It was not run.

**Not used here.** LocBench (`czlll/Loc-Bench_V1`) was the planned tuning set, and only if its repos do not overlap SWE-bench Lite. Boosts were not tuned on it. RepoQA is a long-context generation task, not retrieval. No derived corpus is committed.

## How a run is set up

Twelve Python repos are bare mirrors. One worktree per repo is checked out at each instance's `base_commit`. One KnowWise index per repo, outside the tree (`--index-dir`), is updated incrementally from instance to instance. Search uses `--no-refresh` so timing is the query, not a walk. The issue text is capped at 4,000 characters. No model writes the query.

Licenses of SWE-bench and the upstream repos apply to those checkouts. Do not commit them.

## Measured (2026-12-09)

274 instances. Percentages below are the checked-in summaries rounded to two decimals (`bench/codesearch/results/b0.json`, `results/b3.json`). KnowWise 0.4.0 is the B3 binary built from this branch. KnowWise 0.3.0 is the v0.3.0 binary (B0). B1 and B2 were not built as separate binaries. The file-level BM25 sanity check was not run. The ripgrep column is the harness heuristic (the same ranking rule as `rg -c -F` per term, `*.py` only), not a live `rg` process. Query time is the library timer (`took_ms`) for the capped issue text at `--limit 200`. Published BM25 is SweRank Table 1, not a number from this harness.

| system | file Acc@1 | file Acc@3 | file Acc@5 | function Acc@5 | function Acc@10 | MRR | query p50 | query p95 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| KnowWise 0.3.0 | 21.17 | 39.42 | 46.35 | 18.25 | 21.53 | 0.330 | 283 ms | 430 ms |
| KnowWise 0.4.0 | 43.43 | 57.30 | 64.60 | 35.77 | 39.78 | 0.527 | 196 ms | 223 ms |
| ripgrep heuristic |  |  | 44.16 |  |  |  |  |  |
| published BM25 |  |  | 61.68 |  | 36.86 |  |  |  |
| original target |  |  | 72 |  |  |  |  |  |

File Acc@5 is 64.60. The original target of 72 was missed and accepted on 2026-12-09. 64.60 is 18.25 points above KnowWise 0.3.0 on the same instances (46.35) and 2.92 points above the published BM25 figure (61.68).

Index size is the incremental index kept per repository, not a cold rebuild of every commit. Median size: 143,933,969 bytes (0.3.0) and 151,654,888 bytes (0.4.0). The median of the 274 per-instance size ratios (0.4.0 ÷ 0.3.0) is 1.08. The ratio of those two medians is 1.05. The cold index, the first instance of each repo, grew most for pytest, by 1.46×, which is under the 2× call-out. The largest ratio in the file is 2.40×, on `django__django-11583`. That compares two incremental indexes of different commits, not one tree rebuilt from scratch.

Issue-text query p50 is 196 ms and p95 is 223 ms. Index-time p50 is 1.7 s because each repo's index is updated from the previous instance, not built cold. The 100 ms call-out in the plan was for a query against a 10,000-file repo. This run does not time that repo.
