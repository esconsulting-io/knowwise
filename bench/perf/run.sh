#!/usr/bin/env bash
# Time an index and a search on a synthetic text corpus.
# Default is 200 files. Pass --count 10000 to exercise the large-corpus target.
# The generated tree is not committed.
set -euo pipefail
count=200
while [[ $# -gt 0 ]]; do
  case "$1" in
    --count) count="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
for i in $(seq 1 "$count"); do
  printf 'Document %s discusses indemnification and the liability cap of one hundred dollars.\n' "$i" > "$root/doc-$i.txt"
done
bin="${KNOWWISE_BIN:-target/debug/knowwise}"
if [[ ! -x "$bin" ]]; then
  bin="$(command -v knowwise)"
fi
echo "indexing $count files"
/usr/bin/time -f 'index %e sec' "$bin" up "$root" >/dev/null
echo "searching"
/usr/bin/time -f 'search %e sec' "$bin" --root "$root" search --no-refresh "liability cap" >/dev/null
