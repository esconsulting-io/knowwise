"""Clause-extraction metrics from Preda (2026).

A. Preda, "LLM-Orchestrated Iterative Retrieval for Contract Clause
Extraction: A Controlled Study on CUAD", Master's thesis, Delft University
of Technology, 2026.
https://resolver.tudelft.nl/uuid:1cca8afa-7aae-425c-9d06-ce98dce177b9

The formulas follow that thesis, section 2.6, and the public implementation
in https://github.com/AsthenicDog390/master_thesis_public (`common.py`,
`01_prepare.py`, `06_evaluate.py`).

Exact Match is a presence verdict. A present clause is correct when the
extractor returns a true verdict and at least one span. An absent clause is
correct when the verdict is false and the span list is empty. The span text
is not compared. Token-level F1 and ROUGE-L are means over present clauses
only. Spans on each side are concatenated. Tokens are ``\\w+`` runs,
lowercased. F1 uses multiset overlap. ROUGE-L uses the longest common
subsequence of that token sequence.

KnowWise search does not emit these fields. Pass the spans produced by an
extractor (see ``llm_extract.py``). A non-empty span list is the true
verdict, and an empty list is the false verdict.

Labels are the thesis filter on ``master_clauses.csv``: the 38 categories
below, answers containing ``[`` dropped, and spans shorter than 10 characters
dropped. Restricting to official CUAD test titles is the caller’s choice.
"""

from __future__ import annotations

import ast
import csv
import re
from collections import Counter
from pathlib import Path

# 01_prepare.py CATEGORIES. Document Name, Parties, and Agreement Date are
# not in the thesis label set.
CATEGORIES: tuple[str, ...] = (
    "Effective Date",
    "Expiration Date",
    "Renewal Term",
    "Notice Period To Terminate Renewal",
    "Governing Law",
    "Most Favored Nation",
    "Competitive Restriction Exception",
    "Non-Compete",
    "Exclusivity",
    "No-Solicit Of Customers",
    "No-Solicit Of Employees",
    "Non-Disparagement",
    "Termination For Convenience",
    "Rofr/Rofo/Rofn",
    "Change Of Control",
    "Anti-Assignment",
    "Revenue/Profit Sharing",
    "Price Restrictions",
    "Minimum Commitment",
    "Volume Restriction",
    "Ip Ownership Assignment",
    "Joint Ip Ownership",
    "License Grant",
    "Non-Transferable License",
    "Affiliate License-Licensor",
    "Affiliate License-Licensee",
    "Unlimited/All-You-Can-Eat-License",
    "Irrevocable Or Perpetual License",
    "Source Code Escrow",
    "Post-Termination Services",
    "Audit Rights",
    "Uncapped Liability",
    "Cap On Liability",
    "Liquidated Damages",
    "Warranty Duration",
    "Insurance",
    "Covenant Not To Sue",
    "Third Party Beneficiary",
)

_REDACTED = re.compile(r"\[")
_MIN_SPAN = 10


def tokenize(text: str) -> list[str]:
    return re.findall(r"\w+", text.lower())


def _as_spans(value: list[str] | str | None) -> list[str]:
    if value is None:
        return []
    if isinstance(value, str):
        return [value] if value else []
    return [span for span in value if span]


def token_f1(pred: list[str] | str | None, gold: list[str] | str | None) -> float:
    pred_spans = _as_spans(pred)
    gold_spans = _as_spans(gold)
    if not pred_spans and not gold_spans:
        return 1.0
    if not pred_spans or not gold_spans:
        return 0.0
    pred_tokens = tokenize(" ".join(pred_spans))
    gold_tokens = tokenize(" ".join(gold_spans))
    if not pred_tokens and not gold_tokens:
        return 1.0
    if not pred_tokens or not gold_tokens:
        return 0.0
    pred_counts = Counter(pred_tokens)
    gold_counts = Counter(gold_tokens)
    common = sum((pred_counts & gold_counts).values())
    precision = common / len(pred_tokens)
    recall = common / len(gold_tokens)
    return 2 * precision * recall / (precision + recall) if precision + recall else 0.0


def _lcs_len(left: list[str], right: list[str]) -> int:
    """Length of the longest common subsequence. Same recurrence as the thesis code."""
    prev = [0] * (len(right) + 1)
    for token in left:
        current = [0]
        for j, other in enumerate(right):
            if token == other:
                current.append(prev[j] + 1)
            else:
                current.append(max(current[-1], prev[j + 1]))
        prev = current
    return prev[-1]


