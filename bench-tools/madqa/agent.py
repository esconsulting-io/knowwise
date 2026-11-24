"""Tool-calling agent: OpenRouter chat completions + KnowWise search/cat."""
from __future__ import annotations

import json
import os
import time
from pathlib import Path

import requests

import kw

URL = "https://openrouter.ai/api/v1/chat/completions"
SYSTEM = (
    "You answer questions about a collection of PDF documents. Tools: `search` (keyword search, "
    "returns file, page and snippet; keywords only, no operators or quotes), `read_page` (full text "
    "of one page), `answer` (final). Search, read the pages that matter, then call `answer` with a "
    "short, exact answer in the document's own wording and the file/page citations that support it. "
    "If you cannot find it, answer with your best guess."
)
TOOLS = [
    {"type": "function", "function": {"name": "search", "description": "Keyword search over all documents.",
     "parameters": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}},
    {"type": "function", "function": {"name": "read_page", "description": "Read the text of one page.",
     "parameters": {"type": "object", "properties": {"file": {"type": "string"}, "page": {"type": "integer"}},
                    "required": ["file", "page"]}}},
    {"type": "function", "function": {"name": "answer", "description": "Give the final answer.",
     "parameters": {"type": "object", "properties": {"answer": {"type": "string"},
                    "citations": {"type": "array", "items": {"type": "object", "properties": {
                        "document": {"type": "string"}, "page": {"type": "integer"}}}}},
                    "required": ["answer", "citations"]}}},
]


def _token() -> str:
    tok = os.environ.get("OPENROUTER_API_TOKEN") or os.environ.get("OPENROUTER_TOKEN")
    if not tok:
        raise RuntimeError("Set OPENROUTER_API_TOKEN or OPENROUTER_TOKEN")
    return tok


def chat(model: str, messages: list[dict], retries: int = 4) -> dict:
    last_err = ""
    for i in range(retries):
        try:
            r = requests.post(URL, timeout=180,
                headers={"Authorization": "Bearer " + _token()},
                json={"model": model, "messages": messages, "tools": TOOLS, "temperature": 0})
            if r.status_code == 200 and "choices" in r.json():
                return r.json()
            last_err = f"HTTP {r.status_code}: {r.text[:300]}"
        except requests.RequestException as e:
            last_err = repr(e)
        time.sleep(2 ** i)
    raise RuntimeError(f"OpenRouter call failed ({last_err})")


def _loc(hit: dict) -> int | None:
    return (hit.get("locator") or {}).get("page")


def run_question(corpus: Path, question: str, model: str, T: int = 10, k: int = 5) -> dict:
    msgs = [{"role": "system", "content": SYSTEM}, {"role": "user", "content": question}]
    history, usage = [], {"prompt": 0, "completion": 0}
    final = None
    for step in range(T + 2):
        # After T tool rounds the model must answer.
        resp = chat(model, msgs if step <= T else msgs + [{"role": "user", "content": "Call `answer` now."}])
        u = resp.get("usage") or {}
        usage["prompt"] += u.get("prompt_tokens", 0); usage["completion"] += u.get("completion_tokens", 0)
        m = resp["choices"][0]["message"]
        msgs.append({k_: v for k_, v in m.items() if k_ in ("role", "content", "tool_calls") and v is not None})
        calls = m.get("tool_calls") or []
        if not calls:
            final = {"answer": m.get("content") or "", "citations": []}
            break
        for c in calls:
            name = c["function"]["name"]
            try:
                a = json.loads(c["function"]["arguments"] or "{}")
                if not isinstance(a, dict):
                    a = {}
            except json.JSONDecodeError:
                a = {}
            if name == "answer":
                final = {"answer": a.get("answer", ""), "citations": a.get("citations") or []}
                break
            if name == "search":
                hits = kw.search(corpus, a.get("query", ""), k)
                history.append({"query": a.get("query", ""), "num_results": len(hits)})
                out = json.dumps([{"file": h["path"], "page": _loc(h), "snippet": h.get("snippet", "")[:300]}
                                  for h in hits])
            elif name == "read_page":
                try:
                    page = int(a.get("page") or 1)
                except (TypeError, ValueError):
                    page = 1
                out = kw.cat(corpus, a.get("file", ""), page)
                history.append({"read": [a.get("file"), page]})
            else:
                out = "unknown tool"
            msgs.append({"role": "tool", "tool_call_id": c["id"], "content": out})
        if final:
            break
    final = final or {"answer": "", "citations": []}
    final["citations"] = [{"document": c.get("document") or c.get("file"), "page": c.get("page")}
                          for c in final["citations"] if isinstance(c, dict)]
    return {**final, "search_history": history, "usage": usage}
