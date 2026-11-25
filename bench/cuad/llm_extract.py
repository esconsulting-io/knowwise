#!/usr/bin/env python3
"""Extract CUAD spans with an LLM over KnowWise passages and score them.

Official CUAD metrics (TheAtticusProject/cuad evaluate.py): for each confidence
threshold, a prediction matches a gold span when word-set Jaccard is >= 0.5
(and, when the question id contains "Parties", also when the gold string is a
substring). AUPR is the area under the precision-recall curve of that sweep.
Precision at 80% and 90% recall uses the same monotonically interpolated curve.

With --clauses-csv, the same spans are also scored with the Preda (2026)
Exact Match, token F1, and ROUGE-L definitions in thesis_metrics.py. That
score needs the extractor. KnowWise passages alone are not enough.

Predictions are written as nbest_predictions_.json: question id -> a list of
{"text", "probability", "start_logit", "end_logit"}.

Each extracted string must be a verbatim span of a retrieved passage. It is
then aligned onto the official contract text (the SQuAD context) when a
contiguous word window there agrees with Jaccard >= 0.5, so whitespace and
hyphenation follow the gold file. Otherwise the passage span is kept.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Lock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eval_retrieval as er  # noqa: E402

MODEL = "z-ai/glm-5.3-flash"
URL = "https://openrouter.ai/api/v1/chat/completions"
IOU = 0.5


def normalize_passage(text: str) -> str:
    """Undo line-break hyphenation the same way the PDF extractor does."""
    text = text.replace("\u00ad", "")
    text = re.sub(r"([A-Za-z]{5,})-\s*\n\s*([a-z])", r"\1\2", text)
    text = re.sub(r"([A-Za-z])-\s*\n\s*([A-Za-z])", r"\1-\2", text)
    text = re.sub(r"([A-Za-z]{5,})-\s+([a-z])", r"\1\2", text)
    return text.strip()


def _token(word: str) -> str:
    for ch in ".,;:":
        word = word.replace(ch, "")
    return word.lower().replace("/", " ")


def word_keys(text: str) -> list[str]:
    keys = []
    for raw in text.split():
        for part in _token(raw).split():
            part = "".join(ch for ch in part if ch.isalnum() or ch in "-'")
            if part:
                keys.append(part.replace("-", ""))
    return keys


def appears_in(span: str, passage: str) -> bool:
    collapsed_span = " ".join(span.split())
    collapsed_passage = " ".join(passage.split())
    if collapsed_span and collapsed_span in collapsed_passage:
        return True
    sw = word_keys(span)
    pw = word_keys(passage)
    n = len(sw)
    if n == 0 or n > len(pw):
        return False
    return any(pw[i : i + n] == sw for i in range(len(pw) - n + 1))


def align_to_context(extracted: str, context: str) -> tuple[str, bool]:
    """Return (text to emit, whether it is a slice of the official context)."""
    cleaned = " ".join(extracted.split())
    ext = word_keys(extracted)
    if not ext or not context:
        return cleaned, False
    spans = [(m.start(), m.end(), m.group()) for m in re.finditer(r"\S+", context)]
    ctx = []
    for start, end, raw in spans:
        for part in word_keys(raw):
            ctx.append((start, end, part))
    n = len(ext)
    if n > len(ctx):
        return cleaned, False
    best_i = None
    best = -1
    for i in range(len(ctx) - n + 1):
        score = sum(ctx[i + j][2] == ext[j] for j in range(n))
        if score == n:
            best_i = i
            best = score
            break
        if score > best:
            best = score
            best_i = i
    if best_i is None or best / n < IOU:
        return cleaned, False
    start = ctx[best_i][0]
    end = ctx[best_i + n - 1][1]
    slice_text = context[start:end]
    if er.official_jaccard(cleaned, slice_text) >= IOU or best == n:
        return slice_text, True
    return cleaned, False


def contract_context(contract: dict) -> str:
    return "\n".join(p.get("context") or "" for p in contract["paragraphs"])


SYSTEM = (
    "You extract verbatim clause spans from contract passages. "
    "Reply with one span per line and no other text:\n"
    "SPAN <confidence> <verbatim text>\n"
    "confidence is from 0 to 1. Use 0.9 or higher only when the wording clearly answers the question, "
    "and 0.5 to 0.75 when it is partial. "
    "Copy the text from one passage, on a single line, with spaces instead of line breaks. "
    "Do not paraphrase and do not return the whole page. "
    "Use several SPAN lines when several separate clauses answer the question. "
    "If none of the passages answer it, reply with exactly NONE."
)


def build_user(question: str, passages: list[str]) -> str:
    blocks = []
    for i, text in enumerate(passages, 1):
        blocks.append(f"[{i}]\n{text}")
    return "Question:\n" + question + "\n\nPassages:\n" + "\n\n".join(blocks)


def chat(token: str, model: str, question: str, passages: list[str]) -> tuple[dict, dict]:
    body = {
        "model": model,
        "temperature": 0,
        "max_tokens": 900,
        # GLM 5.3 Flash reasons by default and cannot turn reasoning off.
        # The default effort spends the whole max_tokens budget thinking, and
        # the reply then has no SPAN lines. Low effort keeps the answer budget.
        "reasoning": {"effort": "low"},
        "usage": {"include": True},
        "messages": [
            {"role": "system", "content": SYSTEM},
            {"role": "user", "content": build_user(question, passages)},
        ],
    }
    req = urllib.request.Request(
        URL,
        data=json.dumps(body).encode(),
        headers={"Authorization": "Bearer " + token, "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=120) as resp:
        payload = json.loads(resp.read().decode())
    usage = payload.get("usage") or {}
    content = payload["choices"][0]["message"].get("content") or ""
    return parse_spans(content), usage


def parse_spans(content: str) -> dict:
    text = content.strip()
    if text.startswith("```"):
        text = re.sub(r"^```(?:json)?\s*", "", text)
        text = re.sub(r"\s*```$", "", text)
        text = text.strip()
    if text.upper() == "NONE" or text == "":
        return {"spans": []}
    spans = []
    for line in text.splitlines():
        match = re.match(r"SPAN\s+([0-9]*\.?[0-9]+)\s+(.*\S)\s*$", line.strip())
        if match:
            spans.append({"text": match.group(2).strip(), "confidence": float(match.group(1))})
    if spans:
        return {"spans": spans}
    # Some replies still come back as JSON.
    if text.startswith("{"):
        data = json.loads(text)
        found = data.get("spans") if isinstance(data, dict) else None
        if isinstance(found, list):
            return {"spans": found}
    raise ValueError("response had no SPAN lines")


def call_model(token: str, model: str, question: str, passages: list[str]) -> tuple[list[dict], dict, str | None]:
    last = "no attempt"
    usage_total = {"prompt_tokens": 0, "completion_tokens": 0, "cost": 0.0}
    for attempt in range(4):
        try:
            parsed, usage = chat(token, model, question, passages)
            usage_total["prompt_tokens"] += int(usage.get("prompt_tokens") or 0)
            usage_total["completion_tokens"] += int(usage.get("completion_tokens") or 0)
            cost = usage.get("cost")
            if cost is None:
                cost = usage.get("total_cost")
            if cost is not None:
                usage_total["cost"] += float(cost)
            return parsed["spans"], usage_total, None
        except (urllib.error.HTTPError, urllib.error.URLError, TimeoutError, json.JSONDecodeError, ValueError, KeyError) as err:
            last = f"{type(err).__name__}: {err}"
            if isinstance(err, urllib.error.HTTPError):
                try:
                    last = err.read().decode()[:300]
                except Exception:
                    pass
                time.sleep(min(8, 2**attempt))
            elif isinstance(err, (urllib.error.URLError, TimeoutError)):
                time.sleep(min(8, 2**attempt))
            else:
                # A parse failure is the model's text, not a transport error. One retry is enough.
                if attempt >= 1:
                    break
                time.sleep(0.5)
    return [], usage_total, last


def accept_span(raw: dict, passages: list[str]) -> dict | None:
    text = raw.get("text") if isinstance(raw, dict) else None
    if not isinstance(text, str):
        return None
    text = text.strip()
    if not text:
        return None
    try:
        conf = float(raw.get("confidence", 0))
    except (TypeError, ValueError):
        conf = 0.0
    conf = min(1.0, max(0.0, conf))
    if conf <= 0:
        return None
    if not any(appears_in(text, passage) for passage in passages):
        return None
    return {"text": text, "confidence": conf}


def get_jaccard(gt: str, pred: str) -> float:
    """evaluate.py get_jaccard. Splits on a single space, so empty tokens stay."""
    for token in (".", ",", ";", ":"):
        gt = gt.replace(token, "")
        pred = pred.replace(token, "")
    gt = gt.lower().replace("/", " ")
    pred = pred.lower().replace("/", " ")
    gt_words = set(gt.split(" "))
    pred_words = set(pred.split(" "))
    union = gt_words.union(pred_words)
    return len(gt_words.intersection(pred_words)) / len(union)


def get_preds(nbest: dict, conf: float) -> dict[str, list[str]]:
    """evaluate.py get_preds. A repeated string keeps the last probability."""
    results = {}
    for question_id, list_of_pred_dicts in nbest.items():
        preds: dict[str, float] = {}
        for pred_dict in list_of_pred_dicts:
            text = pred_dict["text"]
            prob = pred_dict["probability"]
            if text != "":
                preds[text] = prob
        results[question_id] = [pred for pred in preds.keys() if preds[pred] > conf]
    return results


def compute_precision_recall(gt_dict: dict, preds_dict: dict) -> tuple[float, float]:
    """evaluate.py compute_precision_recall, all categories."""
    tp, fp, fn = 0, 0, 0
    for key in gt_dict:
        substr_ok = "Parties" in key
        answers = gt_dict[key]
        preds = preds_dict[key]
        if len(answers) == 0:
            if len(preds) > 0:
                fp += len(preds)
        else:
            for ans in answers:
                match_found = False
                for pred in preds:
                    if substr_ok:
                        is_match = get_jaccard(ans, pred) >= IOU or ans in pred
                    else:
                        is_match = get_jaccard(ans, pred) >= IOU
                    if is_match:
                        match_found = True
                if match_found:
                    tp += 1
                else:
                    fn += 1
            for pred in preds:
                match_found = False
                for ans in answers:
                    if substr_ok:
                        is_match = get_jaccard(ans, pred) >= IOU or ans in pred
                    else:
                        is_match = get_jaccard(ans, pred) >= IOU
                    if is_match:
                        match_found = True
                if not match_found:
                    fp += 1
    precision = tp / (tp + fp) if tp + fp > 0 else float(np.nan)
    recall = tp / (tp + fn) if tp + fn > 0 else float(np.nan)
    return precision, recall


def process_precisions(precision: list[float]) -> list[float]:
    """evaluate.py process_precisions."""
    precision_best = precision[::-1]
    for i in range(1, len(precision_best)):
        precision_best[i] = max(precision_best[i - 1], precision_best[i])
    return precision_best[::-1]


def sklearn_auc(xs: list[float], ys: list[float]) -> float:
    """sklearn.metrics.auc, then the evaluate.py nan -> 0 rule."""
    x = np.asarray(xs, dtype=float)
    y = np.asarray(ys, dtype=float)
    dx = np.diff(x)
    direction = 1.0
    if np.any(dx < 0):
        if np.all(dx <= 0):
            direction = -1.0
        else:
            return 0.0
    area = float(direction * np.trapz(y, x))
    if np.isnan(area):
        return 0.0
    return area


def score_nbest(nbest: dict, gold: dict[str, list[str]]) -> dict:
    """AUPR and precision at 80%/90% recall, matching evaluate.py.

    get_prec_at_recall zips precisions with a confidence list that is one
    shorter, so the operating point at confidence 0 is not eligible for
    Precision@80 or Precision@90. AUPR still uses every point.
    """
    precisions: list[float] = [1]
    recalls: list[float] = [0]
    confs: list[float] = []
    for conf in list(np.arange(0.99, 0, -0.01)) + [0.001, 0]:
        prec, recall = compute_precision_recall(gold, get_preds(nbest, float(conf)))
        precisions.append(prec)
        recalls.append(recall)
        confs.append(float(conf))
    processed = process_precisions(precisions)

    def at(recall_thresh: float) -> float:
        prec_at_recall = 0.0
        for prec, recall, _conf in zip(processed, recalls, confs):
            if recall >= recall_thresh:
                prec_at_recall = float(prec)
                break
        if prec_at_recall != prec_at_recall:
            return 0.0
        return prec_at_recall

    return {
        "aupr": sklearn_auc(recalls, processed),
        "precision_at_80_recall": at(0.8),
        "precision_at_90_recall": at(0.9),
        "recall_at_lowest_threshold": None if recalls[-1] != recalls[-1] else float(recalls[-1]),
        "precision_at_lowest_threshold": None if precisions[-1] != precisions[-1] else float(precisions[-1]),
    }


def gold_of(contracts: list[dict]) -> dict[str, list[str]]:
    gold = {}
    for contract in contracts:
        for qa in er.questions_of(contract):
            gold[qa["id"]] = [a["text"] for a in (qa.get("answers") or []) if a.get("text")]
    return gold


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--test-json", type=Path, required=True)
    ap.add_argument("--pdf-root", type=Path, required=True)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--knowwise", type=Path, required=True)
    ap.add_argument("--max-contracts", type=int, default=0)
    ap.add_argument(
        "--page-overlap",
        type=int,
        default=80,
        help="Tokens per side of a PDF page break. The reported GLM run used 0.",
    )
    ap.add_argument("--retrieve-k", type=int, default=8)
    ap.add_argument(
        "--clauses-csv",
        type=Path,
        help="CUAD master_clauses.csv. When set, also score Preda (2026) metrics on the test contracts.",
    )
    ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--model", default=MODEL)
    ap.add_argument("--skip-index", action="store_true")
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    token = os.environ.get("OPENROUTER_API_TOKEN") or ""
    if not token:
        raise SystemExit("OPENROUTER_API_TOKEN is not set")

    binary = str(args.knowwise)
    contracts = er.load_contracts(args.test_json)
    if args.max_contracts:
        contracts = contracts[: args.max_contracts]
    pdfs = er.index_pdfs(args.pdf_root)
    corpus = args.work / "corpus"
    kept, missing, fuzzy = er.prepare_corpus(contracts, pdfs, corpus)
    if not args.skip_index:
        import shutil
        shutil.rmtree(corpus / ".knowwise", ignore_errors=True)
        report = er.index_corpus(binary, corpus, "120s", args.page_overlap)
        if report.get("returncode") not in (0, None):
            raise SystemExit(f"index failed: {report.get('stderr')}")
    print(f"contracts {len(kept)} fuzzy {len(fuzzy)} missing {len(missing)} model {args.model}", flush=True)

    contexts = {c["_title"]: contract_context(c) for c in kept}
    jobs = []
    for contract in kept:
        ctx = contexts[contract["_title"]]
        for qa in er.questions_of(contract):
            _cat, query = er.query_from_question(qa["question"])
            jobs.append((qa, contract["_pdf"], query, ctx))

    done_path = args.work / "llm.jsonl"
    done: dict[str, dict] = {}
    if done_path.exists():
        for line in done_path.read_text().splitlines():
            if line.strip():
                row = json.loads(line)
                done[row["id"]] = row
    todo = [job for job in jobs if job[0]["id"] not in done]
    lock = Lock()
    usage = {"prompt_tokens": 0, "completion_tokens": 0, "cost": 0.0, "errors": 0, "aligned": 0, "kept_spans": 0}
    args.out.parent.mkdir(parents=True, exist_ok=True)
    done_path.parent.mkdir(parents=True, exist_ok=True)

    def work(job):
        qa, pdf_name, query, ctx = job
        hits, err = er.search(binary, corpus, pdf_name, query, args.retrieve_k)
        passages = [normalize_passage(h.get("snippet") or "") for h in hits]
        passages = [p[:6000] for p in passages if p]
        if not passages:
            spans, use, error = [], {"prompt_tokens": 0, "completion_tokens": 0, "cost": 0.0}, err or "no passages"
        else:
            spans, use, error = call_model(token, args.model, qa["question"], passages)
        accepted = []
        aligned = 0
        for raw in spans:
            kept_span = accept_span(raw, passages)
            if kept_span is None:
                continue
            text, was_aligned = align_to_context(kept_span["text"], ctx)
            aligned += int(was_aligned)
            accepted.append({
                "text": text,
                "probability": kept_span["confidence"],
                "start_logit": 0.0,
                "end_logit": 0.0,
            })
        # Highest confidence first. Identical strings keep the higher probability.
        accepted.sort(key=lambda item: item["probability"], reverse=True)
        deduped = []
        seen = set()
        for item in accepted:
            if item["text"] in seen:
                continue
            seen.add(item["text"])
            deduped.append(item)
        if not deduped:
            deduped = [{"text": "", "probability": 0.0, "start_logit": 0.0, "end_logit": 0.0}]
        row = {"id": qa["id"], "predictions": deduped, "error": error, "aligned": aligned, "usage": use, "search_error": err}
        return row

    finished = 0
    with done_path.open("a") as handle, ThreadPoolExecutor(args.workers) as pool:
        for row in pool.map(work, todo):
            handle.write(json.dumps(row) + "\n")
            handle.flush()
            done[row["id"]] = row
            finished += 1
            if finished % 25 == 0 or finished == len(todo):
                print(f"llm {finished}/{len(todo)}", flush=True)

    nbest = {}
    examples = []
    for qa, _pdf, _query, _ctx in jobs:
        row = done.get(qa["id"])
        preds = row["predictions"] if row else [{"text": "", "probability": 0.0}]
        nbest[qa["id"]] = preds
        if row:
            usage["prompt_tokens"] += row["usage"]["prompt_tokens"]
            usage["completion_tokens"] += row["usage"]["completion_tokens"]
            usage["cost"] += row["usage"]["cost"]
            usage["errors"] += int(bool(row.get("error")))
            usage["aligned"] += row.get("aligned") or 0
            usage["kept_spans"] += sum(1 for p in preds if p.get("text"))
            if len(examples) < 6 and any(p.get("text") for p in preds):
                examples.append({"id": qa["id"], "predictions": preds[:3], "error": row.get("error")})

    gold = gold_of(kept)
    # Questions the index could not cover are absent from nbest. Score only ids we asked.
    metrics = score_nbest(nbest, gold)
    thesis = None
    if args.clauses_csv:
        import thesis_metrics as tm

        titles = {contract["_title"] for contract in kept}
        pairs = tm.load_pairs(args.clauses_csv, titles)
        pred_spans = {}
        for question_id, items in nbest.items():
            pred_spans[tm.split_question_id(question_id)] = [item["text"] for item in items if item.get("text")]
        thesis = tm.score(pairs, pred_spans)
    nbest_path = args.out.with_suffix(".nbest.json")
    nbest_path.write_text(json.dumps(nbest))
    summary = {
        "model": args.model,
        "contracts": len(kept),
        "questions": len(jobs),
        "missing_pdf": missing,
        "fuzzy_pdf_matches": fuzzy,
        "retrieve_k": args.retrieve_k,
        "page_overlap_tokens": args.page_overlap,
        "usage": usage,
        "metrics": metrics,
        "examples": examples,
        "nbest": str(nbest_path),
    }
    if thesis is not None:
        summary["thesis_metrics"] = thesis
    args.out.write_text(json.dumps(summary, indent=2) + "\n")
    shown = ["model", "contracts", "questions", "usage", "metrics"]
    if "thesis_metrics" in summary:
        shown.append("thesis_metrics")
    print(json.dumps({k: summary[k] for k in shown}, indent=2))
    print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
