#!/usr/bin/env python3
"""Retrieval-only CUAD check against a KnowWise index.

The MADQA harness (bench/madqa) reads OxRML parquet, calls an OpenRouter model,
and scores citation F1. It cannot take CUAD. Official CUAD scoring
(TheAtticusProject/cuad evaluate.py) is AUPR and precision at 80%/90% recall
over ranked span predictions. KnowWise returns BM25 passages, not spans and
not probabilities, so this script reports retrieval recall only.

What it does
------------
1. Resolve each test contract title to one PDF under --pdf-root (case-insensitive
   stem match, ".pdf" or ".PDF").
2. Hardlink those PDFs into a flat folder and run `knowwise up`.
3. For every question, search that PDF only. The query is the clause category
   plus the "Details:" sentence. The shared "Highlight the parts..." boilerplate
   is removed so it does not dominate BM25 (stopwords are kept by the index).
4. A gold span is found at k when some top-k chunk contains a contiguous word
   window, of the same token count as the span, whose word-set Jaccard with the
   span is >= 0.5.

Jaccard follows evaluate.py: drop ".", ",", ";", ":", lowercase, turn "/" into
a space, then take the set of words. This script also treats any whitespace,
including newlines, as a word boundary. evaluate.py splits only on " " and
would glue words around newlines; 72 test spans contain newlines, and PDF
extraction inserts its own line breaks. The exact evaluate.py function applied
to the whole chunk (no window) is reported separately as strict_chunk_jaccard.

Also reported, and not the primary number:
- gold-word coverage: at least half of the gold word-set occurs somewhere in
  the top-k chunks (a span can be split across pages; chunks do not cross pages)
- strict chunk Jaccard, plus the evaluate.py "Parties" exception (raw gold
  string is a substring of the chunk)
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import time
from collections import Counter
from pathlib import Path

IOU_THRESH = 0.5
KS = (1, 5, 10, 20)


def official_jaccard(gt: str, pred: str) -> float:
    """evaluate.py get_jaccard, including its split-on-single-space behavior."""
    for token in (".", ",", ";", ":"):
        gt = gt.replace(token, "")
        pred = pred.replace(token, "")
    gt = gt.lower().replace("/", " ")
    pred = pred.lower().replace("/", " ")
    gt_words = set(gt.split(" "))
    pred_words = set(pred.split(" "))
    union = gt_words | pred_words
    if not union:
        return 0.0
    return len(gt_words & pred_words) / len(union)


def words(text: str) -> list[str]:
    """Same character cleanup as evaluate.py, but any whitespace is a boundary."""
    for token in (".", ",", ";", ":"):
        text = text.replace(token, "")
    text = text.lower().replace("/", " ")
    return [w for w in text.split() if w]


def jaccard_sets(gold: set[str], pred: set[str]) -> float:
    union = gold | pred
    if not union:
        return 0.0
    return len(gold & pred) / len(union)


def best_window_jaccard(chunk_words: list[str], gold_words: list[str]) -> float:
    """Best official-style set Jaccard of a contiguous window vs the gold words.

    The window length is the gold token count. A shorter chunk is one window.
    Intersection size is updated as the window slides.
    """
    gold = set(gold_words)
    if not gold or not chunk_words:
        return 0.0
    length = len(gold_words)
    if len(chunk_words) <= length:
        return jaccard_sets(gold, set(chunk_words))
    window: Counter[str] = Counter(chunk_words[:length])
    inter = sum(1 for w in gold if window.get(w))
    uniq = len(window)

    def jac(overlap: int, unique: int) -> float:
        union = len(gold) + unique - overlap
        return overlap / union if union else 0.0

    best = jac(inter, uniq)
    for i in range(length, len(chunk_words)):
        left = chunk_words[i - length]
        window[left] -= 1
        if window[left] == 0:
            del window[left]
            uniq -= 1
            if left in gold:
                inter -= 1
        right = chunk_words[i]
        previous = window[right]
        window[right] = previous + 1
        if previous == 0:
            uniq += 1
            if right in gold:
                inter += 1
        value = jac(inter, uniq)
        if value > best:
            best = value
    return best


def query_from_question(question: str) -> tuple[str, str]:
    """Return (category, query). Query is category plus the Details sentence."""
    prefix = 'Highlight the parts (if any) of this contract related to "'
    if not question.startswith(prefix) or '" that should be reviewed by a lawyer.' not in question:
        return "", " ".join(question.split())
    category, rest = question[len(prefix) :].split('"', 1)
    marker = "Details:"
    details = rest.split(marker, 1)[1].strip() if marker in rest else ""
    query = f"{category} {details}".strip()
    return category, " ".join(query.split())


def load_contracts(test_json: Path) -> list[dict]:
    data = json.loads(test_json.read_text())
    return data["data"]


def index_pdfs(pdf_root: Path) -> dict[str, Path]:
    found: dict[str, Path] = {}
    for path in pdf_root.rglob("*"):
        if path.is_file() and path.suffix.lower() == ".pdf":
            found.setdefault(path.stem.strip().lower(), path)
    return found


def run_kw(binary: str, args: list[str], timeout: int) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [binary, "--quiet", "--format", "json", *args],
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def prepare_corpus(contracts: list[dict], pdfs: dict[str, Path], corpus: Path) -> tuple[list[dict], list[str]]:
    if corpus.exists():
        for child in corpus.iterdir():
            if child.is_symlink() or child.is_file():
                child.unlink()
    corpus.mkdir(parents=True, exist_ok=True)
    kept: list[dict] = []
    missing: list[str] = []
    for contract in contracts:
        title = contract["title"].strip()
        src = pdfs.get(title.lower())
        if src is None:
            missing.append(contract["title"])
            continue
        dest = corpus / src.name
        if dest.exists():
            dest.unlink()
        try:
            os.link(src, dest)
        except OSError:
            dest.write_bytes(src.read_bytes())
        kept.append({**contract, "_pdf": src.name, "_title": title})
    return kept, missing


def index_corpus(binary: str, corpus: Path, timeout_per_file: str) -> dict:
    started = time.time()
    proc = run_kw(
        binary,
        ["up", str(corpus), "--timeout-per-file", timeout_per_file],
        timeout=7200,
    )
    elapsed = time.time() - started
    report: dict = {"returncode": proc.returncode, "seconds": round(elapsed, 2)}
    try:
        report["up"] = json.loads(proc.stdout)
    except json.JSONDecodeError:
        report["stdout"] = proc.stdout[-2000:]
        report["stderr"] = proc.stderr[-2000:]
    if proc.returncode != 0:
        report["stderr"] = proc.stderr[-2000:]
    status = run_kw(binary, ["--root", str(corpus), "status"], timeout=120)
    try:
        report["status"] = json.loads(status.stdout)
    except json.JSONDecodeError:
        report["status_stdout"] = status.stdout[-2000:]
        report["status_stderr"] = status.stderr[-2000:]
        report["status_code"] = status.returncode
    return report


def search(binary: str, corpus: Path, pdf_name: str, query: str, limit: int) -> tuple[list[dict], str | None]:
    proc = run_kw(
        binary,
        [
            "--root",
            str(corpus),
            "search",
            "--no-refresh",
            "--full-chunk",
            "--limit",
            str(limit),
            "--path",
            pdf_name,
            "--",
            query,
        ],
        timeout=120,
    )
    if proc.returncode not in (0, 1):
        return [], proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
    try:
        body = json.loads(proc.stdout)
    except json.JSONDecodeError:
        return [], "search stdout was not JSON"
    hits = body.get("hits") or []
    # The path filter is a glob. Keep only the contract we asked for.
    return [h for h in hits if h.get("path") == pdf_name], None


def score_span(span: str, prepared: list[tuple[str, list[str], set[str]]], parties: bool) -> list[dict]:
    """Score one gold span against each hit. `prepared` is in rank order."""
    gold = words(span)
    gold_set = set(gold)
    rows = []
    for text, tokens, token_set in prepared:
        strict = official_jaccard(span, text)
        raw_substring = bool(text and span in text)
        norm_substring = bool(gold) and (" ".join(gold) in " ".join(tokens))
        rows.append(
            {
                "window": best_window_jaccard(tokens, gold),
                "strict": strict,
                "substring": bool(parties and raw_substring),
                "raw_substring": raw_substring,
                "norm_substring": norm_substring,
                "token_set": token_set,
                "gold_set": gold_set,
            }
        )
    return rows


def aggregate(rows: list[dict], k: int, parties: bool) -> dict:
    chosen = rows[:k]
    best_window = max((r["window"] for r in chosen), default=0.0)
    best_strict = max((r["strict"] for r in chosen), default=0.0)
    substring = any(r["substring"] for r in chosen)
    raw_substring = any(r["raw_substring"] for r in chosen)
    norm_substring = any(r["norm_substring"] for r in chosen)
    covered: set[str] = set()
    for row in chosen:
        covered |= row["token_set"]
    gold_set = chosen[0]["gold_set"] if chosen else rows[0]["gold_set"] if rows else set()
    # gold_set is on every row; an empty hit list still needs the gold set.
    if rows:
        gold_set = rows[0]["gold_set"]
    coverage = (len(gold_set & covered) / len(gold_set)) if gold_set else 0.0
    return {
        "window": best_window,
        "strict": best_strict,
        "coverage": coverage,
        "window_hit": best_window >= IOU_THRESH,
        "strict_hit": best_strict >= IOU_THRESH,
        "strict_or_parties_sub": best_strict >= IOU_THRESH or (parties and substring),
        "coverage_hit": coverage >= IOU_THRESH,
        "raw_substring": raw_substring,
        "norm_substring": norm_substring,
    }


def questions_of(contract: dict) -> list[dict]:
    rows = []
    for para in contract["paragraphs"]:
        rows.extend(para["qas"])
    return rows


def evaluate(binary: str, corpus: Path, contracts: list[dict], limit: int) -> dict:
    errors: list[str] = []
    n_questions = 0
    n_answerable = 0
    n_unanswerable = 0
    n_spans = 0
    # counts of spans found, keyed by metric then k
    found = {
        "window": Counter(),
        "strict": Counter(),
        "strict_parties": Counter(),
        "coverage": Counter(),
        "raw_substring": Counter(),
        "norm_substring": Counter(),
    }
    max_strict = 0.0
    q_any = Counter()
    q_all = Counter()
    n_q_answerable_scored = 0
    examples_hit: list[dict] = []
    examples_miss: list[dict] = []
    per_cat: dict[str, Counter] = {}
    started = time.time()
    done = 0
    total_q = sum(len(questions_of(c)) for c in contracts)

    for contract in contracts:
        pdf_name = contract["_pdf"]
        for qa in questions_of(contract):
            done += 1
            n_questions += 1
            category, query = query_from_question(qa["question"])
            if not category:
                category = qa["id"].split("__", 1)[-1]
            answers = [a["text"] for a in (qa.get("answers") or []) if a.get("text")]
            if not answers:
                n_unanswerable += 1
                continue
            n_answerable += 1
            hits, err = search(binary, corpus, pdf_name, query, limit)
            if err:
                errors.append(f"{qa['id']}: {err}")
                hits = []
            parties = "Parties" in category
            prepared = []
            for hit in hits:
                text = hit.get("snippet") or ""
                tokens = words(text)
                prepared.append((text, tokens, set(tokens)))
            scored = [score_span(span, prepared, parties) for span in answers]
            per_k = {k: [aggregate(rows, k, parties) for rows in scored] for k in KS}
            n_spans += len(answers)
            n_q_answerable_scored += 1
            cat = per_cat.setdefault(category, Counter())
            cat["spans"] += len(answers)
            for k in KS:
                rows = per_k[k]
                if any(r["window_hit"] for r in rows):
                    q_any[k] += 1
                if all(r["window_hit"] for r in rows):
                    q_all[k] += 1
                for row in rows:
                    if row["window_hit"]:
                        found["window"][k] += 1
                    if row["strict_hit"]:
                        found["strict"][k] += 1
                    if row["strict_or_parties_sub"]:
                        found["strict_parties"][k] += 1
                    if row["coverage_hit"]:
                        found["coverage"][k] += 1
                    if row["raw_substring"]:
                        found["raw_substring"][k] += 1
                    if row["norm_substring"]:
                        found["norm_substring"][k] += 1
                    if row["strict"] > max_strict:
                        max_strict = row["strict"]
                if k == 5:
                    cat["window5"] += sum(1 for r in rows if r["window_hit"])
            top = per_k[5]
            best = max(r["window"] for r in top)
            sample = {
                "id": qa["id"],
                "query": query,
                "gold": answers[0][:240],
                "best_window_jaccard_at_5": round(best, 3),
                "top_path": hits[0]["path"] if hits else None,
                "top_page": (hits[0].get("locator") or {}).get("page") if hits else None,
                "top_snippet": (hits[0].get("snippet") or "")[:240] if hits else "",
            }
            if any(r["window_hit"] for r in top) and len(examples_hit) < 5:
                examples_hit.append(sample)
            elif not any(r["window_hit"] for r in top):
                if len(examples_miss) < 40:
                    examples_miss.append(sample)
                else:
                    worst = min(
                        range(len(examples_miss)),
                        key=lambda i: examples_miss[i]["best_window_jaccard_at_5"],
                    )
                    if sample["best_window_jaccard_at_5"] > examples_miss[worst]["best_window_jaccard_at_5"]:
                        examples_miss[worst] = sample
            if done % 100 == 0 or done == total_q:
                elapsed = time.time() - started
                print(
                    f"{done}/{total_q} questions  spans={n_spans}  "
                    f"window@5={found['window'][5]}/{n_spans or 0}  "
                    f"{elapsed:.0f}s  errors={len(errors)}",
                    flush=True,
                )

    def ratio(counter: Counter) -> dict[str, float | None]:
        return {str(k): (counter[k] / n_spans if n_spans else None) for k in KS}

    return {
        "questions": n_questions,
        "answerable_questions": n_answerable,
        "unanswerable_questions": n_unanswerable,
        "gold_spans": n_spans,
        "search_errors": len(errors),
        "search_error_samples": errors[:10],
        "seconds": round(time.time() - started, 2),
        "span_recall_at_k": {
            "window_jaccard_0.5": ratio(found["window"]),
            "strict_full_chunk_jaccard_0.5": ratio(found["strict"]),
            "strict_plus_parties_substring": ratio(found["strict_parties"]),
            "gold_word_coverage_0.5": ratio(found["coverage"]),
            "raw_substring": ratio(found["raw_substring"]),
            "normalized_contiguous_substring": ratio(found["norm_substring"]),
        },
        "max_strict_full_chunk_jaccard": max_strict,
        "span_hits_at_k": {name: {str(k): counter[k] for k in KS} for name, counter in found.items()},
        "question_recall_at_k": {
            "any_gold_span_window": {str(k): (q_any[k] / n_q_answerable_scored if n_q_answerable_scored else None) for k in KS},
            "all_gold_spans_window": {str(k): (q_all[k] / n_q_answerable_scored if n_q_answerable_scored else None) for k in KS},
        },
        "per_category_window_recall_at_5": {
            cat: (counts["window5"] / counts["spans"] if counts["spans"] else None)
            for cat, counts in sorted(per_cat.items())
        },
        "examples_found": examples_hit,
        "examples_missed_high_jaccard": sorted(
            examples_miss, key=lambda row: row["best_window_jaccard_at_5"], reverse=True
        )[:8],
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--test-json", type=Path, required=True)
    ap.add_argument("--pdf-root", type=Path, required=True)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--knowwise", type=Path, required=True)
    ap.add_argument("--max-contracts", type=int, default=0, help="First N test contracts that have a PDF. 0 means all.")
    ap.add_argument("--timeout-per-file", default="120s")
    ap.add_argument("--limit", type=int, default=20, help="Hits retrieved per question. Scores are computed at 1, 5, 10, and 20.")
    ap.add_argument("--skip-index", action="store_true")
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    if args.limit < 20:
        raise SystemExit("--limit must be >= 20 so recall@20 is defined")

    binary = str(args.knowwise)
    version = subprocess.run([binary, "version"], capture_output=True, text=True, check=True)
    contracts = load_contracts(args.test_json)
    pdfs = index_pdfs(args.pdf_root)
    if args.max_contracts:
        contracts = contracts[: args.max_contracts]
    corpus = args.work / "corpus"
    kept, missing = prepare_corpus(contracts, pdfs, corpus)
    if not args.skip_index:
        shutil.rmtree(corpus / ".knowwise", ignore_errors=True)
    index_report = None if args.skip_index else index_corpus(binary, corpus, args.timeout_per_file)
    if index_report and index_report.get("returncode") not in (None, 0):
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps({"index_failed": index_report}, indent=2, default=str) + "\n")
        raise SystemExit(f"knowwise up failed: {index_report.get('stderr') or index_report.get('returncode')}")
    if args.skip_index:
        status = run_kw(binary, ["--root", str(corpus), "status"], timeout=120)
        index_report = {"skipped": True, "status": json.loads(status.stdout)}
    print(
        f"indexed {len(kept)} PDFs, missing {len(missing)}, scoring questions...",
        flush=True,
    )
    scores = evaluate(binary, corpus, kept, args.limit)
    out = {
        "knowwise_version": version.stdout.strip(),
        "knowwise_bin": binary,
        "test_json": str(args.test_json),
        "pdf_root": str(args.pdf_root),
        "corpus": str(corpus),
        "contracts_in_slice": len(contracts),
        "contracts_indexed": len(kept),
        "contracts_missing_pdf": missing,
        "query": "category name + Details sentence; boilerplate prefix removed",
        "primary_metric": (
            "span recall@k: a gold span is found when a contiguous word window in some "
            "top-k chunk has word-set Jaccard >= 0.5 with the span"
        ),
        "not_official_aupr": (
            "AUPR and precision at 80/90% recall are not computed. They need a ranked "
            "list of extracted spans with probabilities. This run did not call an LLM."
        ),
        "index": _shrink_index(index_report),
        **scores,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(out, indent=2) + "\n")
    printable = {k: out[k] for k in (
        "knowwise_version",
        "contracts_in_slice",
        "contracts_indexed",
        "contracts_missing_pdf",
        "questions",
        "answerable_questions",
        "unanswerable_questions",
        "gold_spans",
        "search_errors",
        "span_recall_at_k",
        "question_recall_at_k",
        "seconds",
    )}
    print(json.dumps(printable, indent=2))
    print(f"wrote {args.out}")
    return 0


def _shrink_index(report: dict | None) -> dict | None:
    if not report:
        return None
    status = report.get("status") or {}
    up = report.get("up") or {}
    outcomes = up.get("outcomes") or up.get("files") or []
    reasons: Counter[str] = Counter()
    # up JSON shape varies; keep the status counts, which are stable.
    if isinstance(outcomes, list):
        for item in outcomes:
            if isinstance(item, dict) and item.get("reason"):
                reasons[str(item["reason"])] += 1
    return {
        "returncode": report.get("returncode"),
        "seconds": report.get("seconds"),
        "documents": status.get("documents"),
        "chunks": status.get("chunks"),
        "by_type": status.get("by_type"),
        "size_bytes": status.get("size_bytes"),
        "skip_counts": status.get("skip_counts"),
        "outcome_reasons": dict(reasons),
        "stderr": report.get("stderr"),
    }


if __name__ == "__main__":
    raise SystemExit(main())
