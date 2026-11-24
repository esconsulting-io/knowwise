#!/usr/bin/env bash
# Time an index and a search on a synthetic text corpus.
# Default is 200 files. Pass --count 10000 to exercise the large-corpus target.
# Uses target/release/knowwise when it exists (build it with
# `cargo build --release -p knowwise`), else target/debug, else knowwise on
# PATH, or KNOWWISE_BIN. Timing uses the bash builtin, so it works on macOS.
# The generated tree is not committed.
set -euo pipefail
count=200
while [[ $# -gt 0 ]]; do
  case "$1" in
    --count) count="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done
bin="${KNOWWISE_BIN:-}"
if [[ -z "$bin" ]]; then
  for candidate in target/release/knowwise target/debug/knowwise; do
    if [[ -x "$candidate" ]]; then bin="$candidate"; break; fi
  done
fi
if [[ -z "$bin" ]]; then
  bin="$(command -v knowwise || true)"
fi
if [[ -z "$bin" || ! -x "$bin" ]]; then
  echo "knowwise binary not found: build it or set KNOWWISE_BIN" >&2
  exit 2
fi
case "$bin" in
  *debug*) echo "warning: timing a debug build ($bin)" >&2 ;;
esac
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
for i in $(seq 1 "$count"); do
  printf 'Document %s discusses indemnification and the liability cap of one hundred dollars.\n' "$i" > "$root/doc-$i.txt"
done
TIMEFORMAT='%R sec'
echo "indexing $count files with $bin"
time "$bin" up "$root" >/dev/null
echo "searching"
time "$bin" --root "$root" search --no-refresh "liability cap" >/dev/null
