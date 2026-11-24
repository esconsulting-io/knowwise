#!/usr/bin/env python3
"""Run the agent over a MADQA split. Output is JSONL for the official evaluate.py."""
from __future__ import annotations

import argparse
import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pandas as pd

import agent
import kw

HERE = Path(__file__).resolve().parent


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--split", default="dev")
    ap.add_argument("--corpus", type=Path, default=HERE / "data" / "pdfs")
    ap.add_argument("--questions", type=Path)
    ap.add_argument("--model", default="thinkingmachines/inkling-small")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--limit", type=int)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--T", type=int, default=10)
    ap.add_argument("--k", type=int, default=5)
    ap.add_argument("--no-index", action="store_true")
    a = ap.parse_args()

    qs = pd.read_parquet(a.questions or HERE / "data" / f"{a.split}.parquet").to_dict("records")[: a.limit]
    if not a.no_index:
        print("indexing", a.corpus, flush=True)
        kw.index(a.corpus)
    done = {}
    if a.out.exists():
        done = {json.loads(l)["id"]: l for l in a.out.read_text().splitlines() if l.strip()}
    todo = [q for q in qs if q["id"] not in done]
    a.out.parent.mkdir(parents=True, exist_ok=True)

    def work(q):
        try:
            r = agent.run_question(a.corpus, q["question"], a.model, a.T, a.k)
        except Exception as e:  # keep the run going; the row scores zero
            r = {"answer": "", "citations": [], "search_history": [], "error": repr(e)}
        return {"id": q["id"], "question": q["question"], **r}

    with open(a.out, "a") as f, ThreadPoolExecutor(a.workers) as ex:
        for i, row in enumerate(ex.map(work, todo), 1):
            f.write(json.dumps(row) + "\n"); f.flush()
            print(f"{i}/{len(todo)} {row['id']} -> {row['answer'][:60]!r}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
