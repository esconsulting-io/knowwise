# MADQA agentic harness

This is optional research tooling. It is not needed to build, test, or use KnowWise. Running it calls a paid model API (OpenRouter) and downloads the dataset from Hugging Face, so you need your own tokens for both.

Runs [OxRML/MADQA](https://huggingface.co/datasets/OxRML/MADQA) with KnowWise as the retrieval layer and `thinkingmachines/inkling-small` (through OpenRouter) as the model.

| File | Job |
| --- | --- |
| `download.py` | Questions and document links from Hugging Face (`HUGGINGFACE_TOKEN`); `--pdfs` also fetches the PDFs, one at a time, resumable |
| `kw.py` | `knowwise up`, `search`, `cat` |
| `agent.py` | Tool-calling loop: `search`, `read_page`, `answer`. Text only. T = 10 rounds, k = 5 hits |
| `run.py` | Indexes the corpus and runs a split to JSONL. Resumable |
| `score.py` | ANLS\* accuracy, document and page F1 with the official `metrics.py` |

```bash
cargo build --release
export OPENROUTER_API_TOKEN=... HUGGINGFACE_TOKEN=...
python3 bench/madqa/download.py --split dev --pdfs
python3 bench/madqa/run.py --split dev --out bench/madqa/runs/dev.jsonl
python3 bench/madqa/score.py bench/madqa/runs/dev.jsonl
```

Only train and dev carry answers, so dev (200 questions) is the split to score. The corpus is the 800-PDF collection; the questions are asked against all of it.

`score.py` reports the non-semantic metrics. The official LLM-judge accuracy needs `GOOGLE_API_KEY` and is not computed here, so numbers are not directly comparable to the leaderboard's semantic accuracy.

## Results on `dev`

One run of `dev` with the default settings (`thinkingmachines/inkling-small`, temperature 0, T = 10, k = 5, text only).

The corpus is 799 PDFs. KnowWise indexed 615 of them (20,539 chunks). It skipped 180 that were scanned or had no text layer (KnowWise does no OCR), and 4 were corrupt. The run finished with no errors.

| subset | questions | Doc F1 | Page F1 |
| --- | --- | --- | --- |
| all `dev` | 200 | 0.401 | 0.338 |
| evidence in text-layer PDFs | 140 | 0.568 | 0.483 |
| text-layer, the model returned citations | 82 | 0.970 | 0.824 |

Retrieval on the 140 text-layer questions, counted from the pages the agent opened with `read_page`: a gold evidence document was opened in 124 (88.6%) and a gold evidence page in 111 (79.3%).

### Reading these numbers

- 60 of the 200 questions have their evidence in scanned PDFs, which KnowWise cannot read. They score zero, and they pull down the "all `dev`" row.
- In 58 of the 140 text-layer questions the model never called `answer`, either because it replied in plain text or because it reached the step limit. These have no citations. The third row leaves them out, so it measures citation quality when the agent finishes, not end-to-end accuracy.
- The MADQA paper reports its baselines on the `test` split, which has no public answers. These are `dev` numbers with a different model, so they are not directly comparable to the paper or to the leaderboard.
- This is a single run, so expect some variance between runs.
