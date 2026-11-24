#!/usr/bin/env python3
"""Three MADQA agent variants. Dry-run uses a deterministic stand-in model."""

from __future__ import annotations

from pathlib import Path

from knowwise_search import as_whoosh, search

PAPER_T = 10
PAPER_K = 5
# Each variant below makes one keyword search per question.
SEARCH_ROUNDS = 1

# The official repository's sample agent uses T=5 and k=3. This harness follows
# the paper (T=10, k=5) and records both numbers in the manifest.


def keyword_query(question: str) -> str:
    words = []
    for raw in question.replace("?", " ").split():
        token = "".join(ch for ch in raw if ch.isalnum() or ch == "'")
        if token:
            words.append(token)
    return " ".join(words[:12])


class FakeModel:
    """No network. Cites the first PDF page the search returned."""

    name = "dry-run"

    def answer(self, question: str, hits: list[dict]) -> tuple[str, list[dict]]:
        citations = []
        for hit in hits:
            locator = hit.get("locator") or {}
            if "page" in locator:
                citations.append({"file": hit["path"], "page": locator["page"]})
        if citations and "cap" in question.lower():
            return "one hundred dollars", citations[:1]
        snippet = hits[0]["snippet"] if hits else ""
        return snippet, citations


def run_variant_a(root: Path, question: str, model: FakeModel, k: int = PAPER_K) -> dict:
    body = search(root, keyword_query(question), k)
    hits = body.get("hits", [])
    answer, citations = model.answer(question, hits)
    return {
        "answer": answer,
        "citations": citations,
        "search_history": [{"query": keyword_query(question), "hits": len(hits)}],
    }


def run_variant_b(root: Path, question: str, model: FakeModel, k: int = PAPER_K) -> dict:
    rows = as_whoosh(root, keyword_query(question), k)
    hits = [
        {"path": row["file"], "locator": {"page": row["page_number"]}, "snippet": row["file"]}
        for row in rows
    ]
    answer, citations = model.answer(question, hits)
    return {
        "answer": answer,
        "citations": citations,
        "search_history": [{"query": keyword_query(question), "engine": "knowwise", "rows": rows}],
    }


def run_variant_c(official_repo: Path | None) -> dict:
    if official_repo is None or not (official_repo / "eval" / "evaluate.py").is_file():
        return {
            "skipped": True,
            "message": "Official MADQA checkout not found. Pass --official-repo pointing at commit 978fa76.",
        }
    return {
        "skipped": False,
        "message": f"Official baseline is available at {official_repo}. Invoke it from that checkout; this harness does not send the prompts.",
    }
