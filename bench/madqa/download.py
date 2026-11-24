#!/usr/bin/env python3
"""Download a MADQA split. Refuses to run until the license flag is passed.

The PDFs are not redistributed with KnowWise. This script is the only place
that talks to Hugging Face, and nothing in the test suite calls it.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

HF_DATASET = "OxRML/MADQA"
HF_REVISION = "ac23a32"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--split", default="dev", choices=["train", "dev", "test"])
    parser.add_argument("--out", type=Path, default=Path("bench/madqa/data"))
    parser.add_argument(
        "--i-understand-the-license",
        action="store_true",
        help="Required. MADQA is CC BY-NC 4.0 and the PDFs follow the DocumentCloud terms.",
    )
    args = parser.parse_args()
    if not args.i_understand_the_license:
        print(
            "Refusing to download. MADQA is CC BY-NC 4.0 and the PDFs are under the "
            "DocumentCloud terms. Re-run with --i-understand-the-license if that is acceptable.",
            file=sys.stderr,
        )
        return 2
    try:
        from datasets import load_dataset
    except ImportError:
        print("Install the `datasets` package, then re-run this command.", file=sys.stderr)
        return 2
    args.out.mkdir(parents=True, exist_ok=True)
    dataset = load_dataset(HF_DATASET, split=args.split, revision=HF_REVISION)
    dataset.save_to_disk(str(args.out / args.split))
    print(f"saved {args.split} ({len(dataset)} rows) to {args.out / args.split}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
