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
  the top-k chunks. Default chunks stay inside one page. `--page-overlap N`
  also indexes a stitch of N tokens from each side of a page break.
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
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

IOU_THRESH = 0.5
KS = (1, 5, 10, 20)
USE_EXPANSION = True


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
    extra = QUERY_EXPANSIONS.get(category) if USE_EXPANSION else None
    if extra:
        query = f"{query} {extra}"
    return category, " ".join(query.split())


# Extra terms for categories whose name is legal jargon the clause often does
# not repeat. Appended to the category-plus-details query. Other categories
# are unchanged.
QUERY_EXPANSIONS = {
    "Affiliate License-Licensor": "affiliate licensor subsidiary parent company sublicense intellectual property owned by its affiliates",
    "Affiliate License-Licensee": "affiliate licensee sublicensee subsidiary parent affiliates of licensee",
    "Ip Ownership Assignment": "hereby assigns assignor assignee shall be the property of sole owner intellectual property",
    "Joint Ip Ownership": "jointly owned joint ownership shared ownership co-own",
    "Covenant Not To Sue": "covenant not to sue agrees not to sue non-assert no challenge validity of patents",
    "Most Favored Nation": "most favored nation more favorable terms no less favorable",
    "Non-Compete": "non-compete noncompete shall not compete competing business",
    "Exclusivity": "exclusive exclusively sole supplier exclusive right",
    "Liquidated Damages": "liquidated damages termination fee early termination fee",
    "Revenue/Profit Sharing": "revenue share profit share royalty percentage of net sales",
    "Rofr/Rofo/Rofn": "right of first refusal right of first offer right of first negotiation",
    "Change Of Control": "change of control change in control merger acquisition",
    "Anti-Assignment": "assignment assign consent to assignment",
    "Non-Transferable License": "non-transferable nontransferable may not assign the license",
    "Irrevocable Or Perpetual License": "irrevocable perpetual in perpetuity",
    "Unlimited/All-You-Can-Eat-License": "unlimited use enterprise license all you can eat",
    "Source Code Escrow": "source code escrow deposit release of source code",
    "Post-Termination Services": "post-termination transition assistance wind-down last time buy",
    "Uncapped Liability": "unlimited liability liability shall not be limited uncapped",
    "Cap On Liability": "limitation of liability aggregate liability shall not exceed cap",
    "Third Party Beneficiary": "third party beneficiary third-party beneficiary",
    "Competitive Restriction Exception": "exception carve-out carveout notwithstanding the non-compete",
    "No-Solicit Of Customers": "non-solicit nonsolicit solicit customers",
    "No-Solicit Of Employees": "non-solicit employees shall not solicit or hire",
    "Termination For Convenience": "terminate for convenience without cause termination without cause",
    "Volume Restriction": "volume threshold excess use fee",
    "Price Restrictions": "most favored price shall not increase prices",
    "Minimum Commitment": "minimum purchase minimum commitment take or pay",
    "Warranty Duration": "warranty period warranty shall survive",
    "Audit Rights": "audit books and records right to audit",
    "Insurance": "insurance maintain insurance certificate of insurance",
}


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


def resolve_pdf(title: str, pdfs: dict[str, Path]) -> tuple[Path | None, str]:
    """Match a contract title to a PDF. `.pdf` and `.PDF` share one stem key.

    Exact stem match wins. Otherwise a single stem that continues the title
    after `_`, `-`, or space (the Harpoon development agreement is stored as
    `...Development Agreement_Option Agreement`).
    """
    key = title.strip().lower()
    exact = pdfs.get(key)
    if exact is not None:
        return exact, "exact"
    hits: list[Path] = []
    for stem, path in pdfs.items():
        if stem.startswith(key) and len(stem) > len(key) and stem[len(key)] in " _-":
            hits.append(path)
        elif key.startswith(stem) and len(key) > len(stem) and key[len(stem)] in " _-":
            hits.append(path)
    if len(hits) == 1:
        return hits[0], "fuzzy"
    return None, "missing"


