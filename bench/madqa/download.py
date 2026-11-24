#!/usr/bin/env python3
"""Fetch MADQA questions and document links from Hugging Face; optionally the PDFs.

Needs HUGGINGFACE_TOKEN (the dataset is gated). MADQA is CC BY-NC 4.0 and the PDFs are
under the DocumentCloud terms. PDFs are fetched slowly, one at a time, and are resumable.
"""
from __future__ import annotations

import argparse
import os
import time
from pathlib import Path

import pandas as pd
import requests

BASE = "https://huggingface.co/datasets/OxRML/MADQA/resolve/main/"
HERE = Path(__file__).resolve().parent


def hf(path: str, dest: Path) -> None:
    r = requests.get(BASE + path, headers={"Authorization": "Bearer " + os.environ["HUGGINGFACE_TOKEN"]}, timeout=60)
    r.raise_for_status()
    dest.write_bytes(r.content)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--split", default="dev")
    ap.add_argument("--pdfs", action="store_true", help="also download PDFs (all 800 unless --dev-docs-only)")
    ap.add_argument("--dev-docs-only", action="store_true")
    ap.add_argument("--delay", type=float, default=1.0)
    a = ap.parse_args()
    d = HERE / "data"; (d / "pdfs").mkdir(parents=True, exist_ok=True)
    hf(f"data/{a.split}-00000-of-00001.parquet", d / f"{a.split}.parquet")
    hf("data/documents/document_urls-00000-of-00001.parquet", d / "document_urls.parquet")
    if not a.pdfs:
        return 0
    urls = dict(pd.read_parquet(d / "document_urls.parquet").itertuples(index=False))
    if a.dev_docs_only:
        q = pd.read_parquet(d / f"{a.split}.parquet")
        keep = {e["document"] for ev in q.evidence for e in ev}
        urls = {k: v for k, v in urls.items() if k in keep}
    for i, (name, url) in enumerate(urls.items(), 1):
        out = d / "pdfs" / name
        if out.exists():
            continue
        r = requests.get(url, timeout=120)
        if r.status_code != 200 or not r.content.startswith(b"%PDF"):
            print(f"FAILED {name}: HTTP {r.status_code}"); continue
        out.write_bytes(r.content); print(f"{i}/{len(urls)} {name}"); time.sleep(a.delay)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
