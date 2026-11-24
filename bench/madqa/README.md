# MADQA harness

This directory is the runner. It does not download the corpus and it does not call a model unless you ask it to.

MADQA (OxRML/MADQA, paper defaults **T = 10**, **k = 5**) is a document-QA set: 2,250 questions over 800 DocumentCloud PDFs, splits train 1,550 / dev 200 / test 500 (hidden). The dataset is CC BY-NC 4.0. The PDFs stay under the DocumentCloud terms. The official evaluation code is Apache-2.0 at commit `978fa76`. The Hugging Face revision pinned here is `ac23a32`. The official agent CLI defaults are T = 5 and k = 3; this harness uses the paper values and writes them into the run manifest. Treat that difference as unresolved until a run is compared with the paper.

## Dry run (no network, no API key)

```bash
python3 bench/madqa/run.py --dry-run --variant A
```

That copies `fixtures/corpus`, indexes it with the local `knowwise` binary, answers one canned question with a deterministic stand-in for the model, and scores page recall. Variants `B` and `C` have the same flag. `C` does not launch the official baseline in a dry run.

## A real run, later

```bash
python3 bench/madqa/download.py --split dev --i-understand-the-license
python3 bench/madqa/run.py --variant A --split dev --corpus bench/madqa/data --out bench/madqa/runs/dev-a.jsonl
python3 bench/madqa/run.py --variant B --split dev --corpus bench/madqa/data --out bench/madqa/runs/dev-b.jsonl
python3 bench/madqa/run.py --variant C --split dev --official-repo /path/to/MADQA
```

`download.py` refuses to run without `--i-understand-the-license`. It loads `OxRML/MADQA` through Hugging Face `datasets` at revision `ac23a32` and does not vendor the PDFs.

Variant A is a text agent. It may call `knowwise search` and `knowwise cat` (or the MCP tools). The tool description is keyword-only.

Variant B is a drop-in `search(query, top_k)` that returns `{file, page_number, total_pages}` so it can sit where the official Whoosh engine sits. Page images still go out through the official agent code when you run that code yourself.

Variant C invokes the official baseline when `--official-repo` points at a checkout and the keys that checkout expects are set. Otherwise it prints what is missing and exits 2. A dry run skips it.

Official scoring, when you have the checkout and a network:

```bash
python eval/evaluate.py results.jsonl --split dev --by-category --by-domain --json
```

`--semantic` needs `GOOGLE_API_KEY`. The local scorer in this directory only computes page recall against a gold JSONL. Pass `--official` to `score.py` when you want the checkout's `eval/evaluate.py`.

Each run writes a manifest next to the JSONL. It records the MADQA commit, the dataset revision, the KnowWise version, the model name, T, k, temperature, and the prompt text.
