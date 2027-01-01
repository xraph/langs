"""Shared offline helpers for DTL and DQL spec case exporters and validators."""

from __future__ import annotations

import argparse
import dataclasses
import hashlib
import json
import os
import pathlib
import re
import subprocess
from typing import Any

TOOLS_DIR = pathlib.Path(__file__).resolve().parent
SPEC_DIR = TOOLS_DIR.parent
DEFAULT_CASES_DIR = SPEC_DIR / "cases"
DEFAULT_DTL_SPEC = SPEC_DIR / "dtl.md"
DEFAULT_DQL_SPEC = SPEC_DIR / "dql.md"
DEFAULT_DTL_LEFTOVER = TOOLS_DIR / "dtl" / "leftover_probes.json"
DEFAULT_DQL_SUM = TOOLS_DIR / "dql" / "h" / "go.sum"

OFFLINE_GO_ENV = {
    "GOTOOLCHAIN": "local",
    "GOPROXY": "off",
    "GONOPROXY": "none",
    "GOVCS": "*:off",
    "GOWORK": "off",
    "TZ": "UTC",
}

NONDETERMINISTIC_FUNCTIONS = {
    "now": "clock",
    "today": "clock",
    "time::now": "clock",
    "random": "random",
    "random_int": "random",
    "id::uuid": "random",
}

_NONDET_RE = re.compile(
    r"(?<![A-Za-z0-9_:])(time::now|id::uuid|random_int|random|today|now)\s*\("
)

DQL_LEFTOVER_PROBES: tuple[tuple[str, str], ...] = (
    ("limit 5 of them", "source asset | limit 5 of them"),
    ("select a b", "source asset | select a b"),
    ("sort x up", "source asset | sort x up"),
)

MACHINE_PATH_RE = re.compile(
    r"/(?:Users|home)/[^/\s\"'`]+/|/private/" + r"tmp(?:/|$)|/var/" + r"folders/[^/\s\"'`]+/|C:\\{1,2}Users\\{1,2}"
)

_SPEC_TABLE_ROW_RE = re.compile(
    r"^\| `([a-z_]+\.json)` \| ([0-9,]+) \|(?: ([0-9,]+) \|(?: ([0-9,]+) \| ([0-9,]+) \|)?)?",
    re.MULTILINE,
)


@dataclasses.dataclass(frozen=True)
class ExportConfig:
    dtl_go_dir: str
    dql_go_dir: str
    out_dir: str
    dtl_baseline_go_dir: str = ""
    preflight_only: bool = False


def offline_go_env(base: dict[str, str] | None = None) -> dict[str, str]:
    """Return a copy of base (or os.environ) with offline Go and UTC settings."""
    env = dict(os.environ if base is None else base)
    env.update(OFFLINE_GO_ENV)
    return env


def find_machine_paths(text: str) -> list[str]:
    """Return machine-specific home or temp directory paths found in text."""
    return [match.group(0) for match in MACHINE_PATH_RE.finditer(text)]


def validate_go_dir(path_str: str, env_var: str) -> pathlib.Path:
    """Validate that a Go checkout path is provided, exists, and has go.mod."""
    if not path_str:
        raise ValueError(f"{env_var} is required")
    path = pathlib.Path(path_str).expanduser().resolve()
    if not path.is_dir():
        raise ValueError(f"{env_var} is not a directory: {path}")
    if not (path / "go.mod").is_file():
        raise ValueError(f"{env_var} has no go.mod: {path}")
    return path


