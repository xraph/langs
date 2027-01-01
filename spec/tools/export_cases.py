"""Portable offline exporter with leftover-text preflight gate for DTL and DQL."""

from __future__ import annotations

import importlib.util
import json
import os
import pathlib
import shutil
import sys
import tempfile

TOOLS_DIR = pathlib.Path(__file__).resolve().parent
DTL_TOOLS_DIR = TOOLS_DIR / "dtl"
DQL_PY_DIR = TOOLS_DIR / "dql" / "py"
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from check_cases import validate_cases  # noqa: E402
from common import (  # noqa: E402
    DEFAULT_DQL_SPEC,
    DEFAULT_DTL_LEFTOVER,
    DEFAULT_DTL_SPEC,
    DQL_LEFTOVER_PROBES,
    build_manifest,
    check_dql_leftover_results,
    check_dtl_leftover_results,
    format_go_mod_path,
    git_commit,
    go_version,
    load_dtl_leftover_cases,
    parse_export_config,
    read_dtl_go_sum,
    run_offline,
    validate_go_dir,
    write_canonical_json,
    write_temp_go_mod,
)


def _load_module(name: str, path: pathlib.Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


export_dtl_cases = _load_module("dtl_export", DTL_TOOLS_DIR / "export.py").export_dtl_cases
export_dql_cases = _load_module("dql_export", DQL_PY_DIR / "export.py").export_dql_cases


def build_dtl_binaries(
    dtl_go_dir: pathlib.Path,
    dtl_work: pathlib.Path,
    targets: tuple[str, ...] = ("caserun", "regdump"),
) -> dict[str, pathlib.Path]:
    """Compile requested temporary offline DTL harness binaries inside dtl_work."""
    dtl_work.mkdir(parents=True, exist_ok=True)
    for target in targets:
        (dtl_work / target).mkdir(parents=True, exist_ok=True)
        shutil.copy2(DTL_TOOLS_DIR / "runner" / f"{target}-main.go.txt", dtl_work / target / "main.go")
    write_temp_go_mod(
        dtl_work,
        "dtlharness",
        "1.26.0",
        ["github.com/xraph/dtl v0.0.0", "github.com/google/uuid v1.6.0 // indirect"],
        {"github.com/xraph/dtl": dtl_go_dir},
        go_sum_text=read_dtl_go_sum(dtl_go_dir),
    )
    built: dict[str, pathlib.Path] = {}
    for target in targets:
        pkg = f"./{target}"
        out_bin = dtl_work / f"{target}-bin"
        res = run_offline(["go", "build", "-o", str(out_bin), pkg], cwd=dtl_work)
        if res.returncode != 0:
            raise RuntimeError(f"failed building {pkg}: {res.stderr.strip()}")
        built[target] = out_bin
    return built


def build_harnesses(
    dtl_go_dir: pathlib.Path,
    dql_go_dir: pathlib.Path,
    work_dir: pathlib.Path,
) -> tuple[pathlib.Path, pathlib.Path, pathlib.Path]:
    """Compile temporary offline Go harnesses for DTL and DQL inside work_dir."""
    dtl_bins = build_dtl_binaries(dtl_go_dir, work_dir / "dtl", targets=("caserun", "regdump"))
    caserun_bin = dtl_bins["caserun"]
    regdump_bin = dtl_bins["regdump"]

    dql_work = work_dir / "dql"
    dql_work.mkdir(parents=True, exist_ok=True)
    dql_h = TOOLS_DIR / "dql" / "h"
    for tmpl in sorted(dql_h.glob("*.go.txt")):
        shutil.copy2(tmpl, dql_work / tmpl.name[: -len(".txt")])
    mod_text = (dql_h / "go.mod.txt").read_text(encoding="utf-8")
    mod_text = (
        mod_text.replace("=> ../dql", f"=> {format_go_mod_path(dql_go_dir)}")
        .replace("=> ../dtl", f"=> {format_go_mod_path(dtl_go_dir)}")
    )
    (dql_work / "go.mod").write_text(mod_text, encoding="utf-8", newline="\n")
    shutil.copy2(dql_h / "go.sum", dql_work / "go.sum")
    h_bin = dql_work / "h"
    res = run_offline(["go", "build", "-o", str(h_bin), "."], cwd=dql_work)
    if res.returncode != 0:
        raise RuntimeError(f"failed building dql harness: {res.stderr.strip()}")

    return caserun_bin, regdump_bin, h_bin


def _parse_jsonl_output(stdout: str, runner_name: str) -> list[dict[str, object]]:
    try:
        return [json.loads(line) for line in stdout.splitlines()]
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"{runner_name} produced invalid JSON: {exc.msg}") from exc