def rouge_l(pred: list[str] | str | None, gold: list[str] | str | None) -> float:
    pred_spans = _as_spans(pred)
    gold_spans = _as_spans(gold)
    if not pred_spans and not gold_spans:
        return 1.0
    if not pred_spans or not gold_spans:
        return 0.0
    pred_tokens = tokenize(" ".join(pred_spans))
    gold_tokens = tokenize(" ".join(gold_spans))
    if not pred_tokens and not gold_tokens:
        return 1.0
    if not pred_tokens or not gold_tokens:
        return 0.0
    common = _lcs_len(pred_tokens, gold_tokens)
    precision = common / len(pred_tokens)
    recall = common / len(gold_tokens)
    return 2 * precision * recall / (precision + recall) if precision + recall else 0.0


def exact_match(gt_answer: bool, pred_answer: bool, pred_spans: list[str] | None) -> int:
    spans = _as_spans(pred_spans)
    if gt_answer:
        return int(bool(pred_answer) and bool(spans))
    return int(not bool(pred_answer) and not spans)


def _valid_answer(answer: str) -> bool:
    return bool(answer) and _REDACTED.search(answer) is None


def _parse_clauses(raw: str, min_len: int = _MIN_SPAN) -> list[str]:
    raw = raw.strip()
    if not raw or raw == "[]":
        return []
    try:
        value = ast.literal_eval(raw)
    except (ValueError, SyntaxError):
        return [raw] if len(raw) >= min_len else []
    if isinstance(value, list):
        return [str(item).strip() for item in value if len(str(item).strip()) >= min_len]
    text = str(value).strip()
    return [text] if len(text) >= min_len else []


def load_pairs(csv_path: Path, test_titles: set[str] | None = None) -> list[dict]:
    """Thesis question rows from ``master_clauses.csv``.

    ``test_titles`` keeps contracts whose filename stem is in that set, which
    is how the reported KnowWise numbers stay on the official test split.
    """
    pairs: list[dict] = []
    with csv_path.open(encoding="utf-8", newline="") as handle:
        reader = csv.reader(handle)
        headers = next(reader)
        index = {header.strip(): i for i, header in enumerate(headers)}

        def cell(row: list[str], column: str) -> str:
            i = index.get(column)
            if i is None or i >= len(row):
                return ""
            return row[i].strip()

        for row in reader:
            if not row:
                continue
            filename = cell(row, "Filename")
            stem = Path(filename).stem.strip()
            if test_titles is not None and stem not in test_titles:
                continue
            for category in CATEGORIES:
                answer_col = category + "-Answer"
                if answer_col not in index:
                    answer_col = category + "- Answer"
                if not _valid_answer(cell(row, answer_col)):
                    continue
                spans = _parse_clauses(cell(row, category))
                pairs.append(
                    {
                        "stem": stem,
                        "category": category,
                        "gt_answer": bool(spans),
                        "gt_spans": spans,
                    }
                )
    return pairs


def test_titles_from_squad(test_json: Path) -> set[str]:
    import json

    data = json.loads(test_json.read_text())
    return {contract["title"].strip() for contract in data["data"]}


def split_question_id(question_id: str) -> tuple[str, str]:
    for category in CATEGORIES:
        suffix = "__" + category
        if question_id.endswith(suffix):
            return question_id[: -len(suffix)], category
    title, category = question_id.split("__", 1)
    return title, category


def predictions_from_rows(rows: list[dict]) -> dict[tuple[str, str], list[str]]:
    """Map ``(contract stem, category)`` to the extractor's non-empty spans."""
    found: dict[tuple[str, str], list[str]] = {}
    for row in rows:
        question_id = row.get("id")
        if not isinstance(question_id, str) or "__" not in question_id:
            continue
        raw = row.get("predictions")
        if raw is None:
            raw = row.get("pred_spans") or []
        spans: list[str] = []
        for item in raw:
            if isinstance(item, str):
                text = item.strip()
            elif isinstance(item, dict):
                text = item.get("text") if isinstance(item.get("text"), str) else ""
                text = text.strip()
            else:
                continue
            if text:
                spans.append(text)
        found[split_question_id(question_id)] = spans
    return found


def load_predictions(path: Path) -> dict[tuple[str, str], list[str]]:
    import json

    if path.suffix == ".jsonl":
        rows = []
        for line in path.read_text().splitlines():
            if line.strip():
                rows.append(json.loads(line))
        return predictions_from_rows(rows)
    data = json.loads(path.read_text())
    if isinstance(data, list):
        return predictions_from_rows(data)
    if isinstance(data, dict):
        # nbest_predictions: question id -> [{text, probability}, ...]
        rows = [{"id": question_id, "predictions": preds} for question_id, preds in data.items()]
        return predictions_from_rows(rows)
    raise ValueError(f"{path} is not a prediction jsonl, list, or nbest object")


