#!/usr/bin/env python3
"""Page recall against a local gold file, plus an optional official scorer."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path


def load_jsonl(path: Path) -> list[dict]:
    rows = []
    for line in path.read_text().splitlines():
        line = line.strip()
        if line:
            rows.append(json.loads(line))
    return rows


def cited_page(cite: dict) -> int | None:
    """The cited page, or None. `page` wins over `page_number`, and 0 is a page
    value, not a missing one."""
    for key in ("page", "page_number"):
        value = cite.get(key)
        if value is None:
            continue
        try:
            return int(value)
        except (TypeError, ValueError):
            return None
    return None


def citation_hits(result: dict, gold: dict) -> bool:
    want_file = gold.get("file") or gold.get("document")
    want_page = int(gold["page"])
    for cite in result.get("citations") or []:
        got_file = cite.get("file") or cite.get("document")
        if got_file == want_file and cited_page(cite) == want_page:
            return True
    return False


def page_recall(results: list[dict], gold: list[dict]) -> float:
    if not gold:
        return 0.0
    by_id = {row["id"]: row for row in results}
    hits = 0
    for item in gold:
        result = by_id.get(item["id"])
        if result and citation_hits(result, item):
            hits += 1
    return hits / len(gold)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("--gold", type=Path, required=True)
    parser.add_argument("--official", action="store_true")
    parser.add_argument("--official-repo", type=Path)
    parser.add_argument("--split", default="dev")
    args = parser.parse_args()
    if args.official:
        repo = args.official_repo
        script = repo / "eval" / "evaluate.py" if repo else None
        if script is None or not script.is_file():
            print("official scorer needs --official-repo with eval/evaluate.py", file=sys.stderr)
            return 2
        command = [
            sys.executable,
            str(script),
            str(args.results),
            "--split",
            args.split,
            "--by-category",
            "--by-domain",
            "--json",
        ]
        return subprocess.call(command)
    recall = page_recall(load_jsonl(args.results), load_jsonl(args.gold))
    print(json.dumps({"page_recall": recall}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
