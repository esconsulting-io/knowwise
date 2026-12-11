#!/usr/bin/env bash
# Download the Apollo mission reports used in the README demo.
# They are public domain NASA documents from the NASA Technical Reports Server.
#
# Usage: docs/demo/fetch-pdfs.sh [DEST]   (default: /tmp/kw-demo/apollo)
set -euo pipefail

dest="${1:-/tmp/kw-demo/apollo}"
mkdir -p "$dest"

reports=(
  "apollo-11:19700008096"
  "apollo-12:19760072997"
  "apollo-13:19710003598"
  "apollo-16:19720026127"
  "apollo-17:19730015117"
)

for entry in "${reports[@]}"; do
  name="${entry%%:*}"
  id="${entry##*:}"
  out="$dest/$name-mission-report.pdf"
  if [[ -s "$out" ]]; then
    echo "have $out"
    continue
  fi
  echo "fetch $out"
  curl -fsSL -o "$out" "https://ntrs.nasa.gov/api/citations/$id/downloads/$id.pdf"
done
