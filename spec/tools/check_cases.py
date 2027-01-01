"""Offline validator for DTL and DQL spec case JSON files and go_tests.json."""

from __future__ import annotations

import argparse
import json
import pathlib
import sys

TOOLS_DIR = pathlib.Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from common import (  # noqa: E402
    DEFAULT_CASES_DIR,
    DEFAULT_DQL_SPEC,
    DEFAULT_DTL_SPEC,
    differs_entries_for_dql,
    differs_entries_for_dtl,
    find_machine_paths,
    parse_spec_table_details,
    sha256_file,
    tag_nondeterministic,
)

VALID_DQL_GO = frozenset({"same", "differs", "skip"})
VALID_NONDET = frozenset({"clock", "random"})


def _validate_dtl_case(label: str, item: object, seen: set[str], errors: list[str], require_nondet: bool) -> None:
    if not isinstance(item, dict):
        errors.append(f"{label}: case must be an object")
        return
    name = item.get("name")
    if not isinstance(name, str) or not name.strip():
        errors.append(f"{label}: missing or empty name")
    elif name in seen:
        errors.append(f"{label}: duplicate case name {name!r}")
    else:
        seen.add(name)
    source = item.get("source")
    if not isinstance(source, str):
        errors.append(f"{label} ({name}): source must be a string")
    if "nondeterministic" in item and item["nondeterministic"] not in VALID_NONDET:
        errors.append(f"{label} ({name}): invalid nondeterministic tag {item['nondeterministic']!r}")
    if require_nondet and label.endswith("stdlib.json"):
        expected_tag = tag_nondeterministic(item)
        if expected_tag is not None and item.get("nondeterministic") != expected_tag:
            errors.append(f"{label} ({name}): expected nondeterministic tag {expected_tag!r}")
    has_go = isinstance(item.get("go"), dict)
    has_lotaki = item.get("only") == "lotaki" and ("answer" in item or "lotaki" in item)
    if not has_go and not has_lotaki:
        errors.append(f"{label} ({name}): missing go outcome")


def _validate_dtl_rule(label: str, item: object, seen: set[str], errors: list[str]) -> None:
    if not isinstance(item, dict):
        errors.append(f"{label}: rule must be an object")
        return
    name = item.get("name")
    if not isinstance(name, str) or not name.strip():
        errors.append(f"{label}: rule missing or empty name")
    elif name in seen:
        errors.append(f"{label}: duplicate rule name {name!r}")
    else:
        seen.add(name)
    if not isinstance(item.get("allow"), list) or not isinstance(item.get("require"), list) or not isinstance(item.get("open"), bool):
        errors.append(f"{label} ({name}): invalid allow/require/open fields")


def _validate_dql_case(label: str, item: object, seen: set[str], errors: list[str]) -> None:
    if not isinstance(item, dict):
        errors.append(f"{label}: case must be an object")
        return
    name = item.get("name")
    if not isinstance(name, str) or not name.strip():
        errors.append(f"{label}: missing or empty name")
    elif name in seen:
        errors.append(f"{label}: duplicate case name {name!r}")
    else:
        seen.add(name)
    if not any(k in item for k in ("text", "document", "raw")):
        errors.append(f"{label} ({name}): missing text/document/raw")
    if item.get("go") not in VALID_DQL_GO:
        errors.append(f"{label} ({name}): invalid go status {item.get('go')!r}")
    if not any(k in item for k in ("expect", "standard", "error", "document")):
        errors.append(f"{label} ({name}): missing expect/standard/error/document")


def _read_json_file(path: pathlib.Path, label: str, errors: list[str]) -> tuple[str, object] | None:
    try:
        raw = path.read_bytes().decode("utf-8")
    except UnicodeDecodeError:
        errors.append(f"{label}: invalid UTF-8")
        return None
    for hit in find_machine_paths(raw):
        errors.append(f"{label}: machine-specific path {hit!r}")
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        errors.append(f"{label}: invalid JSON ({exc.msg})")
        return None
    return raw, data


