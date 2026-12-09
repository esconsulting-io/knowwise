# Code-search benchmark

SWE-bench Lite issue localization. The metric and the gate are in [docs/benchmark.md](../../docs/benchmark.md). This directory does not download data when you run the scorer. `fetch.sh` is the separate step that does.

Nothing under the checkout is committed: not the dataset, not the git mirrors, not the indexes. `fetch.sh` writes them to `/tmp/knowwise-bench` unless `KNOWWISE_BENCH_ROOT` is set.

## Fetch

Requires `curl`, `git`, and Python 3 with [duckdb](https://pypi.org/project/duckdb/) (`pip install duckdb`).

```bash
bench/codesearch/fetch.sh
```

That downloads `czlll/SWE-bench_Lite` (the 274-instance localization split, with `edit_functions`) and bare partial clones of the twelve repos.

## Score

Build a KnowWise binary first (`cargo build --release -p knowwise`). Point `--knowwise` at it.

```bash
python3 bench/codesearch/run.py \
  --instances "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/data/instances.jsonl" \
  --mirrors "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/mirrors" \
  --work "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/work" \
  --knowwise target/release/knowwise \
  --label knowwise-0.3.0 \
  --out bench/codesearch/results/b0.json
```

One worktree per repository is reused. Each instance is `git checkout` at `base_commit`, then `knowwise up` (incremental) and `knowwise search --no-refresh`. The query is the issue text, cut at 4,000 characters.

The run also ranks the same trees with two baselines:

- a ripgrep-style heuristic: identifier-shaped and backticked terms, files ordered by how many distinct terms match, then by hit count (the same rule as `rg -c -F` per term, restricted to `*.py`)
- file-level BM25 (`k1 = 1.2`, `b = 0.75`) over `*.py`, which should land near the published 61.7 file Acc@5. If it does not, treat the KnowWise number as not comparable to that paper until the harness is fixed.

`--limit 2` scores two instances. `--repo django/django` restricts the set. A crash resumes from `results/<name>.partial.jsonl`.

File Acc@5 of at least 72 on all 274 instances is the only gate. Function Acc@10, the ripgrep comparison, query time, and index size are reported beside it.

## Results

Checked-in summaries:

| file | system |
| --- | --- |
| `results/b0.json` | KnowWise 0.3.0, before the code-search index |
| `results/b3.json` | KnowWise 0.4.0 |
