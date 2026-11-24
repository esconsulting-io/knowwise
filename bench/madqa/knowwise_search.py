#!/usr/bin/env python3
"""Thin wrapper around the knowwise CLI. Keyword queries only."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path


def find_binary() -> str:
    override = os.environ.get("KNOWWISE_BIN")
    if override:
        return override
    here = Path(__file__).resolve()
    # The most recently built of the release and debug binaries, so a stale
    # debug build does not shadow a fresh release build or the other way round.
    candidates = [
        here.parents[2] / "target" / "release" / "knowwise",
        here.parents[2] / "target" / "debug" / "knowwise",
    ]
    built = [c for c in candidates if c.is_file()]
    if built:
        return str(max(built, key=lambda c: c.stat().st_mtime))
    found = shutil.which("knowwise")
    if found:
        return found
    raise SystemExit("knowwise binary not found. Build it or set KNOWWISE_BIN.")


def search(root: Path, query: str, limit: int = 5) -> dict:
    """Run `knowwise search` and return the JSON object."""
    proc = subprocess.run(
        [
            find_binary(),
            "--root",
            str(root),
            "--format",
            "json",
            "search",
            "--no-refresh",
            "--limit",
            str(limit),
            # A query word that starts with "-" must not be read as a flag.
            "--",
            query,
        ],
        check=False,
        capture_output=True,
        text=True,
    )
    if proc.returncode not in (0, 1):
        raise RuntimeError(proc.stderr.strip() or proc.stdout.strip())
    return json.loads(proc.stdout)


def page_of(hit: dict) -> int | None:
    locator = hit.get("locator") or {}
    if "page" in locator:
        return int(locator["page"])
    return None


def as_whoosh(root: Path, query: str, top_k: int) -> list[dict]:
    """Variant B shape: `{file, page_number, total_pages}`. KnowWise does not
    report a page count, so `total_pages` is null rather than invented."""
    body = search(root, query, top_k)
    rows = []
    for hit in body.get("hits", [])[:top_k]:
        page = page_of(hit) or 1
        rows.append(
            {
                "file": hit["path"],
                "page_number": page,
                "total_pages": None,
            }
        )
    return rows
