# Spec case tools

These scripts export and check the JSON test cases in `docs/spec/cases/dtl/` and `docs/spec/cases/dql/`. They use only Python 3 standard library modules and your local Go toolchain, with zero network access.

## Environment variables

| Variable | Purpose |
|---|---|
| `DTL_GO_DIR` | Path to a read-only `dtl` Go checkout (must contain `go.mod`) |
| `DTL_BASELINE_GO_DIR` | Path to a read-only Go 1.6.0 baseline `dtl` checkout used for `go` values and `D1`/`G1`/`G2` comparisons during full export (must differ from `DTL_GO_DIR`; not needed for `--preflight-only`) |
| `DQL_GO_DIR` | Path to a read-only `dql` Go checkout (must contain `go.mod`) |
| `CASE_OUT_DIR` | Destination folder for exported cases and `go_tests.json` (defaults to `docs/spec/cases`) |

Every `go` and helper subprocess runs with these offline settings:

```text
GOTOOLCHAIN=local
GOPROXY=off
GONOPROXY=none
GOVCS=*:off
GOWORK=off
TZ=UTC
```

## Export cases

From `docs/`:

```bash
DTL_GO_DIR=/path/to/dtl-fixed DTL_BASELINE_GO_DIR=/path/to/dtl-1.6.0 DQL_GO_DIR=/path/to/dql-fixed CASE_OUT_DIR=spec/cases python3 -I spec/tools/export_cases.py
```

Run only the leftover-text preflight gate without writing any files:

```bash
DTL_GO_DIR=/path/to/dtl DQL_GO_DIR=/path/to/dql python3 -I spec/tools/export_cases.py --preflight-only
```

Before writing anything to `CASE_OUT_DIR`, the exporter runs:

- all 36 D1 leftover-text cases from `docs/spec/tools/dtl/leftover_probes.json` (kept separate from `CASE_OUT_DIR` so re-exports stay strict) against `DTL_GO_DIR` and requires a `parse` error for each one;
- the leftover-text probes from `spec/dql.md` (`source asset | limit 5 of them`, `source asset | select a b`, `source asset | sort x up`) against `DQL_GO_DIR` and requires an error for each one.

If either checkout accepts any leftover-text probe, the exporter prints the failing cases, exits non-zero, and writes nothing. When both pass, it builds the `DTL_BASELINE_GO_DIR` runner (failing closed if omitted or equal to `DTL_GO_DIR` so `D1`/`G1`/`G2` `differs` tags are never dropped), stages all 15 DTL files, all 60 DQL files, and `go_tests.json` in a temporary directory, runs `check_cases.py` on the staged output, and only then replaces `CASE_OUT_DIR`. For DQL exports into a custom `CASE_OUT_DIR`, `dql/py/export.py` reads reference `p8` texts and `go: "skip"` cases from `docs/spec/cases/dql/` by default unless overridden via `p8_file` and `ref_dql_dir`.

Exported JSON files are UTF-8 with sorted object keys, stable line layout, and trailing newlines so repeated runs produce byte-identical output. In `dtl/stdlib.json`, calls to `now`, `today`, and `time::now` carry `"nondeterministic": "clock"`, and calls to `random`, `random_int`, and `id::uuid` carry `"nondeterministic": "random"`. In `dql/rename.json`, the `"two swap"` case (which depends on Go's randomized map order) records `{"unstable": true}` for `go_in_memory` and `go_through_sql` so repeated exports stay byte-identical.

## Manifest `go_tests.json`

`docs/spec/cases/go_tests.json` uses `"schema_version": 1` at the top level and records:

- `dtl_go_commit` and `dql_go_commit` (exact `git rev-parse HEAD` values);
- `go_version` (exact local `go version` output);
- per-file `cases` count (plus `rules` for `dtl/access_rules.json`), raw `sha256` digest, `differs` count, and sorted `differs_cases` list;
- `totals` across `dtl/` and `dql/`.

## Validate offline

`check_cases.py` runs with zero network access and without either Go checkout:

```bash
python3 -I spec/tools/check_cases.py
```

When validating existing case files before `go_tests.json` exists, pass `--allow-missing-manifest`:

```bash
python3 -I spec/tools/check_cases.py --allow-missing-manifest
```

## Unit tests

Run the offline Python unit tests from the repository root:

```bash
python3 -B -I docs/spec/tools/tests/test_tools.py
```
