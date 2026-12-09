#!/usr/bin/env bash
# Download the SWE-bench Lite localization inputs and bare repo mirrors.
# bench/codesearch/run.py does not download anything; run this first.
# Checkouts, indexes, and the dataset stay outside the git repo.
set -euo pipefail

ROOT="${KNOWWISE_BENCH_ROOT:-/tmp/knowwise-bench}"
mkdir -p "$ROOT/mirrors" "$ROOT/data"

PARQUET="$ROOT/data/swebench_lite.parquet"
if [[ ! -s "$PARQUET" ]]; then
  curl -fL --retry 3 -o "$PARQUET" \
    "https://huggingface.co/datasets/czlll/SWE-bench_Lite/resolve/main/data/test-00000-of-00001.parquet"
fi

python3 - "$PARQUET" "$ROOT/data/instances.jsonl" << 'PY'
import json, sys
import duckdb
src, dest = sys.argv[1], sys.argv[2]
con = duckdb.connect()
rows = con.execute(
    """
    select instance_id, repo, base_commit, problem_statement, edit_functions
    from read_parquet(?)
    where len(edit_functions) > 0
    order by repo, instance_id
    """,
    [src],
).fetchall()
with open(dest, "w", encoding="utf-8") as out:
    for instance_id, repo, base_commit, problem, edit in rows:
        out.write(json.dumps({
            "instance_id": instance_id,
            "repo": repo,
            "base_commit": base_commit,
            "problem_statement": problem,
            "edit_functions": list(edit),
        }, ensure_ascii=False) + "\n")
print(f"wrote {len(rows)} instances to {dest}")
PY

repos=(
  django/django
  sympy/sympy
  matplotlib/matplotlib
  scikit-learn/scikit-learn
  sphinx-doc/sphinx
  pytest-dev/pytest
  astropy/astropy
  psf/requests
  pylint-dev/pylint
  pydata/xarray
  mwaskom/seaborn
  pallets/flask
)

for repo in "${repos[@]}"; do
  name="${repo//\//-}"
  dest="$ROOT/mirrors/$name.git"
  if [[ -d "$dest" ]]; then
    echo "mirror $name"
    continue
  fi
  echo "clone $repo"
  git clone --filter=blob:none --bare "https://github.com/$repo.git" "$dest"
done

echo "ready: $ROOT"