def _mean(values: list[float]) -> float | None:
    if not values:
        return None
    return sum(values) / len(values)


def score(pairs: list[dict], predictions: dict[tuple[str, str], list[str]]) -> dict:
    """Means over the pairs that have a prediction. Missing ids are counted and skipped."""
    em_all: list[float] = []
    em_present: list[float] = []
    em_absent: list[float] = []
    f1_values: list[float] = []
    rouge_values: list[float] = []
    missing = 0
    for pair in pairs:
        key = (pair["stem"], pair["category"])
        if key not in predictions:
            missing += 1
            continue
        spans = predictions[key]
        matched = exact_match(pair["gt_answer"], bool(spans), spans)
        em_all.append(matched)
        if pair["gt_answer"]:
            em_present.append(matched)
            f1_values.append(token_f1(spans, pair["gt_spans"]))
            rouge_values.append(rouge_l(spans, pair["gt_spans"]))
        else:
            em_absent.append(matched)
    return {
        "n_pairs": len(pairs),
        "n_scored": len(em_all),
        "n_missing_predictions": missing,
        "n_present": len(em_present),
        "n_absent": len(em_absent),
        "exact_match": _mean(em_all),
        "exact_match_present": _mean(em_present),
        "exact_match_absent": _mean(em_absent),
        "token_f1": _mean(f1_values),
        "rouge_l": _mean(rouge_values),
        "citation": "https://resolver.tudelft.nl/uuid:1cca8afa-7aae-425c-9d06-ce98dce177b9",
    }


def self_test() -> None:
    """Check the metric definitions and the label filter on a tiny CSV."""
    assert exact_match(True, True, ["clause"]) == 1
    assert exact_match(True, True, []) == 0
    assert exact_match(True, False, ["clause"]) == 0
    assert exact_match(False, False, []) == 1
    assert exact_match(False, False, ["clause"]) == 0
    assert exact_match(False, True, []) == 0

    assert token_f1(["alpha beta"], ["alpha beta"]) == 1.0
    assert token_f1([], ["alpha"]) == 0.0
    assert token_f1(["the governing law is delaware"], ["governing law of delaware"]) == (
        2 * (3 / 5) * (3 / 4) / ((3 / 5) + (3 / 4))
    )
    # Same words, reversed order: F1 stays 1, ROUGE-L keeps only one token.
    assert token_f1(["a b c"], ["c b a"]) == 1.0
    assert rouge_l(["a b c"], ["c b a"]) == 2 * (1 / 3) * (1 / 3) / ((1 / 3) + (1 / 3))
    assert rouge_l(["a b c"], ["a x c"]) == 2 * (2 / 3) * (2 / 3) / ((2 / 3) + (2 / 3))

    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "master_clauses.csv"
        headers = ["Filename", "Governing Law", "Governing Law-Answer", "Insurance", "Insurance-Answer"]
        rows = [
            ["KeepCo.pdf", "['Delaware law applies here']", "Delaware", "[]", "no"],
            ["DropCo.pdf", "['short']", "short", "['[***] redacted clause text']", "[***]"],
            ["Other.pdf", "['This governing law is long enough']", "yes", "[]", "no"],
        ]
        with path.open("w", newline="") as handle:
            writer = csv.writer(handle)
            writer.writerow(headers)
            writer.writerows(rows)
        # The real loader walks all 38 categories. A header that lacks the
        # other answer columns makes those cells empty, so they are skipped.
        pairs = load_pairs(path, {"KeepCo"})
        assert len(pairs) == 2, pairs
        by_cat = {pair["category"]: pair for pair in pairs}
        assert by_cat["Governing Law"]["gt_answer"] is True
        assert by_cat["Governing Law"]["gt_spans"] == ["Delaware law applies here"]
        assert by_cat["Insurance"]["gt_answer"] is False
        # "short" is a real answer whose only span is under 10 characters, so
        # the thesis keeps the question and labels the clause absent. The
        # bracketed Insurance answer is dropped entirely.
        dropped = load_pairs(path, {"DropCo"})
        assert len(dropped) == 1, dropped
        assert dropped[0]["category"] == "Governing Law"
        assert dropped[0]["gt_answer"] is False
        assert len(load_pairs(path, None)) == 5

    print("thesis_metrics self-test ok")


if __name__ == "__main__":
    self_test()
