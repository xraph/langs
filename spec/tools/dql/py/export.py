"""Portable offline exporter for DQL test cases."""

from __future__ import annotations

import json
import pathlib
import shutil
import sys
import tempfile

DQL_PY_DIR = pathlib.Path(__file__).resolve().parent
DQL_TOOLS_DIR = DQL_PY_DIR.parent
TOOLS_DIR = DQL_TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from common import DEFAULT_CASES_DIR, run_offline, write_canonical_case_file  # noqa: E402

DEFAULT_REF_DQL_DIR = DEFAULT_CASES_DIR / "dql"
DEFAULT_REF_TEXT_JSON = DEFAULT_REF_DQL_DIR / "text.json"


def carry_forward_skip_cases(
    dest_dql_dir: pathlib.Path,
    ref_dql_dir: pathlib.Path = DEFAULT_REF_DQL_DIR,
) -> None:
    """Carry forward hand-authored go='skip' DQL files and cases not emitted by emit.py."""
    if not ref_dql_dir.is_dir():
        return
    for ref_path in sorted(ref_dql_dir.glob("*.json")):
        ref_data = json.loads(ref_path.read_text(encoding="utf-8"))
        ref_cases = ref_data.get("cases", [])
        dest_path = dest_dql_dir / ref_path.name
        if not dest_path.exists():
            if ref_cases and all(c.get("go") == "skip" for c in ref_cases):
                header = {k: v for k, v in ref_data.items() if k != "cases"}
                write_canonical_case_file(dest_path, header, ref_cases)
            continue
        dest_data = json.loads(dest_path.read_text(encoding="utf-8"))
        dest_cases = dest_data.get("cases", [])
        existing_names = {c["name"] for c in dest_cases}
        extras = [c for c in ref_cases if c.get("go") == "skip" and c["name"] not in existing_names]
        if extras:
            header = {k: v for k, v in dest_data.items() if k != "cases"}
            write_canonical_case_file(dest_path, header, dest_cases + extras)


def write_p8_texts(
    dest_path: pathlib.Path,
    *,
    ref_text_json: pathlib.Path = DEFAULT_REF_TEXT_JSON,
    existing_p8: pathlib.Path | None = None,
) -> None:
    """Populate h/p8.txt from an existing file or reference text.json."""
    dest_path.parent.mkdir(parents=True, exist_ok=True)
    if existing_p8 is not None and existing_p8.is_file():
        dest_path.write_text(existing_p8.read_text(encoding="utf-8"), encoding="utf-8", newline="\n")
        return
    data = json.loads(ref_text_json.read_text(encoding="utf-8"))
    lines = [str(case["text"]) for case in data["cases"] if case.get("text")]
    dest_path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def export_dql_cases(
    h_bin: str | pathlib.Path,
    out_dir: str | pathlib.Path,
    *,
    p8_file: pathlib.Path | None = None,
    ref_dql_dir: pathlib.Path = DEFAULT_REF_DQL_DIR,
) -> None:
    """Run build.py and emit.py offline into out_dir/dql."""
    dest = pathlib.Path(out_dir)
    with tempfile.TemporaryDirectory(prefix="dql-export-") as td:
        harness = pathlib.Path(td)
        h_dir = harness / "h"
        h_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(h_bin, h_dir / "h")
        write_p8_texts(h_dir / "p8.txt", existing_p8=p8_file)

        env = {
            "DQL_GO_HARNESS": str(harness),
            "CASE_OUT_DIR": str(dest),
            "PYTHONHASHSEED": "0",
        }
        for script in ("build.py", "emit.py"):
            res = run_offline([sys.executable, "-B", str(DQL_PY_DIR / script)], cwd=DQL_PY_DIR, env=env)
            if res.returncode != 0:
                raise RuntimeError(f"dql/py/{script} failed: {res.stderr.strip()}")
    carry_forward_skip_cases(dest / "dql", ref_dql_dir=ref_dql_dir)
