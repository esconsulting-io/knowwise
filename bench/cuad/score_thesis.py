#!/usr/bin/env python3
"""Score extractor spans with the Preda (2026) CUAD metrics.

Reads ``master_clauses.csv``, keeps the thesis label filter, and optionally
restricts to the official CUAD test contracts. Predictions are an
``llm_extract.py`` jsonl file or an nbest JSON object. A question with at
least one non-empty span is a present verdict.

    python3 bench/cuad/score_thesis.py --self-test
    python3 bench/cuad/score_thesis.py \\
        --clauses-csv CUAD_v1/master_clauses.csv \\
        --test-json cuad/data/test.json \\
        --predictions work/llm.jsonl \\
        --out work/thesis.json

The reported KnowWise + GLM 5.3 Flash numbers are this command on the
102-contract test split, with predictions from ``llm_extract.py`` run at
``--page-overlap 0 --retrieve-k 8``.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import thesis_metrics as tm  # noqa: E402


def _round(value: float | None, digits: int) -> float | None:
    if value is None:
        return None
    return round(value, digits)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true", help="Check the metric definitions and exit.")
    ap.add_argument("--clauses-csv", type=Path, help="CUAD master_clauses.csv")
    ap.add_argument("--test-json", type=Path, help="Official CUAD test.json. Omit to score every contract in the CSV.")
    ap.add_argument("--predictions", type=Path, help="llm.jsonl from llm_extract.py, or an nbest JSON object.")
    ap.add_argument("--out", type=Path, help="Where to write the metric JSON. Printed either way.")
    args = ap.parse_args()
    if args.self_test:
        tm.self_test()
        return 0
    if not args.clauses_csv or not args.predictions:
        raise SystemExit("--clauses-csv and --predictions are required (or pass --self-test)")

    titles = tm.test_titles_from_squad(args.test_json) if args.test_json else None
    pairs = tm.load_pairs(args.clauses_csv, titles)
    predictions = tm.load_predictions(args.predictions)
    metrics = tm.score(pairs, predictions)
    metrics["clauses_csv"] = str(args.clauses_csv)
    metrics["test_json"] = str(args.test_json) if args.test_json else None
    metrics["predictions"] = str(args.predictions)
    metrics["rounded_3dp"] = {
        key: _round(metrics[key], 3)
        for key in (
            "exact_match",
            "exact_match_present",
            "exact_match_absent",
            "token_f1",
            "rouge_l",
        )
    }
    text = json.dumps(metrics, indent=2) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text)
    print(text, end="")
    if metrics["n_missing_predictions"]:
        print(
            f"{metrics['n_missing_predictions']} thesis questions had no prediction and were skipped",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
