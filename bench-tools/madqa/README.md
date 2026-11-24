# MADQA agentic harness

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
python3 bench-tools/madqa/download.py --split dev --pdfs
python3 bench-tools/madqa/run.py --split dev --out bench-tools/madqa/runs/dev.jsonl
python3 bench-tools/madqa/score.py bench-tools/madqa/runs/dev.jsonl
```

Only train and dev carry answers, so dev (200 questions) is the split to score. The corpus is the 800-PDF collection; the questions are asked against all of it.

`score.py` reports the non-semantic metrics. The official LLM-judge accuracy needs `GOOGLE_API_KEY` and is not computed here, so numbers are not directly comparable to the leaderboard's semantic accuracy.

`bench/madqa/` is the earlier dry-run scaffold with a fake model. This directory is the real-model harness.