def _validate_subdir(
    root: pathlib.Path,
    subdir: str,
    spec_table: dict[str, dict[str, int]],
    errors: list[str],
    require_nondet: bool,
) -> dict[str, dict[str, object]]:
    folder = root / subdir
    observed: dict[str, dict[str, object]] = {}
    if not folder.is_dir():
        errors.append(f"{subdir}: missing directory {folder}")
        for filename in sorted(spec_table):
            errors.append(f"{subdir}/{filename}: missing file")
        return observed

    disk_files = sorted(folder.glob("*.json"))
    disk_names = {p.name for p in disk_files}
    for missing in sorted(set(spec_table) - disk_names):
        errors.append(f"{subdir}/{missing}: missing file listed in spec table")
    for extra in sorted(disk_names - set(spec_table)):
        errors.append(f"{subdir}/{extra}: unexpected file not listed in spec table")

    for path in disk_files:
        label = f"{subdir}/{path.name}"
        loaded = _read_json_file(path, label, errors)
        if loaded is None:
            continue
        _, data = loaded
        if not isinstance(data, dict):
            errors.append(f"{label}: top-level JSON value must be an object")
            continue
        if type(data.get("format")) is not int or data.get("format") != 1:
            errors.append(f"{label}: format must be 1")
        cases = data.get("cases")
        rules = data.get("rules")
        if rules is not None and not isinstance(rules, list):
            errors.append(f"{label}: rules must be a list")
            rules = None
        if not isinstance(cases, list):
            errors.append(f"{label}: cases must be a list")
            continue

        seen_cases: set[str] = set()
        for item in cases:
            if subdir == "dtl":
                _validate_dtl_case(label, item, seen_cases, errors, require_nondet)
            else:
                _validate_dql_case(label, item, seen_cases, errors)
        if subdir == "dtl" and rules is not None:
            seen_rules: set[str] = set()
            for rule in rules:
                _validate_dtl_rule(label, rule, seen_rules, errors)

        differs = differs_entries_for_dtl(cases, rules) if subdir == "dtl" else differs_entries_for_dql(cases)
        total_count = len(cases) + (len(rules) if rules is not None else 0)
        if path.name in spec_table:
            spec_row = spec_table[path.name]
            if total_count != spec_row["cases"]:
                errors.append(f"{label}: spec table count mismatch (got {total_count}, spec {spec_row['cases']})")
            if subdir == "dtl" and "differs" in spec_row and len(differs) != spec_row["differs"]:
                errors.append(f"{label}: spec table differs mismatch (got {len(differs)}, spec {spec_row['differs']})")
            if subdir == "dql" and "go_same" in spec_row:
                go_counts = {
                    "go_same": sum(1 for item in cases if isinstance(item, dict) and item.get("go") == "same"),
                    "go_differs": sum(1 for item in cases if isinstance(item, dict) and item.get("go") == "differs"),
                    "go_skip": sum(1 for item in cases if isinstance(item, dict) and item.get("go") == "skip"),
                }
                for key in ("go_same", "go_differs", "go_skip"):
                    if go_counts[key] != spec_row[key]:
                        errors.append(f"{label}: spec table {key} mismatch (got {go_counts[key]}, spec {spec_row[key]})")

        info: dict[str, object] = {
            "cases": len(cases),
            "differs": len(differs),
            "differs_cases": differs,
            "sha256": sha256_file(path),
        }
        if rules is not None:
            info["rules"] = len(rules)
        observed[label] = info

    return observed


