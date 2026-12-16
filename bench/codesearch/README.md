# Code-search benchmark

SWE-bench Lite issue localization. The metric, the measured table, and the accepted 64.60 file Acc@5 are in [docs/benchmark.md](../../docs/benchmark.md). The acceptance is in [docs/decisions.md](../../docs/decisions.md).

`run.py` does not download data. `fetch.sh` does, and it writes outside the git repo: `/tmp/knowwise-bench` unless `KNOWWISE_BENCH_ROOT` is set. Nothing it creates is committed. The dataset, git mirrors, worktrees, and indexes stay out of this repository. `results/b0.json` and `results/b3.json` are the checked-in summaries.

## What you need

- `curl`, `git`, and Python 3.11 or newer (the standard library only; no third-party packages except one)
- [duckdb](https://pypi.org/project/duckdb/) for `fetch.sh`: `pip install duckdb`
- a KnowWise binary. The scorer shells out to `--knowwise` and does not build one.

The checked-in 0.4.0 numbers come from a release build of this branch with `lto` off and `codegen-units` 8. Accuracy does not depend on that profile. The timings do. The 0.3.0 numbers come from a release build of tag `v0.3.0` with the same profile.

```bash
# this branch, 0.4.0
CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=8 \
  cargo build --release -p knowwise
cp target/release/knowwise bench/codesearch/knowwise-0.4.0

# tag v0.3.0, in another directory, same profile
git clone --branch v0.3.0 --depth 1 https://github.com/esconsulting-io/knowwise.git /tmp/knowwise-v030
(
  cd /tmp/knowwise-v030
  CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=8 \
    cargo build --release -p knowwise
)
cp /tmp/knowwise-v030/target/release/knowwise bench/codesearch/knowwise-0.3.0
```

`knowwise-0.3.0` and `knowwise-0.4.0` in this directory are gitignored.

The v0.3.0 `up` can exit when a background segment merge races the writer. `run.py` deletes that index and retries once with `up --rebuild`. Ranking stays the 0.3.0 ranker. A second failure aborts the instance.

## Fetch

```bash
bench/codesearch/fetch.sh
```

That downloads `czlll/SWE-bench_Lite` (rows whose `edit_functions` is non-empty: 274 instances) and bare partial clones of the twelve repos. Re-running skips a parquet or mirror that is already there.

## Score

One worktree per repository is reused. Each instance is `git checkout --detach` at `base_commit`, then `knowwise up` (incremental, so later instances of the same repo update the previous index) and `knowwise search --no-refresh --limit 200`. The query is the issue text, cut at 4,000 characters. A rerun resumes from the `.partial.jsonl` file next to `--out` (for example, `results/b3.partial.jsonl` for `results/b3.json`).

Resume with the same binary, dataset, and ranking flags. The partial file caches results by instance ID. A new `--label` or a change to `--skip-rg` or `--skip-bm25` leaves those cached rows in place. Use a fresh `--out` and separate `--work` when comparing binaries, datasets, or settings so you start with fresh results and indexes.

The run also ranks the same trees with:

- a ripgrep-style heuristic: identifier-shaped and backticked terms, `*.py` files ordered by how many distinct terms match, then by hit count (the same rule as `rg -c -F` per term). This is not a live `rg` process.
- file-level BM25 (`k1 = 1.2`, `b = 0.75`) over `*.py`, which should land near the published 61.7 file Acc@5. The checked-in results passed `--skip-bm25`, so that column is null. Omit the flag to compute it. If it does not land near 61.7, treat the KnowWise number as not comparable to that paper until the harness is fixed.

Smoke test, two django instances:

```bash
python3 bench/codesearch/run.py \
  --instances "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/data/instances.jsonl" \
  --mirrors "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/mirrors" \
  --work "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/work" \
  --knowwise bench/codesearch/knowwise-0.4.0 \
  --label knowwise-0.4.0 \
  --repo django/django \
  --limit 2 \
  --skip-bm25 \
  --out /tmp/knowwise-codesearch-smoke.json
```

Full 0.4.0 run, the command that regenerates `results/b3.json`:

```bash
python3 bench/codesearch/run.py \
  --instances "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/data/instances.jsonl" \
  --mirrors "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/mirrors" \
  --work "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/work-0.4.0" \
  --knowwise bench/codesearch/knowwise-0.4.0 \
  --label knowwise-0.4.0 \
  --skip-bm25 \
  --out bench/codesearch/results/b3.json
```

Full 0.3.0 run, the command that regenerates `results/b0.json`. Use a separate `--work` directory so the two binaries do not share an index.

```bash
python3 bench/codesearch/run.py \
  --instances "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/data/instances.jsonl" \
  --mirrors "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/mirrors" \
  --work "${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}/work-0.3.0" \
  --knowwise bench/codesearch/knowwise-0.3.0 \
  --label knowwise-0.3.0 \
  --skip-bm25 \
  --out bench/codesearch/results/b0.json
```

`--repo owner/name` can be repeated. `--skip-rg` skips the heuristic. The full run indexes twelve repositories across 274 commits. It is a long run.

## Checked-in results

From the 2026-12-09 run (274 instances). File Acc@5 for 0.4.0 is 64.60. The original target of 72 was missed and accepted that day.

| file | system | file Acc@5 | function Acc@10 |
| --- | --- | --- | --- |
| `results/b0.json` | KnowWise 0.3.0 | 46.35 | 21.53 |
| `results/b3.json` | KnowWise 0.4.0 | 64.60 | 39.78 |

The same run's ripgrep heuristic scored 44.16 file Acc@5. Both files have `"bm25_file_acc5": null`.