def run_offline(
    cmd: list[str],
    *,
    cwd: str | os.PathLike[str] | None = None,
    input_text: str | None = None,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    """Run a subprocess with offline Go environment variables enforced."""
    return subprocess.run(
        cmd,
        cwd=str(cwd) if cwd is not None else None,
        input=input_text,
        capture_output=True,
        text=True,
        env=offline_go_env(env),
        check=False,
    )


def git_commit(repo_dir: str | os.PathLike[str]) -> str:
    """Return HEAD commit hash for repo_dir, raising RuntimeError on failure."""
    res = run_offline(["git", "-C", str(repo_dir), "rev-parse", "HEAD"])
    if res.returncode != 0:
        raise RuntimeError(f"git rev-parse failed for {repo_dir}: {res.stderr.strip()}")
    return res.stdout.strip()


def go_version(env: dict[str, str] | None = None) -> str:
    """Return local go version output using offline Go environment."""
    res = run_offline(["go", "version"], env=env)
    if res.returncode != 0:
        raise RuntimeError(f"go version failed: {res.stderr.strip()}")
    return res.stdout.strip()


def sha256_file(path: str | os.PathLike[str]) -> str:
    """Return lowercase hex SHA-256 digest of file bytes."""
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def write_canonical_json(path: str | os.PathLike[str], data: Any) -> None:
    """Write UTF-8 JSON with sorted keys, 2-space indent, and trailing newline."""
    target = pathlib.Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    text = json.dumps(data, sort_keys=True, ensure_ascii=False, indent=2) + "\n"
    target.write_text(text, encoding="utf-8", newline="\n")


def write_canonical_case_file(
    path: str | os.PathLike[str],
    header: dict[str, Any],
    cases: list[dict[str, Any]],
    rules: list[dict[str, Any]] | None = None,
) -> None:
    """Write a case JSON file with sorted keys, stable line layout, and trailing newline."""
    target = pathlib.Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    ordered_header = {"format": header.get("format", 1)}
    for key in sorted(header):
        if key != "format":
            ordered_header[key] = header[key]
    parts = [f"{json.dumps(k)}: {json.dumps(v, sort_keys=True, ensure_ascii=False)}," for k, v in ordered_header.items()]
    case_lines = ",\n".join(json.dumps(c, sort_keys=True, ensure_ascii=False) for c in cases)
    body = "{\n" + "\n".join(parts) + '\n"cases": [\n' + case_lines + "\n]"
    if rules is not None:
        rule_lines = ",\n".join(json.dumps(r, sort_keys=True, ensure_ascii=False) for r in rules)
        body += ',\n"rules": [\n' + rule_lines + "\n]"
    body += "\n}\n"
    target.write_text(body, encoding="utf-8", newline="\n")


def tag_nondeterministic(case_obj: dict[str, Any]) -> str | None:
    """Return 'clock' or 'random' if case_obj's source calls a nondeterministic function."""
    source = str(case_obj.get("source", ""))
    found = {NONDETERMINISTIC_FUNCTIONS[m.group(1)] for m in _NONDET_RE.finditer(source)}
    if "clock" in found:
        return "clock"
    if "random" in found:
        return "random"
    return None


def load_dtl_leftover_cases(leftover_path: str | os.PathLike[str] = DEFAULT_DTL_LEFTOVER) -> list[dict[str, Any]]:
    """Load the DTL leftover-text probe cases (differs == 'D1') from leftover_probes.json or leftover.json."""
    data = json.loads(pathlib.Path(leftover_path).read_text(encoding="utf-8"))
    cases = [c for c in data["cases"] if c.get("differs") == "D1"]
    if not cases:
        raise ValueError(f"no D1 leftover probe cases found in {leftover_path}")
    return cases


def check_dtl_leftover_results(
    cases: list[dict[str, Any]],
    results: list[dict[str, Any]],
) -> list[tuple[str, str, dict[str, Any]]]:
    """Return DTL leftover cases that Go did not reject with a parse error."""
    if not cases:
        raise ValueError("DTL leftover probe list must not be empty")
    if len(cases) != len(results):
        raise ValueError(f"DTL leftover result count mismatch: expected {len(cases)}, got {len(results)}")
    failures: list[tuple[str, str, dict[str, Any]]] = []
    for case, result in zip(cases, results):
        err = result.get("error")
        if not isinstance(err, dict) or err.get("stage") != "parse":
            failures.append((case["name"], case["source"], result))
    return failures


def check_dql_leftover_results(
    probes: tuple[tuple[str, str], ...] | list[tuple[str, str]],
    results: list[dict[str, Any]],
) -> list[tuple[str, str, dict[str, Any]]]:
    """Return DQL leftover probes that Go did not reject with an error."""
    if not probes:
        raise ValueError("DQL leftover probe list must not be empty")
    if len(probes) != len(results):
        raise ValueError(f"DQL leftover result count mismatch: expected {len(probes)}, got {len(results)}")
    failures: list[tuple[str, str, dict[str, Any]]] = []
    for (label, query), result in zip(probes, results):
        if not result.get("err"):
            failures.append((label, query, result))
    return failures


def parse_spec_table_details(doc_path: str | os.PathLike[str]) -> dict[str, dict[str, int]]:
    """Parse file counts and optional differs/same/skip columns from '## The case files'."""
    text = pathlib.Path(doc_path).read_text(encoding="utf-8")
    marker = "## The case files"
    start = text.find(marker)
    if start < 0:
        raise ValueError(f"missing section {marker!r} in {doc_path}")
    section = text[start + len(marker) :]
    next_heading = section.find("\n## ")
    if next_heading >= 0:
        section = section[:next_heading]
    rows: dict[str, dict[str, int]] = {}
    for name, count, col3, col4, col5 in _SPEC_TABLE_ROW_RE.findall(section):
        entry = {"cases": int(count.replace(",", ""))}
        if col4 and col5:
            entry["go_same"] = int(col3.replace(",", ""))
            entry["go_differs"] = int(col4.replace(",", ""))
            entry["go_skip"] = int(col5.replace(",", ""))
        elif col3:
            entry["differs"] = int(col3.replace(",", ""))
        rows[name] = entry
    return rows


def parse_spec_table(doc_path: str | os.PathLike[str]) -> dict[str, int]:
    """Parse file-to-case-count rows from the '## The case files' section of a spec markdown file."""
    return {name: row["cases"] for name, row in parse_spec_table_details(doc_path).items()}


def differs_entries_for_dtl(
    cases: list[dict[str, Any]],
    rules: list[dict[str, Any]] | None = None,
) -> list[dict[str, str]]:
    """Return sorted intentional Rust-vs-Go difference entries for a DTL case file."""
    entries: list[dict[str, str]] = []
    for item in cases:
        if not isinstance(item, dict) or not isinstance(item.get("name"), str):
            continue
        if "differs" in item:
            entries.append({"differs": str(item["differs"]), "name": item["name"]})
        elif item.get("only") == "lotaki":
            entries.append({"differs": "lotaki", "name": item["name"]})
    for rule in rules or []:
        if not isinstance(rule, dict) or not isinstance(rule.get("name"), str):
            continue
        if rule.get("only") == "lotaki":
            entries.append({"differs": "lotaki", "name": rule["name"]})
    entries.sort(key=lambda e: (e["name"], e["differs"]))
    return entries


def differs_entries_for_dql(cases: list[dict[str, Any]]) -> list[dict[str, str]]:
    """Return sorted intentional Rust-vs-Go difference entries for a DQL case file."""
    entries = [
        {"go": "differs", "name": item["name"]}
        for item in cases
        if isinstance(item, dict) and isinstance(item.get("name"), str) and item.get("go") == "differs"
    ]
    entries.sort(key=lambda e: e["name"])
    return entries


def build_manifest(
    cases_dir: str | os.PathLike[str],
    dtl_go_commit: str,
    dql_go_commit: str,
    go_ver: str,
) -> dict[str, Any]:
    """Build schema_version=1 go_tests.json manifest from exported dtl/ and dql/ JSON files."""
    root = pathlib.Path(cases_dir)
    files: dict[str, dict[str, Any]] = {}
    dtl_files = 0
    dtl_cases = 0
    dql_files = 0
    dql_cases = 0

    for subdir in ("dtl", "dql"):
        folder = root / subdir
        if not folder.is_dir():
            continue
        for path in sorted(folder.glob("*.json")):
            data = json.loads(path.read_text(encoding="utf-8"))
            cases = data.get("cases", [])
            rules = data.get("rules")
            rel = f"{subdir}/{path.name}"
            if subdir == "dtl":
                differs = differs_entries_for_dtl(cases, rules)
                entry: dict[str, Any] = {
                    "cases": len(cases),
                    "differs": len(differs),
                    "differs_cases": differs,
                    "sha256": sha256_file(path),
                }
                if rules is not None:
                    entry["rules"] = len(rules)
                dtl_files += 1
                dtl_cases += len(cases) + (len(rules) if rules is not None else 0)
            else:
                differs = differs_entries_for_dql(cases)
                entry = {
                    "cases": len(cases),
                    "differs": len(differs),
                    "differs_cases": differs,
                    "sha256": sha256_file(path),
                }
                dql_files += 1
                dql_cases += len(cases)
            files[rel] = entry

    return {
        "dql_go_commit": dql_go_commit,
        "dtl_go_commit": dtl_go_commit,
        "files": files,
        "go_version": go_ver,
        "schema_version": 1,
        "totals": {
            "all_cases": dtl_cases + dql_cases,
            "all_files": dtl_files + dql_files,
            "dql_cases": dql_cases,
            "dql_files": dql_files,
            "dtl_cases": dtl_cases,
            "dtl_files": dtl_files,
        },
    }


def format_go_mod_path(path: str | os.PathLike[str]) -> str:
    """Format a filesystem path for a go.mod replace directive, quoting whitespace or quotes."""
    raw = str(path)
    if any(ch in raw for ch in (" ", "\t", '"')):
        return json.dumps(raw)
    return raw


def write_temp_go_mod(
    work_dir: str | os.PathLike[str],
    module_name: str,
    go_ver_num: str,
    requires: list[str],
    replaces: dict[str, str | os.PathLike[str]],
    go_sum_text: str = "",
) -> pathlib.Path:
    """Write a temporary offline go.mod (and optional go.sum) inside work_dir."""
    target = pathlib.Path(work_dir)
    target.mkdir(parents=True, exist_ok=True)
    lines = [f"module {module_name}", "", f"go {go_ver_num}"]
    if requires:
        lines.append("")
        lines.append("require (")
        for req in requires:
            lines.append(f"\t{req}")
        lines.append(")")
    for mod, local_path in sorted(replaces.items()):
        lines.append("")
        lines.append(f"replace {mod} => {format_go_mod_path(local_path)}")
    mod_path = target / "go.mod"
    mod_path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    if go_sum_text:
        (target / "go.sum").write_text(go_sum_text, encoding="utf-8", newline="\n")
    return mod_path


def read_dtl_go_sum(
    dtl_go_dir: str | os.PathLike[str],
    fallback_sum_path: str | os.PathLike[str] = DEFAULT_DQL_SUM,
) -> str:
    """Read go.sum for DTL harness builds from DTL_GO_DIR or cached uuid lines."""
    own_sum = pathlib.Path(dtl_go_dir) / "go.sum"
    if own_sum.is_file():
        return own_sum.read_text(encoding="utf-8")
    lines = [
        line
        for line in pathlib.Path(fallback_sum_path).read_text(encoding="utf-8").splitlines()
        if line.startswith("github.com/google/uuid ")
    ]
    return "\n".join(lines) + ("\n" if lines else "")


def parse_export_config(
    argv: list[str] | None = None,
    env: dict[str, str] | None = None,
) -> ExportConfig:
    """Parse export CLI flags with DTL_GO_DIR, DTL_BASELINE_GO_DIR, DQL_GO_DIR, and CASE_OUT_DIR env defaults."""
    environ = os.environ if env is None else env
    parser = argparse.ArgumentParser(description="Export DTL and DQL Go test cases offline.")
    parser.add_argument("--dtl-go-dir", default=environ.get("DTL_GO_DIR", ""))
    parser.add_argument("--dtl-baseline-go-dir", default=environ.get("DTL_BASELINE_GO_DIR", ""))
    parser.add_argument("--dql-go-dir", default=environ.get("DQL_GO_DIR", ""))
    parser.add_argument("--out-dir", default=environ.get("CASE_OUT_DIR", str(DEFAULT_CASES_DIR)))
    parser.add_argument("--preflight-only", action="store_true")
    args = parser.parse_args(argv)
    return ExportConfig(
        dtl_go_dir=args.dtl_go_dir,
        dql_go_dir=args.dql_go_dir,
        out_dir=args.out_dir,
        dtl_baseline_go_dir=args.dtl_baseline_go_dir,
        preflight_only=args.preflight_only,
    )
