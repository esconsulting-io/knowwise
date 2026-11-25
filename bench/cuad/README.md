# CUAD

Two different scores live here. They answer different questions.

| script | what it measures |
| --- | --- |
| `eval_retrieval.py` | KnowWise alone. Span recall@k: a gold span counts as found when a word window inside some top-k chunk has Jaccard ≥ 0.5 with the span. |
| `llm_extract.py` | KnowWise retrieval, then an OpenRouter model that must quote a span from the retrieved passages. Official CUAD AUPR and precision at 80% and 90% recall, matching [TheAtticusProject/cuad](https://github.com/TheAtticusProject/cuad) `evaluate.py`. |
| `score_thesis.py` | The same extracted spans, scored the way Preda (2026) scores clause extraction: Exact Match, token-level F1, and ROUGE-L. |

KnowWise search returns passages and BM25 scores. Exact Match, token F1, and ROUGE-L are computed from an extractor's present-or-absent verdict and its quoted spans, which is what `llm_extract.py` writes.

## Preda (2026) metrics

A. Preda, *LLM-Orchestrated Iterative Retrieval for Contract Clause Extraction: A Controlled Study on CUAD*, Master's thesis, Delft University of Technology, 2026. [https://resolver.tudelft.nl/uuid:1cca8afa-7aae-425c-9d06-ce98dce177b9](https://resolver.tudelft.nl/uuid:1cca8afa-7aae-425c-9d06-ce98dce177b9). The metric code this harness follows is [AsthenicDog390/master_thesis_public](https://github.com/AsthenicDog390/master_thesis_public).

Exact Match is the presence verdict. A present clause is correct when the extractor returns at least one span. An absent clause is correct when it returns none. The wording of the span is not part of Exact Match. Token F1 and ROUGE-L compare the concatenated spans with the gold spans, and only on clauses that are present. Labels are the thesis filter on `master_clauses.csv`: 38 categories, answers containing `[` dropped, spans shorter than 10 characters dropped.

Check the metric functions without the dataset:

```bash
python3 bench/cuad/score_thesis.py --self-test
```

## Reproduce the reported run

The numbers in the repository README are KnowWise plus `z-ai/glm-5.3-flash`, one search per question, on the official 102-contract test split.

```bash
cargo build --release
export OPENROUTER_API_TOKEN=...
python3 bench/cuad/llm_extract.py \
  --test-json /path/to/cuad/data/test.json \
  --pdf-root /path/to/CUAD_v1/full_contract_pdf \
  --clauses-csv /path/to/CUAD_v1/master_clauses.csv \
  --work /tmp/cuad-llm \
  --knowwise ./target/release/knowwise \
  --page-overlap 0 \
  --retrieve-k 8 \
  --model z-ai/glm-5.3-flash \
  --out /tmp/cuad-llm/summary.json
```

`llm_extract.py` writes `llm.jsonl` under `--work` and, when `--clauses-csv` is set, puts the Preda metrics on `summary.json` next to the official AUPR. The run is resumable: question ids already in `llm.jsonl` are skipped.

To rescore a finished jsonl without calling the model again:

```bash
python3 bench/cuad/score_thesis.py \
  --clauses-csv /path/to/CUAD_v1/master_clauses.csv \
  --test-json /path/to/cuad/data/test.json \
  --predictions /tmp/cuad-llm/llm.jsonl \
  --out /tmp/cuad-llm/thesis.json
```

`--test-json` keeps contracts whose filename stem is an official test title. That is the 3,460-question slice in the README (855 present, 2,605 absent). Omit it to score every contract left after the thesis filter.

CUAD v1 is the Zenodo release [4595826](https://zenodo.org/records/4595826). `test.json` is the test split shipped with [TheAtticusProject/cuad](https://github.com/TheAtticusProject/cuad). This harness does not download either one.

## Retrieval only

```bash
python3 bench/cuad/eval_retrieval.py \
  --test-json /path/to/cuad/data/test.json \
  --pdf-root /path/to/CUAD_v1/full_contract_pdf \
  --work /tmp/cuad-retrieval \
  --knowwise ./target/release/knowwise \
  --page-overlap 0 \
  --out /tmp/cuad-retrieval/retrieval.json
```

That file is span recall at 1, 5, 10, and 20. It is not an input to `score_thesis.py`.