def run_dtl_preflight(
    caserun_bin: pathlib.Path,
    leftover_path: pathlib.Path = DEFAULT_DTL_LEFTOVER,
) -> list[tuple[str, str, dict[str, object]]]:
    """Run DTL leftover-text cases against caserun_bin and return accepted failures."""
    cases = load_dtl_leftover_cases(leftover_path)
    go_keys = ("source", "input", "call", "functions", "datasets", "globals", "free", "max_depth", "timeout_ms")
    payload = "\n".join(json.dumps({k: c[k] for k in go_keys if k in c}) for c in cases) + "\n"
    res = run_offline([str(caserun_bin)], input_text=payload)
    if res.returncode != 0:
        raise RuntimeError(f"DTL preflight runner failed: {res.stderr.strip()}")
    results = _parse_jsonl_output(res.stdout, "DTL preflight runner")
    return check_dtl_leftover_results(cases, results)


def run_dql_preflight(h_bin: pathlib.Path) -> list[tuple[str, str, dict[str, object]]]:
    """Run DQL leftover-text probes against h_bin and return accepted failures."""
    payload = "\n".join(query for _, query in DQL_LEFTOVER_PROBES) + "\n"
    res = run_offline([str(h_bin), "textjson"], input_text=payload)
    if res.returncode != 0:
        raise RuntimeError(f"DQL preflight runner failed: {res.stderr.strip()}")
    results = _parse_jsonl_output(res.stdout, "DQL preflight runner")
    return check_dql_leftover_results(DQL_LEFTOVER_PROBES, results)


def commit_staged_export(staged_dir: pathlib.Path, out_dir: pathlib.Path) -> None:
    """Copy staged_dir beside out_dir and swap dtl, dql, and go_tests.json with rollback on failure."""
    out_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".export-swap-", dir=out_dir.parent) as td:
        swap_root = pathlib.Path(td)
        staged_copy = swap_root / "new"
        backup_root = swap_root / "old"
        backup_root.mkdir()
        shutil.copytree(staged_dir, staged_copy)

        moved: list[tuple[pathlib.Path, pathlib.Path | None]] = []
        try:
            for name in ("dtl", "dql", "go_tests.json"):
                target = out_dir / name
                backup: pathlib.Path | None = None
                if target.exists():
                    backup = backup_root / name
                    os.replace(target, backup)
                moved.append((target, backup))
                os.replace(staged_copy / name, target)
        except OSError:
            for target, backup in reversed(moved):
                if target.exists():
                    shutil.rmtree(target) if target.is_dir() else target.unlink()
                if backup is not None and backup.exists():
                    os.replace(backup, target)
            raise


def main(argv: list[str] | None = None) -> int:
    cfg = parse_export_config(argv)
    try:
        dtl_go_dir = validate_go_dir(cfg.dtl_go_dir, "DTL_GO_DIR")
        dql_go_dir = validate_go_dir(cfg.dql_go_dir, "DQL_GO_DIR")
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1

    with tempfile.TemporaryDirectory(prefix="lotaki-export-") as td:
        work_dir = pathlib.Path(td)
        try:
            caserun_bin, regdump_bin, h_bin = build_harnesses(dtl_go_dir, dql_go_dir, work_dir)
            dtl_fails = run_dtl_preflight(caserun_bin)
            dql_fails = run_dql_preflight(h_bin)
        except RuntimeError as exc:
            print(str(exc), file=sys.stderr)
            return 1

        if dtl_fails or dql_fails:
            for name, source, result in dtl_fails:
                print(f"DTL accepted leftover case {name!r} ({source!r}): {json.dumps(result)}", file=sys.stderr)
            for label, query, result in dql_fails:
                print(f"DQL accepted leftover case {label!r} ({query!r}): {json.dumps(result)}", file=sys.stderr)
            return 1

        if cfg.preflight_only:
            print("preflight ok: DTL and DQL both refused all leftover-text probes")
            return 0

        try:
            dtl_baseline_go_dir = validate_go_dir(cfg.dtl_baseline_go_dir, "DTL_BASELINE_GO_DIR")
            if dtl_baseline_go_dir == dtl_go_dir:
                raise ValueError("DTL_BASELINE_GO_DIR must differ from DTL_GO_DIR so D1/G1/G2 differs tags are not dropped")
        except ValueError as exc:
            print(str(exc), file=sys.stderr)
            return 1

        staged = work_dir / "staged"
        try:
            baseline_bin = build_dtl_binaries(
                dtl_baseline_go_dir,
                work_dir / "dtl_baseline",
                targets=("caserun",),
            )["caserun"]
            export_dtl_cases(caserun_bin, regdump_bin, staged, baseline_bin=baseline_bin)
            export_dql_cases(h_bin, staged)
            manifest = build_manifest(staged, git_commit(dtl_go_dir), git_commit(dql_go_dir), go_version())
            write_canonical_json(staged / "go_tests.json", manifest)
        except (RuntimeError, ValueError) as exc:
            print(str(exc), file=sys.stderr)
            return 1

        errors = validate_cases(staged, DEFAULT_DTL_SPEC, DEFAULT_DQL_SPEC)
        if errors:
            for line in errors:
                print(line, file=sys.stderr)
            return 1

        commit_staged_export(staged, pathlib.Path(cfg.out_dir))
    return 0


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())
