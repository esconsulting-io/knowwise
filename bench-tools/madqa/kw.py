"""Thin wrapper over the knowwise CLI."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def binary() -> str:
    if os.environ.get("KNOWWISE_BIN"):
        return os.environ["KNOWWISE_BIN"]
    for rel in ("target/release/knowwise", "target/debug/knowwise"):
        if (ROOT / rel).is_file():
            return str(ROOT / rel)
    found = shutil.which("knowwise")
    if found:
        return found
    raise SystemExit("knowwise binary not found; cargo build --release")


def _run(args: list[str], timeout: int = 120) -> subprocess.CompletedProcess:
    return subprocess.run([binary(), "--format", "json", *args], capture_output=True, text=True, timeout=timeout)


def index(corpus: Path) -> None:
    p = _run(["up", str(corpus)], timeout=7200)
    if p.returncode != 0:
        raise RuntimeError(p.stderr or p.stdout)


def search(corpus: Path, query: str, limit: int) -> list[dict]:
    p = _run(["--root", str(corpus), "search", "--no-refresh", "--limit", str(limit), "--", query])
    if p.returncode not in (0, 1, 3):
        raise RuntimeError(p.stderr or p.stdout)
    try:
        return json.loads(p.stdout).get("hits", [])
    except json.JSONDecodeError:
        return []


def cat(corpus: Path, file: str, page: int, max_chars: int = 6000) -> str:
    p = _run(["--root", str(corpus), "cat", f"{file}#page={page}"])
    out = p.stdout
    try:
        body = json.loads(out)
        out = body.get("markdown") or body.get("text") or body.get("content") or json.dumps(body)
    except json.JSONDecodeError:
        pass
    return (out or p.stderr)[:max_chars]
