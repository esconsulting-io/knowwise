"""Offline checks. No network and no API keys."""

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO = ROOT.parents[1]


def test_download_refuses_without_the_license_flag():
    proc = subprocess.run(
        [sys.executable, str(ROOT / "download.py"), "--split", "dev"],
        check=False,
        capture_output=True,
        text=True,
    )
    assert proc.returncode == 2
    assert "CC BY-NC" in proc.stderr


def test_dry_run_variant_a_recalls_the_fixture_page():
    proc = subprocess.run(
        [sys.executable, str(ROOT / "run.py"), "--dry-run", "--variant", "A"],
        check=False,
        capture_output=True,
        text=True,
        cwd=REPO,
    )
    assert proc.returncode == 0, proc.stderr
    payload = json.loads(proc.stdout.strip().splitlines()[-1])
    assert payload["page_recall"] == 1.0


def test_score_reads_page_zero_and_missing_pages():
    sys.path.insert(0, str(ROOT))
    from score import citation_hits

    gold = {"id": "q", "file": "a.pdf", "page": 0}
    assert citation_hits({"citations": [{"file": "a.pdf", "page": 0, "page_number": 3}]}, gold)
    assert not citation_hits({"citations": [{"file": "a.pdf"}]}, gold)
    assert not citation_hits({"citations": [{"file": "a.pdf", "page": "n/a"}]}, gold)


def test_manifest_records_the_run_settings(tmp_path=None):
    import tempfile

    out = Path(tempfile.mkdtemp()) / "results.jsonl"
    proc = subprocess.run(
        [sys.executable, str(ROOT / "run.py"), "--dry-run", "--variant", "A", "--k", "3", "--out", str(out)],
        check=False,
        capture_output=True,
        text=True,
        cwd=REPO,
    )
    assert proc.returncode == 0, proc.stderr
    manifest = json.loads(out.with_suffix(".manifest.json").read_text())
    assert manifest["k"] == 3
    assert manifest["T"] == 1
    assert manifest["paper"] == {"T": 10, "k": 5}


def test_dry_run_variant_c_skips_without_a_checkout():
    proc = subprocess.run(
        [sys.executable, str(ROOT / "run.py"), "--dry-run", "--variant", "C"],
        check=False,
        capture_output=True,
        text=True,
        cwd=REPO,
    )
    assert proc.returncode == 0
    assert "not found" in proc.stdout


if __name__ == "__main__":
    test_download_refuses_without_the_license_flag()
    test_dry_run_variant_c_skips_without_a_checkout()
    test_dry_run_variant_a_recalls_the_fixture_page()
    test_score_reads_page_zero_and_missing_pages()
    test_manifest_records_the_run_settings()
    print("ok")
