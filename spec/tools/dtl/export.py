"""Portable offline exporter for DTL test cases."""

from __future__ import annotations

import pathlib
import sys
import tempfile

DTL_TOOLS_DIR = pathlib.Path(__file__).resolve().parent
TOOLS_DIR = DTL_TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from common import run_offline  # noqa: E402


def export_dtl_cases(
    caserun_bin: str | pathlib.Path,
    regdump_bin: str | pathlib.Path,
    out_dir: str | pathlib.Path,
    *,
    baseline_bin: str | pathlib.Path | None = None,
) -> None:
    """Run regdump, gen.py, and gen2.py offline into out_dir/dtl."""
    if baseline_bin is None:
        raise ValueError("baseline_bin is required so D1/G1/G2 differs tags are not dropped")
    if pathlib.Path(baseline_bin).resolve() == pathlib.Path(caserun_bin).resolve():
        raise ValueError("baseline_bin must differ from caserun_bin so D1/G1/G2 differs tags are not dropped")
    dest = pathlib.Path(out_dir)
    with tempfile.TemporaryDirectory(prefix="dtl-export-") as td:
        harness = pathlib.Path(td)
        reg_path = harness / "registry.json"
        stats_path = harness / "stats.json"

        reg = run_offline([str(regdump_bin)])
        if reg.returncode != 0:
            raise RuntimeError(f"regdump failed: {reg.stderr.strip()}")
        reg_path.write_text(reg.stdout, encoding="utf-8", newline="\n")

        env = {
            "DTL_GO_HARNESS": str(harness),
            "DTL_RUN_BIN": str(baseline_bin),
            "DTL_FIX_BIN": str(caserun_bin),
            "DTL_REGISTRY_JSON": str(reg_path),
            "DTL_STATS_PATH": str(stats_path),
            "CASE_OUT_DIR": str(dest),
            "PYTHONHASHSEED": "0",
        }
        for script in ("gen.py", "gen2.py"):
            res = run_offline([sys.executable, "-B", str(DTL_TOOLS_DIR / script)], cwd=DTL_TOOLS_DIR, env=env)
            if res.returncode != 0:
                raise RuntimeError(f"dtl/{script} failed: {res.stderr.strip()}")