def _validate_manifest(
    root: pathlib.Path,
    observed: dict[str, dict[str, object]],
    errors: list[str],
) -> None:
    manifest_path = root / "go_tests.json"
    if not manifest_path.is_file():
        errors.append(f"missing manifest: {manifest_path}")
        return
    loaded = _read_json_file(manifest_path, "go_tests.json", errors)
    if loaded is None:
        return
    _, manifest = loaded
    if not isinstance(manifest, dict):
        errors.append("go_tests.json: manifest must be an object")
        return
    if type(manifest.get("schema_version")) is not int or manifest.get("schema_version") != 1:
        errors.append(f"go_tests.json: schema_version must be 1 (got {manifest.get('schema_version')!r})")
    for key in ("dtl_go_commit", "dql_go_commit", "go_version"):
        if not isinstance(manifest.get(key), str) or not manifest[key].strip():
            errors.append(f"go_tests.json: missing {key}")
    files = manifest.get("files")
    if not isinstance(files, dict):
        errors.append("go_tests.json: manifest files must be an object")
    else:
        for extra in sorted(set(files) - set(observed)):
            errors.append(f"go_tests.json: manifest extra file {extra}")
        for missing in sorted(set(observed) - set(files)):
            errors.append(f"go_tests.json: manifest missing file {missing}")
        for rel in sorted(set(files) & set(observed)):
            entry = files[rel]
            actual = observed[rel]
            if not isinstance(entry, dict):
                errors.append(f"go_tests.json ({rel}): manifest entry must be an object")
                continue
            for field in ("sha256", "cases", "rules", "differs", "differs_cases"):
                if field in actual or field in entry:
                    if entry.get(field) != actual.get(field):
                        errors.append(f"go_tests.json ({rel}): {field} mismatch")
    totals = manifest.get("totals")
    if not isinstance(totals, dict):
        errors.append("go_tests.json: manifest totals must be an object")
    else:
        dtl_items = [info for rel, info in observed.items() if rel.startswith("dtl/")]
        dql_items = [info for rel, info in observed.items() if rel.startswith("dql/")]
        dtl_cases = sum(int(i["cases"]) + int(i.get("rules", 0)) for i in dtl_items)
        dql_cases = sum(int(i["cases"]) for i in dql_items)
        expected_totals = {
            "all_cases": dtl_cases + dql_cases,
            "all_files": len(dtl_items) + len(dql_items),
            "dql_cases": dql_cases,
            "dql_files": len(dql_items),
            "dtl_cases": dtl_cases,
            "dtl_files": len(dtl_items),
        }
        if totals != expected_totals:
            errors.append(f"go_tests.json: totals mismatch (got {totals}, expected {expected_totals})")


def validate_cases(
    cases_dir: str | pathlib.Path = DEFAULT_CASES_DIR,
    dtl_spec: str | pathlib.Path = DEFAULT_DTL_SPEC,
    dql_spec: str | pathlib.Path = DEFAULT_DQL_SPEC,
    *,
    allow_missing_manifest: bool = False,
) -> list[str]:
    """Validate all DTL/DQL case files and go_tests.json offline, returning error lines."""
    root = pathlib.Path(cases_dir)
    errors: list[str] = []
    manifest_present = (root / "go_tests.json").is_file()
    dtl_table = parse_spec_table_details(dtl_spec)
    dql_table = parse_spec_table_details(dql_spec)
    observed: dict[str, dict[str, object]] = {}
    observed.update(_validate_subdir(root, "dtl", dtl_table, errors, require_nondet=manifest_present))
    observed.update(_validate_subdir(root, "dql", dql_table, errors, require_nondet=False))
    if not allow_missing_manifest or manifest_present:
        _validate_manifest(root, observed, errors)
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Validate DTL and DQL case files offline.")
    parser.add_argument("--cases-dir", default=str(DEFAULT_CASES_DIR))
    parser.add_argument("--dtl-spec", default=str(DEFAULT_DTL_SPEC))
    parser.add_argument("--dql-spec", default=str(DEFAULT_DQL_SPEC))
    parser.add_argument("--allow-missing-manifest", action="store_true")
    args = parser.parse_args(argv)
    errors = validate_cases(
        args.cases_dir,
        args.dtl_spec,
        args.dql_spec,
        allow_missing_manifest=args.allow_missing_manifest,
    )
    if errors:
        for line in errors:
            print(line, file=sys.stderr)
        return 1
    dtl_count = len(list((pathlib.Path(args.cases_dir) / "dtl").glob("*.json")))
    dql_count = len(list((pathlib.Path(args.cases_dir) / "dql").glob("*.json")))
    print(f"ok: {dtl_count} dtl files, {dql_count} dql files")
    return 0


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())
