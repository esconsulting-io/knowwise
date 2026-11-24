#!/usr/bin/env python3
"""Score a results JSONL with the official MADQA metrics (fetched from OxRML/MADQA)."""
from __future__ import annotations

import argparse
import json
import urllib.request
from pathlib import Path

import pandas as pd

HERE = Path(__file__).resolve().parent
RAW = "https://raw.githubusercontent.com/OxRML/MADQA/main/eval/"


def official() -> Path:
    d = HERE / "data" / "official-eval"; d.mkdir(parents=True, exist_ok=True)
    if not (d / "metrics.py").exists():
        (d / "metrics.py").write_bytes(urllib.request.urlopen(RAW + "metrics.py", timeout=60).read())
    return d


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("results", type=Path)
    ap.add_argument("--split", default="dev")
    a = ap.parse_args()
    import sys; sys.path.insert(0, str(official()))
    from metrics import anls_star, citation_f1  # official implementations

    gold = {r["id"]: r for r in pd.read_parquet(HERE / "data" / f"{a.split}.parquet").to_dict("records")}
    rows = []
    for line in a.results.read_text().splitlines():
        r = json.loads(line); g = gold[r["id"]]
        ans = [list(v) for v in g["answer_variants"]]; ev = [dict(e) for e in g["evidence"]]
        s = anls_star(r["answer"], ans)
        cites = [{"document": c["document"], "page": c["page"]} for c in r["citations"] if c.get("document")]
        rows.append({"anls": s, "acc": s >= 0.5, "doc_f1": citation_f1(cites, ev, level="document")["f1"],
                     "page_f1": citation_f1(cites, ev, level="page")["f1"], "steps": len(r["search_history"]),
                     "docs": len({e["document"] for e in ev}), "pages": len({(e["document"], e["page"]) for e in ev}),
                     "domain": g["domain"], "tok": sum(r.get("usage", {}).values())})
    df = pd.DataFrame(rows)
    out = {"n": len(df), "accuracy": df.acc.mean(), "anls_star": df.anls.mean(), "doc_f1": df.doc_f1.mean(),
           "page_f1": df.page_f1.mean(), "mean_steps": df.steps.mean(), "mean_tokens": df.tok.mean()}
    print(json.dumps(out, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
