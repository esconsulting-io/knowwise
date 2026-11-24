#!/usr/bin/env python3
"""Index a corpus and run one MADQA variant.

Dry-run uses fixtures/corpus and a fake model. It does not download MADQA and
does not call an API.
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from agent import PAPER_K, SEARCH_ROUNDS, FakeModel, run_variant_a, run_variant_b, run_variant_c
from knowwise_search import find_binary
from manifest import write_manifest
from score import load_jsonl, page_recall

PROMPT = (
    "Answer from the retrieved pages. Cite a file and a page. "
    "Search with keywords only: no boolean operators, quotes, or wildcards."
)


def index_corpus(binary: str, root: Path) -> None:
    proc = subprocess.run(
        [binary, "--format", "json", "up", str(root)],
        check=False,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise SystemExit(proc.stderr.strip() or proc.stdout.strip())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--variant", required=True, choices=["A", "B", "C"])
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--split", default="dev")
    parser.add_argument("--corpus", type=Path)
    parser.add_argument("--questions", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--official-repo", type=Path)
    parser.add_argument("--k", type=int, default=PAPER_K)
    args = parser.parse_args()

    here = Path(__file__).resolve().parent
    if args.dry_run and args.variant == "C":
        info = run_variant_c(args.official_repo)
        print(info["message"])
        return 0
    if args.variant == "C":
        info = run_variant_c(args.official_repo)
        print(info["message"])
        return 0 if info.get("skipped") is False else 2

    binary = find_binary()
    if args.dry_run:
        questions = here / "fixtures" / "questions.jsonl"
        source = here.parents[1] / "fixtures" / "corpus"
        out = args.out or Path(tempfile.mkdtemp(prefix="knowwise-madqa-")) / "results.jsonl"
    else:
        if args.corpus is None or args.questions is None or args.out is None:
            print("A real run needs --corpus, --questions, and --out.", file=sys.stderr)
            return 2
        questions = args.questions
        source = args.corpus
        out = args.out

    work = Path(tempfile.mkdtemp(prefix="knowwise-madqa-corpus-"))
    model = FakeModel()
    rows = []
    try:
        shutil.copytree(source, work, dirs_exist_ok=True, symlinks=True)
        index_corpus(binary, work)
        for item in load_jsonl(questions):
            if args.variant == "A":
                produced = run_variant_a(work, item["question"], model, args.k)
            else:
                produced = run_variant_b(work, item["question"], model, args.k)
            rows.append(
                {
                    "id": item["id"],
                    "question": item["question"],
                    "answer": produced["answer"],
                    "citations": produced["citations"],
                    "search_history": produced["search_history"],
                }
            )
    finally:
        # The working copy and its index are scratch; the results file is kept.
        shutil.rmtree(work, ignore_errors=True)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("".join(json.dumps(row) + "\n" for row in rows))
    write_manifest(
        out.with_suffix(".manifest.json"),
        binary,
        args.variant,
        model.name,
        PROMPT,
        k=args.k,
        rounds=SEARCH_ROUNDS,
    )
    recall = page_recall(rows, load_jsonl(questions))
    print(json.dumps({"variant": args.variant, "page_recall": recall, "results": str(out)}))
    if args.dry_run and recall < 1.0:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
