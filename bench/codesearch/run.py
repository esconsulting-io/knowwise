#!/usr/bin/env python3
"""SWE-bench Lite localization harness for KnowWise.

Reads instances prepared by fetch.sh. Does not download data. One worktree
per repository is checked out at each instance's base commit and indexed
incrementally, which is the same index a from-scratch `knowwise up` would
produce for that tree. Search uses `--no-refresh`.

File Acc@k is 1 when every gold file is inside the top k. A file's score is
the best hit score in that file. Function labels come from the hit's
`symbol` when KnowWise provides one, otherwise from the enclosing Python
def or class on that line.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import statistics
import subprocess
import time
from collections import defaultdict
from pathlib import Path

QUERY_CHARS = 4000
HIT_LIMIT = 200
DEF_RE = re.compile(r"^(\s*)(?:async\s+def|def|class)\s+(\w+)")
IDENT_RE = re.compile(
    r"`([^`]{2,80})`"
    r"|\b[A-Za-z_][\w]*(?:[.][A-Za-z_]\w*)+\b"
    r"|\b[a-z]+(?:_[a-z0-9]+)+\b"
    r"|\b[A-Z][a-z0-9]+(?:[A-Z][a-z0-9]+)+\b"
)
STOP = {
    "the", "a", "an", "of", "to", "and", "or", "in", "is", "it", "for", "on",
    "with", "as", "by", "at", "from", "this", "that", "be", "are", "was",
    "were", "not", "but", "if", "then", "than", "so", "we", "you", "they",
    "i", "can", "could", "should", "would", "when", "which", "what", "how",
}


def load_instances(path: Path) -> list[dict]:
    rows = []
    with path.open(encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if line:
                rows.append(json.loads(line))
    return rows


def gold_of(instance: dict) -> tuple[list[str], list[tuple[str, str]]]:
    files: list[str] = []
    funcs: list[tuple[str, str]] = []
    seen_f: set[str] = set()
    seen_fn: set[tuple[str, str]] = set()
    for item in instance["edit_functions"]:
        path, _, qual = item.partition(":")
        path = path.strip()
        qual = qual.strip()
        if path and path not in seen_f:
            seen_f.add(path)
            files.append(path)
        key = (path, qual)
        if path and qual and key not in seen_fn:
            seen_fn.add(key)
            funcs.append(key)
    return files, funcs


def mirror_name(repo: str) -> str:
    return repo.replace("/", "-") + ".git"


def checkout(mirror: Path, dest: Path, commit: str) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["git", "-C", str(mirror), "worktree", "prune"],
        check=False,
        capture_output=True,
        text=True,
    )
    if not dest.exists():
        subprocess.run(
            [
                "git",
                "-C",
                str(mirror),
                "worktree",
                "add",
                "--force",
                "--detach",
                str(dest),
                commit,
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        return
    subprocess.run(
        ["git", "-C", str(dest), "checkout", "--detach", "--force", commit],
        check=True,
        capture_output=True,
        text=True,
    )
    subprocess.run(
        ["git", "-C", str(dest), "clean", "-fdq"],
        check=True,
        capture_output=True,
        text=True,
    )


def run_kw(binary: Path, args: list[str], stdin: str | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(binary), *args],
        input=stdin,
        capture_output=True,
        text=True,
        check=False,
    )


def index_tree(binary: Path, root: Path, index_dir: Path) -> tuple[float, int]:
    index_dir.mkdir(parents=True, exist_ok=True)
    started = time.perf_counter()
    proc = run_kw(
        binary,
        ["--root", str(root), "--index-dir", str(index_dir), "--format", "json", "up"],
    )
    if proc.returncode not in (0, 6):
        # A half-written index (segment merge race on 0.3.0) is not reusable.
        shutil.rmtree(index_dir, ignore_errors=True)
        index_dir.mkdir(parents=True, exist_ok=True)
        proc = run_kw(
            binary,
            [
                "--root",
                str(root),
                "--index-dir",
                str(index_dir),
                "--format",
                "json",
                "up",
                "--rebuild",
            ],
        )
    elapsed = time.perf_counter() - started
    if proc.returncode not in (0, 6):
        raise RuntimeError(
            (proc.stderr.strip() or proc.stdout[-800:]) + f"\nexit {proc.returncode}"
        )
    size = 0
    for dirpath, _, files in os.walk(index_dir):
        for name in files:
            try:
                size += (Path(dirpath) / name).stat().st_size
            except OSError:
                pass
    return elapsed, size


def search(binary: Path, root: Path, index_dir: Path, query: str) -> tuple[dict, float]:
    started = time.perf_counter()
    proc = run_kw(
        binary,
        [
            "--root",
            str(root),
            "--index-dir",
            str(index_dir),
            "--format",
            "json",
            "search",
            "--no-refresh",
            "--limit",
            str(HIT_LIMIT),
            "-",
        ],
        stdin=query,
    )
    wall = (time.perf_counter() - started) * 1000
    if proc.returncode not in (0, 1):
        raise RuntimeError(proc.stderr.strip() or proc.stdout[-500:])
    if not proc.stdout.strip():
        return {"hits": [], "took_ms": wall}, wall
    body = json.loads(proc.stdout)
    return body, wall


def line_of(hit: dict) -> int | None:
    loc = hit.get("locator") or {}
    for key in ("line_start", "paragraph_start"):
        if isinstance(loc.get(key), int):
            return int(loc[key])
    return None


def enclosing_symbol(text: str, line_no: int) -> str | None:
    """Innermost def/class whose body contains line_no. Python only."""
    defs: list[tuple[int, int, str, str]] = []
    for i, line in enumerate(text.splitlines(), 1):
        match = DEF_RE.match(line)
        if not match:
            continue
        indent = len(match.group(1).expandtabs(4))
        name = match.group(2)
        kind = "class" if line.lstrip().startswith("class ") else "def"
        defs.append((i, indent, name, kind))
    if not defs:
        return None
    ends = []
    for idx, (start, indent, _name, _kind) in enumerate(defs):
        end = len(text.splitlines())
        for nxt, nindent, _, _ in defs[idx + 1 :]:
            if nindent <= indent:
                end = nxt - 1
                break
        ends.append(end)
    chosen = None
    for (start, indent, name, kind), end in zip(defs, ends):
        if start <= line_no <= end:
            if chosen is None or indent >= chosen[0]:
                chosen = (indent, name, kind, start)
    if chosen is None:
        return None
    # Rebuild a Class.method path from the same containing defs.
    stack: list[tuple[int, str, str]] = []
    for (start, indent, name, kind), end in zip(defs, ends):
        if start > line_no:
            break
        if start <= line_no <= end:
            while stack and stack[-1][0] >= indent:
                stack.pop()
            stack.append((indent, name, kind))
    if not stack:
        return None
    return ".".join(name for _, name, _ in stack)


def symbol_of(hit: dict, cache: dict[str, str], root: Path) -> str | None:
    if hit.get("symbol"):
        return str(hit["symbol"])
    path = hit.get("path") or ""
    line = line_of(hit)
    if not path or line is None or not path.endswith(".py"):
        return None
    full = root / path
    if path not in cache:
        try:
            cache[path] = full.read_text(encoding="utf-8", errors="replace")
        except OSError:
            cache[path] = ""
    return enclosing_symbol(cache[path], line)


def rank_files(hits: list[dict]) -> list[str]:
    best: dict[str, float] = {}
    for hit in hits:
        path = hit.get("path")
        if not path:
            continue
        score = float(hit.get("score") or 0)
        if path not in best or score > best[path]:
            best[path] = score
    return sorted(best, key=lambda path: (-best[path], path))


def rank_functions(hits: list[dict], root: Path) -> list[tuple[str, str]]:
    cache: dict[str, str] = {}
    best: dict[tuple[str, str], float] = {}
    for hit in hits:
        path = hit.get("path") or ""
        symbol = symbol_of(hit, cache, root)
        if not path or not symbol:
            continue
        key = (path, symbol)
        score = float(hit.get("score") or 0)
        if key not in best or score > best[key]:
            best[key] = score
    return sorted(best, key=lambda key: (-best[key], key[0], key[1]))


def func_match(ranked: tuple[str, str], gold: tuple[str, str]) -> bool:
    path, symbol = ranked
    gpath, qual = gold
    if path != gpath:
        return False
    if symbol == qual:
        return True
    if symbol.endswith("." + qual) or qual.endswith("." + symbol):
        return True
    return symbol.split(".")[-1] == qual.split(".")[-1] and (
        "." not in qual or symbol.endswith(qual) or qual.endswith(symbol)
    )


def all_in(ranked: list, gold: list, k: int, match) -> bool:
    if not gold:
        return False
    top = ranked[:k]
    return all(any(match(item, g) for item in top) for g in gold)


def first_rank(ranked: list, gold: list, match) -> int | None:
    for idx, item in enumerate(ranked, 1):
        if any(match(item, g) for g in gold):
            return idx
    return None


def identifier_terms(text: str) -> list[str]:
    found: list[str] = []
    seen: set[str] = set()
    for match in IDENT_RE.finditer(text):
        term = next(group for group in match.groups() if group) if match.lastindex else match.group(0)
        term = (term or match.group(0)).strip()
        if len(term) < 3 or term.lower() in STOP:
            continue
        key = term.lower()
        if key in seen:
            continue
        seen.add(key)
        found.append(term)
        if len(found) >= 24:
            break
    return found


def ripgrep_rank(root: Path, terms: list[str]) -> list[str]:
    """Distinct literal term matches, then hit count. Same rule as rg -c -F per term."""
    if not terms:
        return []
    lowered = [term.lower() for term in terms]
    distinct: dict[str, int] = {}
    hits: dict[str, int] = {}
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [
            name
            for name in dirnames
            if name not in {".git", ".knowwise", "node_modules", ".venv", "__pycache__", "vendor", "dist"}
            and not name.startswith(".")
        ]
        for name in filenames:
            if not name.endswith(".py"):
                continue
            full = Path(dirpath) / name
            try:
                text = full.read_text(encoding="utf-8", errors="ignore").lower()
            except OSError:
                continue
            matched = 0
            count = 0
            for term in lowered:
                n = text.count(term)
                if n:
                    matched += 1
                    count += n
            if matched:
                rel = str(full.relative_to(root)).replace(os.sep, "/")
                distinct[rel] = matched
                hits[rel] = count
    return sorted(distinct, key=lambda path: (-distinct[path], -hits[path], path))


def tokenize(text: str) -> list[str]:
    return [tok for tok in re.findall(r"[A-Za-z_][A-Za-z0-9_]+", text.lower()) if tok not in STOP and len(tok) > 2]


def bm25_rank(root: Path, query: str) -> list[str]:
    docs: list[tuple[str, list[str]]] = []
    df: dict[str, int] = defaultdict(int)
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [name for name in dirnames if name not in {".git", "node_modules", ".venv", "__pycache__"} and not name.startswith(".")]
        for name in filenames:
            if not name.endswith(".py"):
                continue
            full = Path(dirpath) / name
            try:
                tokens = tokenize(full.read_text(encoding="utf-8", errors="ignore"))
            except OSError:
                continue
            if not tokens:
                continue
            rel = str(full.relative_to(root)).replace(os.sep, "/")
            docs.append((rel, tokens))
            for term in set(tokens):
                df[term] += 1
    if not docs:
        return []
    n = len(docs)
    avg = sum(len(toks) for _, toks in docs) / n
    qterms = tokenize(query)[:64]
    k1, b = 1.2, 0.75
    scored: list[tuple[float, str]] = []
    for rel, tokens in docs:
        tf: dict[str, int] = defaultdict(int)
        for tok in tokens:
            tf[tok] += 1
        score = 0.0
        dl = len(tokens)
        for term in qterms:
            freq = tf.get(term, 0)
            if not freq:
                continue
            n_q = df.get(term, 0)
            idf = math.log(1 + (n - n_q + 0.5) / (n_q + 0.5))
            score += idf * (freq * (k1 + 1)) / (freq + k1 * (1 - b + b * dl / avg))
        if score > 0:
            scored.append((score, rel))
    scored.sort(key=lambda item: (-item[0], item[1]))
    return [path for _, path in scored]


def percentile(values: list[float], p: float) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    idx = min(len(ordered) - 1, max(0, math.ceil(p / 100 * len(ordered)) - 1))
    return ordered[idx]


def acc(flags: list[bool]) -> float | None:
    if not flags:
        return None
    return 100.0 * sum(1 for flag in flags if flag) / len(flags)


def summarize(rows: list[dict], label: str) -> dict:
    def col(name: str) -> list[bool]:
        return [bool(row[name]) for row in rows if name in row and row[name] is not None]

    query_ms = [row["query_ms"] for row in rows if row.get("query_ms") is not None]
    index_s = [row["index_s"] for row in rows if row.get("index_s") is not None]
    index_b = [row["index_bytes"] for row in rows if row.get("index_bytes") is not None]
    rr = []
    for row in rows:
        rank = row.get("first_file_rank")
        if rank:
            rr.append(1.0 / rank)
        else:
            rr.append(0.0)
    return {
        "system": label,
        "n": len(rows),
        "file_acc": {
            "1": acc(col("file_at_1")),
            "3": acc(col("file_at_3")),
            "5": acc(col("file_at_5")),
        },
        "function_acc": {
            "5": acc(col("func_at_5")),
            "10": acc(col("func_at_10")),
        },
        "file_mrr": (sum(rr) / len(rr)) if rr else None,
        "query_ms": {"p50": percentile(query_ms, 50), "p95": percentile(query_ms, 95)},
        "index_seconds": {"p50": percentile(index_s, 50), "p95": percentile(index_s, 95)},
        "index_bytes": {"p50": percentile(index_b, 50), "max": max(index_b) if index_b else None},
        "ripgrep_file_acc5": acc(col("rg_file_at_5")),
        "bm25_file_acc5": acc(col("bm25_file_at_5")),
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--instances", type=Path, required=True)
    parser.add_argument("--mirrors", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--knowwise", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--label", default="knowwise")
    parser.add_argument("--limit", type=int, default=0, help="stop after this many instances (0 = all)")
    parser.add_argument("--repo", action="append", default=[], help="only these owner/name repos")
    parser.add_argument("--skip-bm25", action="store_true")
    parser.add_argument("--skip-rg", action="store_true")
    args = parser.parse_args()

    instances = load_instances(args.instances)
    if args.repo:
        wanted = set(args.repo)
        instances = [row for row in instances if row["repo"] in wanted]
    if args.limit:
        instances = instances[: args.limit]

    done: dict[str, dict] = {}
    partial = args.out.with_suffix(".partial.jsonl")
    if partial.exists():
        for line in partial.read_text(encoding="utf-8").splitlines():
            if line.strip():
                row = json.loads(line)
                done[row["instance_id"]] = row

    args.work.mkdir(parents=True, exist_ok=True)
    by_repo: dict[str, list[dict]] = defaultdict(list)
    for row in instances:
        by_repo[row["repo"]].append(row)

    results = []
    for repo, rows in by_repo.items():
        mirror = args.mirrors / mirror_name(repo)
        if not mirror.exists():
            raise SystemExit(f"missing mirror {mirror} (run fetch.sh)")
        slug = mirror_name(repo).removesuffix(".git")
        tree = args.work / slug
        index_dir = args.work / "indexes" / slug
        for instance in rows:
            if instance["instance_id"] in done:
                results.append(done[instance["instance_id"]])
                continue
            print(f"== {instance['instance_id']}", flush=True)
            checkout(mirror, tree, instance["base_commit"])
            index_s, index_bytes = index_tree(args.knowwise, tree, index_dir)
            query = (instance.get("problem_statement") or "")[:QUERY_CHARS]
            body, wall_ms = search(args.knowwise, tree, index_dir, query)
            hits = body.get("hits") or []
            files, funcs = gold_of(instance)
            ranked_files = rank_files(hits)
            ranked_funcs = rank_functions(hits, tree)
            record = {
                "instance_id": instance["instance_id"],
                "repo": repo,
                "n_gold_files": len(files),
                "n_gold_funcs": len(funcs),
                "file_at_1": all_in(ranked_files, files, 1, lambda a, b: a == b),
                "file_at_3": all_in(ranked_files, files, 3, lambda a, b: a == b),
                "file_at_5": all_in(ranked_files, files, 5, lambda a, b: a == b),
                "func_at_5": all_in(ranked_funcs, funcs, 5, func_match),
                "func_at_10": all_in(ranked_funcs, funcs, 10, func_match),
                "first_file_rank": first_rank(ranked_files, files, lambda a, b: a == b),
                "query_ms": body.get("took_ms", wall_ms),
                "wall_ms": wall_ms,
                "index_s": index_s,
                "index_bytes": index_bytes,
                "top_files": ranked_files[:5],
            }
            if not args.skip_rg:
                rg = ripgrep_rank(tree, identifier_terms(query))
                record["rg_file_at_5"] = all_in(rg, files, 5, lambda a, b: a == b)
            if not args.skip_bm25:
                bm = bm25_rank(tree, query)
                record["bm25_file_at_5"] = all_in(bm, files, 5, lambda a, b: a == b)
            results.append(record)
            done[record["instance_id"]] = record
            partial.parent.mkdir(parents=True, exist_ok=True)
            with partial.open("a", encoding="utf-8") as handle:
                handle.write(json.dumps(record) + "\n")
            summary = summarize(results, args.label)
            print(
                f"   file@5 {summary['file_acc']['5']:.2f}  n={summary['n']}  "
                f"q={record['query_ms']:.1f}ms  idx={index_s:.1f}s",
                flush=True,
            )

    summary = summarize(results, args.label)
    summary["instances"] = results
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({k: v for k, v in summary.items() if k != "instances"}, indent=2))


if __name__ == "__main__":
    main()
