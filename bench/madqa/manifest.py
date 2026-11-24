#!/usr/bin/env python3
"""Run manifest. Pins the revisions a later comparison has to match."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

MADQA_COMMIT = "978fa76"
HF_REVISION = "ac23a32"
PAPER_T = 10
PAPER_K = 5
OFFICIAL_CLI_T = 5
OFFICIAL_CLI_K = 3


def knowwise_version(binary: str) -> str:
    proc = subprocess.run([binary, "version"], check=False, capture_output=True, text=True)
    return (proc.stdout or proc.stderr).strip()


def write_manifest(path: Path, binary: str, variant: str, model: str, prompt: str) -> None:
    body = {
        "madqa_commit": MADQA_COMMIT,
        "hf_revision": HF_REVISION,
        "knowwise": knowwise_version(binary),
        "variant": variant,
        "model": model,
        "T": PAPER_T,
        "k": PAPER_K,
        "official_cli_defaults": {"T": OFFICIAL_CLI_T, "k": OFFICIAL_CLI_K},
        "temperature": 0,
        "prompt": prompt,
        "note": "Paper uses T=10 k=5. The official sample CLI defaults are T=5 k=3.",
    }
    path.write_text(json.dumps(body, indent=2) + "\n")