def prepare_corpus(contracts: list[dict], pdfs: dict[str, Path], corpus: Path) -> tuple[list[dict], list[str], list[dict]]:
    if corpus.exists():
        for child in corpus.iterdir():
            if child.is_symlink() or child.is_file():
                child.unlink()
    corpus.mkdir(parents=True, exist_ok=True)
    kept: list[dict] = []
    missing: list[str] = []
    fuzzy: list[dict] = []
    for contract in contracts:
        title = contract["title"].strip()
        src, kind = resolve_pdf(title, pdfs)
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
        if kind == "fuzzy":
            fuzzy.append({"title": contract["title"], "pdf": src.name})
        kept.append({**contract, "_pdf": src.name, "_title": title, "_match": kind})
    return kept, missing, fuzzy


def index_corpus(binary: str, corpus: Path, timeout_per_file: str, page_overlap: int) -> dict:
    started = time.time()
    proc = run_kw(
        binary,
        ["up", str(corpus), "--timeout-per-file", timeout_per_file, "--page-overlap", str(page_overlap)],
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


def score_question(binary: str, corpus: Path, pdf_name: str, exact_file: bool, qa: dict, limit: int) -> dict:
    category, query = query_from_question(qa["question"])
    if not category:
        category = qa["id"].split("__", 1)[-1]
    answers = [a["text"] for a in (qa.get("answers") or []) if a.get("text")]
    if not answers:
        return {"kind": "unanswerable"}
    hits, err = search(binary, corpus, pdf_name, query, limit)
    parties = "Parties" in category
    prepared = []
    for hit in hits:
        text = hit.get("snippet") or ""
        tokens = words(text)
        prepared.append((text, tokens, set(tokens)))
    scored = [score_span(span, prepared, parties) for span in answers]
    per_k = {k: [aggregate(rows, k, parties) for rows in scored] for k in KS}
    top = per_k[5]
    best = max(r["window"] for r in top)
    return {
        "kind": "answerable",
        "error": f"{qa['id']}: {err}" if err else None,
        "exact": exact_file,
        "category": category,
        "n_spans": len(answers),
        "per_k": per_k,
        "sample": {
            "id": qa["id"],
            "query": query,
            "gold": answers[0][:240],
            "best_window_jaccard_at_5": round(best, 3),
            "top_path": hits[0]["path"] if hits else None,
            "top_page": (hits[0].get("locator") or {}).get("page") if hits else None,
            "top_snippet": (hits[0].get("snippet") or "")[:240] if hits else "",
            "hit": any(r["window_hit"] for r in top),
        },
    }


def evaluate(binary: str, corpus: Path, contracts: list[dict], limit: int, workers: int = 8) -> dict:
    errors: list[str] = []
    n_questions = 0
    n_answerable = 0
    n_unanswerable = 0
    n_spans = 0
    n_spans_exact = 0
    found_exact: Counter = Counter()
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
    jobs = []
    for contract in contracts:
        pdf_name = contract["_pdf"]
        exact_file = contract.get("_match", "exact") == "exact"
        for qa in questions_of(contract):
            jobs.append((pdf_name, exact_file, qa))
    total_q = len(jobs)

    def run(job):
        pdf_name, exact_file, qa = job
        return score_question(binary, corpus, pdf_name, exact_file, qa, limit)

    done = 0
    with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        futures = [pool.submit(run, job) for job in jobs]
        for fut in as_completed(futures):
            done += 1
            n_questions += 1
            row = fut.result()
            if row["kind"] == "unanswerable":
                n_unanswerable += 1
            else:
                n_answerable += 1
                if row["error"]:
                    errors.append(row["error"])
                per_k = row["per_k"]
                n_spans += row["n_spans"]
                if row["exact"]:
                    n_spans_exact += row["n_spans"]
                n_q_answerable_scored += 1
                cat = per_cat.setdefault(row["category"], Counter())
                cat["spans"] += row["n_spans"]
                for k in KS:
                    rows = per_k[k]
                    if any(r["window_hit"] for r in rows):
                        q_any[k] += 1
                    if all(r["window_hit"] for r in rows):
                        q_all[k] += 1
                    for item in rows:
                        if item["window_hit"]:
                            found["window"][k] += 1
                            if row["exact"]:
                                found_exact[k] += 1
                        if item["strict_hit"]:
                            found["strict"][k] += 1
                        if item["strict_or_parties_sub"]:
                            found["strict_parties"][k] += 1
                        if item["coverage_hit"]:
                            found["coverage"][k] += 1
                        if item["raw_substring"]:
                            found["raw_substring"][k] += 1
                        if item["norm_substring"]:
                            found["norm_substring"][k] += 1
                        if item["strict"] > max_strict:
                            max_strict = item["strict"]
                    if k == 5:
                        cat["window5"] += sum(1 for r in rows if r["window_hit"])
                sample = row["sample"]
                if sample["hit"] and len(examples_hit) < 5:
                    examples_hit.append(sample)
                elif not sample["hit"]:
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
        "exact_pdf_spans": n_spans_exact,
        "exact_pdf_window_recall_at_k": {
            str(k): (found_exact[k] / n_spans_exact if n_spans_exact else None) for k in KS
        },
        "exact_pdf_window_hits_at_k": {str(k): found_exact[k] for k in KS},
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
    ap.add_argument("--page-overlap", type=int, default=80, help="Tokens per side of a PDF page break. 0 disables the stitch.")
    ap.add_argument("--no-query-expansion", action="store_true", help="Use only the category and Details sentence as the query.")
    ap.add_argument("--limit", type=int, default=20, help="Hits retrieved per question. Scores are computed at 1, 5, 10, and 20.")
    ap.add_argument("--workers", type=int, default=8, help="Parallel searches. The index is read-only.")
    ap.add_argument("--skip-index", action="store_true")
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    if args.limit < 20:
        raise SystemExit("--limit must be >= 20 so recall@20 is defined")

    global USE_EXPANSION
    USE_EXPANSION = not args.no_query_expansion
    binary = str(args.knowwise)
    version = subprocess.run([binary, "version"], capture_output=True, text=True, check=True)
    contracts = load_contracts(args.test_json)
    pdfs = index_pdfs(args.pdf_root)
    if args.max_contracts:
        contracts = contracts[: args.max_contracts]
    corpus = args.work / "corpus"
    kept, missing, fuzzy = prepare_corpus(contracts, pdfs, corpus)
    if not args.skip_index:
        shutil.rmtree(corpus / ".knowwise", ignore_errors=True)
    index_report = None if args.skip_index else index_corpus(binary, corpus, args.timeout_per_file, args.page_overlap)
    if index_report and index_report.get("returncode") not in (None, 0):
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps({"index_failed": index_report}, indent=2, default=str) + "\n")
        raise SystemExit(f"knowwise up failed: {index_report.get('stderr') or index_report.get('returncode')}")
    if args.skip_index:
        status = run_kw(binary, ["--root", str(corpus), "status"], timeout=120)
        index_report = {"skipped": True, "status": json.loads(status.stdout)}
    print(
        f"indexed {len(kept)} PDFs, fuzzy {len(fuzzy)}, missing {len(missing)}, scoring questions...",
        flush=True,
    )
    scores = evaluate(binary, corpus, kept, args.limit, args.workers)
    out = {
        "knowwise_version": version.stdout.strip(),
        "knowwise_bin": binary,
        "test_json": str(args.test_json),
        "pdf_root": str(args.pdf_root),
        "corpus": str(corpus),
        "contracts_in_slice": len(contracts),
        "contracts_indexed": len(kept),
        "contracts_missing_pdf": missing,
        "fuzzy_pdf_matches": fuzzy,
        "page_overlap_tokens": args.page_overlap,
        "query_expansion": USE_EXPANSION,
        "query": (
            "category + Details, plus synonym expansion for jargon categories; boilerplate prefix removed"
            if USE_EXPANSION
            else "category + Details; boilerplate prefix removed"
        ),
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
