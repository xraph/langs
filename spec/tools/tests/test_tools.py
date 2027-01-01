import hashlib
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest import mock

TOOLS_DIR = pathlib.Path(__file__).resolve().parent.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))


def _write_json(path, obj):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(obj, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")


def _make_minimal_fixture_tree(root, with_manifest=True, with_nondet=True):
    dtl_dir = root / "dtl"
    dql_dir = root / "dql"
    dtl_dir.mkdir(parents=True, exist_ok=True)
    dql_dir.mkdir(parents=True, exist_ok=True)

    stdlib_cases = [
        {"name": "abs ordinary", "source": "abs(-3)", "go": {"value": 3}},
    ]
    nondet_samples = [
        ("now ordinary", "type_of(now())", "datetime", "clock"),
        ("today ordinary", "type_of(today())", "datetime", "clock"),
        ("time::now ordinary", "type_of(time::now())", "datetime", "clock"),
        ("random ordinary", "type_of(random())", "float", "random"),
        ("random_int ordinary", "type_of(random_int(1, 6))", "int", "random"),
        ("id::uuid ordinary", "type_of(id::uuid())", "string", "random"),
    ]
    for name, source, typ, tag in nondet_samples:
        entry = {"name": name, "source": source, "go": {"value": typ}}
        if with_nondet:
            entry["nondeterministic"] = tag
        stdlib_cases.append(entry)

    leftover_cases = [
        {
            "name": "two numbers",
            "source": "1 2",
            "go": {"value": 1},
            "differs": "D1",
            "rust": {"error": {"stage": "parse", "kind": "syntax", "line": 1, "column": 3}},
        },
        {
            "name": "comment is fine",
            "source": "a -- AND b",
            "go": {"value": 1},
        },
    ]
    access_cases = [
        {"name": "not yes", "source": "not a", "facts": {"a": True}, "answer": "no", "only": "lotaki"},
    ]
    access_rules = [
        {"name": "allow none require none", "allow": [], "require": [], "open": False, "only": "lotaki"},
    ]
    schema_cases = [
        {
            "name": "number against text",
            "where": "filter",
            "source": 'cost > "ten"',
            "lotaki": {"error": {"stage": "save", "kind": "type_mismatch"}},
            "status": "decided",
            "only": "lotaki",
        }
    ]

    _write_json(dtl_dir / "stdlib.json", {"format": 1, "cases": stdlib_cases})
    _write_json(dtl_dir / "leftover.json", {"format": 1, "cases": leftover_cases})
    _write_json(dtl_dir / "access_rules.json", {"format": 1, "cases": access_cases, "rules": access_rules})
    _write_json(dtl_dir / "schema.json", {"format": 1, "columns": {}, "functions": {}, "cases": schema_cases})

    dql_cases = [
        {
            "name": "source a | select a b",
            "text": "source a | select a b",
            "error": "unexpected",
            "at": 20,
            "go": "differs",
            "go_gives": {"document": {"mode": "pipe"}},
        },
        {
            "name": "source a | limit 1",
            "text": "source a | limit 1",
            "document": {"mode": "pipe", "from": {"dataset": "a"}, "pipe": [{"op": "limit", "n": 1}]},
            "standard": "source a\n| limit 1\n",
            "go": "same",
        },
    ]
    _write_json(dql_dir / "text.json", {"format": 1, "cases": dql_cases})

    dtl_spec = root / "dtl.md"
    dtl_spec.write_text(
        "# DTL\n\n## The case files\n\n"
        "| File | Cases | Of these, Rust differs | About |\n|---|---|---|---|\n"
        "| `access_rules.json` | 2 | 2 | a |\n"
        "| `leftover.json` | 2 | 1 | l |\n"
        "| `schema.json` | 1 | 1 | s |\n"
        "| `stdlib.json` | 7 | 0 | st |\n"
        "| **All** | **12** | **4** | |\n\n## End\n",
        encoding="utf-8",
    )
    dql_spec = root / "dql.md"
    dql_spec.write_text(
        "# DQL\n\n## The case files\n\n"
        "| File | Cases | Go the same | Go differs | Go skips |\n|---|---|---|---|---|\n"
        "| `text.json` | 2 | 1 | 1 | 0 |\n"
        "| **All** | **2** | **1** | **1** | **0** |\n",
        encoding="utf-8",
    )

    if with_manifest:
        import common

        manifest = common.build_manifest(root, "dtlcommit", "dqlcommit", "go version go1.27.4 darwin/arm64")
        common.write_canonical_json(root / "go_tests.json", manifest)

    return dtl_spec, dql_spec


class CommonTests(unittest.TestCase):
    def test_offline_go_env_overrides_unsafe_values(self):
        import common

        base = {"PATH": "/bin", "GOPROXY": "https://proxy.golang.org", "GOTOOLCHAIN": "auto", "TZ": "America/Chicago"}
        env = common.offline_go_env(base)
        self.assertEqual(env["PATH"], "/bin")
        self.assertEqual(env["GOTOOLCHAIN"], "local")
        self.assertEqual(env["GOPROXY"], "off")
        self.assertEqual(env["GONOPROXY"], "none")
        self.assertEqual(env["GOVCS"], "*:off")
        self.assertEqual(env["GOWORK"], "off")
        self.assertEqual(env["TZ"], "UTC")

    def test_offline_go_env_defaults_to_os_environ(self):
        import common

        env = common.offline_go_env()
        self.assertEqual(env["GOPROXY"], "off")
        self.assertEqual(env["TZ"], "UTC")

    def test_find_machine_paths_detects_all_forms(self):
        import common

        sample = (
            "ok /opt/homebrew\n"
            + "a /" + "Users/alice/work\n"
            + "b /" + "home/bob/src\n"
            + "c /private/" + "tmp/run\n"
            + "d /var/" + "folders/ab/cd/T\n"
            + "e C:\\" + "Users\\carol\\file\n"
            + "f " + json.dumps({"source": "C:\\" + "Users\\dave\\file"}) + "\n"
        )
        hits = common.find_machine_paths(sample)
        self.assertEqual(len(hits), 6)
        self.assertEqual(common.find_machine_paths("clean/relative/path.json"), [])

    def test_validate_go_dir(self):
        import common

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            with self.assertRaises(ValueError):
                common.validate_go_dir("", "DTL_GO_DIR")
            missing = root / "missing"
            with self.assertRaises(ValueError):
                common.validate_go_dir(str(missing), "DTL_GO_DIR")
            no_mod = root / "nomod"
            no_mod.mkdir()
            with self.assertRaises(ValueError):
                common.validate_go_dir(str(no_mod), "DTL_GO_DIR")
            good = root / "good"
            good.mkdir()
            (good / "go.mod").write_text("module example.com/good\n", encoding="utf-8")
            self.assertEqual(common.validate_go_dir(str(good), "DTL_GO_DIR"), good.resolve())

    def test_run_offline_and_git_and_go_version(self):
        import common

        cp = subprocess.CompletedProcess(args=["echo"], returncode=0, stdout="abc123\n", stderr="")
        with mock.patch("common.subprocess.run", return_value=cp) as m:
            res = common.run_offline(["echo", "hi"], input_text="x", cwd="/tmp")
            self.assertEqual(res.stdout, "abc123\n")
            _, kwargs = m.call_args
            self.assertEqual(kwargs["env"]["GOPROXY"], "off")
            self.assertEqual(common.git_commit("/repo"), "abc123")
            self.assertEqual(common.go_version(), "abc123")

        fail_cp = subprocess.CompletedProcess(args=["git"], returncode=128, stdout="", stderr="fatal: bad")
        with mock.patch("common.subprocess.run", return_value=fail_cp):
            with self.assertRaises(RuntimeError):
                common.git_commit("/repo")
            with self.assertRaises(RuntimeError):
                common.go_version()

    def test_canonical_json_and_sha256_and_rules(self):
        import common

        with tempfile.TemporaryDirectory() as td:
            p = pathlib.Path(td) / "a.json"
            common.write_canonical_case_file(
                p,
                {"step": "demo", "format": 1},
                [{"source": "1", "name": "z"}, {"source": "2", "name": "a"}],
                rules=[{"open": False, "name": "r1"}],
            )
            raw = p.read_text(encoding="utf-8")
            self.assertTrue(raw.endswith("\n"))
            self.assertEqual(raw.splitlines()[1], '"format": 1,')
            self.assertEqual(raw.splitlines()[2], '"step": "demo",')
            parsed = json.loads(raw)
            self.assertEqual(parsed["format"], 1)
            self.assertEqual(len(parsed["rules"]), 1)
            self.assertIn('{"name": "z", "source": "1"}', raw)
            expected = hashlib.sha256(p.read_bytes()).hexdigest()
            self.assertEqual(common.sha256_file(p), expected)

            p2 = pathlib.Path(td) / "b.json"
            common.write_canonical_case_file(p2, {"format": 1}, [{"source": "1", "name": "x"}])
            self.assertNotIn('"rules"', p2.read_text(encoding="utf-8"))

            p3 = pathlib.Path(td) / "m.json"
            common.write_canonical_json(p3, {"b": 2, "a": 1})
            self.assertEqual(p3.read_text(encoding="utf-8"), '{\n  "a": 1,\n  "b": 2\n}\n')

    def test_tag_nondeterministic(self):
        import common

        self.assertEqual(common.tag_nondeterministic({"source": "type_of(now())"}), "clock")
        self.assertEqual(common.tag_nondeterministic({"source": "type_of(today())"}), "clock")
        self.assertEqual(common.tag_nondeterministic({"source": "type_of(time::now())"}), "clock")
        self.assertEqual(common.tag_nondeterministic({"source": "type_of(random())"}), "random")
        self.assertEqual(common.tag_nondeterministic({"source": "random_int(1, 6)"}), "random")
        self.assertEqual(common.tag_nondeterministic({"source": "len(id::uuid())"}), "random")
        self.assertIsNone(common.tag_nondeterministic({"source": "unknown(1)"}))
        self.assertIsNone(common.tag_nondeterministic({"source": "my_now(1)"}))
        self.assertIsNone(common.tag_nondeterministic({"source": "abs(-3)"}))

    def test_leftover_loaders_and_checkers(self):
        import common

        with tempfile.TemporaryDirectory() as td:
            p = pathlib.Path(td) / "leftover.json"
            _write_json(
                p,
                {
                    "format": 1,
                    "cases": [
                        {"name": "two numbers", "source": "1 2", "differs": "D1", "go": {"value": 1}},
                        {"name": "comment is fine", "source": "a -- b", "go": {"value": 1}},
                    ],
                },
            )
            cases = common.load_dtl_leftover_cases(p)
            self.assertEqual([c["name"] for c in cases], ["two numbers"])

            self.assertEqual(
                common.check_dtl_leftover_results(cases, [{"error": {"stage": "parse", "kind": "syntax"}}]),
                [],
            )
            fails = common.check_dtl_leftover_results(cases, [{"value": 1}])
            self.assertEqual(len(fails), 1)
            self.assertEqual(fails[0][0], "two numbers")
            fails2 = common.check_dtl_leftover_results(cases, [{"error": {"stage": "check", "kind": "undefined_var"}}])
            self.assertEqual(len(fails2), 1)
            with self.assertRaises(ValueError):
                common.check_dtl_leftover_results(cases, [])

            probes = common.DQL_LEFTOVER_PROBES
            self.assertEqual(len(probes), 3)
            self.assertEqual(
                common.check_dql_leftover_results(probes, [{"err": "unexpected"} for _ in probes]),
                [],
            )
            dql_fails = common.check_dql_leftover_results(
                probes,
                [{"doc": {"mode": "pipe"}}, {"err": "unexpected"}, {"err": "unexpected"}],
            )
            self.assertEqual(len(dql_fails), 1)
            self.assertEqual(dql_fails[0][0], "limit 5 of them")
            with self.assertRaises(ValueError):
                common.check_dql_leftover_results(probes, [{"err": "x"}])
            with self.assertRaises(ValueError):
                common.check_dtl_leftover_results([], [])
            with self.assertRaises(ValueError):
                common.check_dql_leftover_results([], [])

            empty_p = pathlib.Path(td) / "empty_leftover.json"
            _write_json(empty_p, {"format": 1, "cases": [{"name": "ok", "source": "a", "go": {"value": 1}}]})
            with self.assertRaises(ValueError):
                common.load_dtl_leftover_cases(empty_p)

    def test_parse_spec_table_and_missing_section(self):
        import common

        with tempfile.TemporaryDirectory() as td:
            p = pathlib.Path(td) / "spec.md"
            p.write_text(
                "## Intro\n\n| `fake.json` | 99 |\n\n"
                "## The case files\n\n"
                "| File | Cases |\n|---|---|\n"
                "| `a.json` | 1,234 |\n"
                "| `b.json` | 5 |\n"
                "| **All** | **1,239** |\n\n## Next\n| `c.json` | 7 |\n",
                encoding="utf-8",
            )
            self.assertEqual(common.parse_spec_table(p), {"a.json": 1234, "b.json": 5})
            self.assertEqual(common.parse_spec_table_details(p), {"a.json": {"cases": 1234}, "b.json": {"cases": 5}})

            dtl_p = pathlib.Path(td) / "dtl_spec.md"
            dtl_p.write_text(
                "## The case files\n\n"
                "| File | Cases | Of these, Rust differs | About |\n|---|---|---|---|\n"
                "| `lexical.json` | 63 | 6 | Characters |\n"
                "| `stdlib.json` | 1,234 | 21 | Standard |\n",
                encoding="utf-8",
            )
            self.assertEqual(
                common.parse_spec_table_details(dtl_p),
                {
                    "lexical.json": {"cases": 63, "differs": 6},
                    "stdlib.json": {"cases": 1234, "differs": 21},
                },
            )

            dql_p = pathlib.Path(td) / "dql_spec.md"
            dql_p.write_text(
                "## The case files\n\n"
                "| File | Cases | Go the same | Go differs | Go skips |\n|---|---|---|---|---|\n"
                "| `text.json` | 166 | 128 | 38 | 0 |\n",
                encoding="utf-8",
            )
            self.assertEqual(
                common.parse_spec_table_details(dql_p),
                {
                    "text.json": {"cases": 166, "go_same": 128, "go_differs": 38, "go_skip": 0},
                },
            )

            p2 = pathlib.Path(td) / "nos.md"
            p2.write_text("# Empty\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                common.parse_spec_table(p2)

    def test_build_manifest_skips_missing_subdir(self):
        import common

        with tempfile.TemporaryDirectory() as td:
            m = common.build_manifest(pathlib.Path(td), "dtlh", "dqlh", "go 1.27")
            self.assertEqual(m["totals"]["all_files"], 0)
            self.assertEqual(m["totals"]["all_cases"], 0)

    def test_parse_export_config(self):
        import common

        env = {
            "DTL_GO_DIR": "/a",
            "DTL_BASELINE_GO_DIR": "/a0",
            "DQL_GO_DIR": "/b",
            "CASE_OUT_DIR": "/c",
        }
        cfg = common.parse_export_config([], env=env)
        self.assertEqual(cfg.dtl_go_dir, "/a")
        self.assertEqual(cfg.dtl_baseline_go_dir, "/a0")
        self.assertEqual(cfg.dql_go_dir, "/b")
        self.assertEqual(cfg.out_dir, "/c")
        self.assertFalse(cfg.preflight_only)

        cfg2 = common.parse_export_config(
            [
                "--dtl-go-dir",
                "/x",
                "--dtl-baseline-go-dir",
                "/x0",
                "--dql-go-dir",
                "/y",
                "--out-dir",
                "/z",
                "--preflight-only",
            ],
            env={},
        )
        self.assertEqual(cfg2.dtl_go_dir, "/x")
        self.assertEqual(cfg2.dtl_baseline_go_dir, "/x0")
        self.assertEqual(cfg2.dql_go_dir, "/y")
        self.assertEqual(cfg2.out_dir, "/z")
        self.assertTrue(cfg2.preflight_only)

        cfg3 = common.parse_export_config([], env={})
        self.assertEqual(cfg3.dtl_baseline_go_dir, "")
        self.assertTrue(cfg3.out_dir.endswith(os.path.join("spec", "cases")))

    def test_write_temp_go_mod_and_uuid_sum(self):
        import common

        with tempfile.TemporaryDirectory() as td:
            d = pathlib.Path(td)
            mod_path = common.write_temp_go_mod(
                d,
                "harness",
                "1.26.0",
                ["github.com/xraph/dtl v0.0.0"],
                {"github.com/xraph/dtl": "/x/dtl"},
                go_sum_text="github.com/google/uuid v1.6.0 h1:abc\n",
            )
            text = mod_path.read_text(encoding="utf-8")
            self.assertIn("module harness", text)
            self.assertIn("replace github.com/xraph/dtl => /x/dtl", text)
            self.assertEqual((d / "go.sum").read_text(encoding="utf-8"), "github.com/google/uuid v1.6.0 h1:abc\n")

            dtl_dir = d / "dtl_src"
            dtl_dir.mkdir()
            fallback_sum = d / "fallback.sum"
            fallback_sum.write_text(
                "github.com/other v1.0.0 h1:x\ngithub.com/google/uuid v1.6.0 h1:u\n",
                encoding="utf-8",
            )
            self.assertEqual(common.read_dtl_go_sum(dtl_dir, fallback_sum), "github.com/google/uuid v1.6.0 h1:u\n")
            (dtl_dir / "go.sum").write_text("own-sum\n", encoding="utf-8")
            self.assertEqual(common.read_dtl_go_sum(dtl_dir, fallback_sum), "own-sum\n")

            mod_no_sum = common.write_temp_go_mod(d / "nosum", "m", "1.26.0", [], {"github.com/xraph/dtl": "/path with spaces/dtl"})
            self.assertFalse((mod_no_sum.parent / "go.sum").exists())
            self.assertIn('replace github.com/xraph/dtl => "/path with spaces/dtl"', mod_no_sum.read_text(encoding="utf-8"))


class CheckCasesTests(unittest.TestCase):
    def test_valid_fixture_with_manifest_passes(self):
        import check_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_spec, dql_spec = _make_minimal_fixture_tree(root, with_manifest=True, with_nondet=True)
            errors = check_cases.validate_cases(root, dtl_spec, dql_spec)
            self.assertEqual(errors, [])

    def test_missing_manifest_fails_by_default_and_passes_with_flag(self):
        import check_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_spec, dql_spec = _make_minimal_fixture_tree(root, with_manifest=False, with_nondet=False)
            errors = check_cases.validate_cases(root, dtl_spec, dql_spec)
            self.assertEqual(len(errors), 1)
            self.assertIn("missing manifest", errors[0])

            errors_ok = check_cases.validate_cases(root, dtl_spec, dql_spec, allow_missing_manifest=True)
            self.assertEqual(errors_ok, [])

            buf = io.StringIO()
            with redirect_stderr(buf):
                rc = check_cases.main(
                    ["--cases-dir", str(root), "--dtl-spec", str(dtl_spec), "--dql-spec", str(dql_spec)]
                )
            self.assertEqual(rc, 1)
            self.assertIn("missing manifest", buf.getvalue())

            out = io.StringIO()
            with redirect_stdout(out):
                rc_ok = check_cases.main(
                    [
                        "--cases-dir",
                        str(root),
                        "--dtl-spec",
                        str(dtl_spec),
                        "--dql-spec",
                        str(dql_spec),
                        "--allow-missing-manifest",
                    ]
                )
            self.assertEqual(rc_ok, 0)
            self.assertIn("ok:", out.getvalue())

    def test_reports_file_level_and_case_level_errors(self):
        import check_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_spec, dql_spec = _make_minimal_fixture_tree(root, with_manifest=False, with_nondet=False)
            dtl_dir = root / "dtl"
            dql_dir = root / "dql"

            # Invalid UTF-8
            (dtl_dir / "bad_utf8.json").write_bytes(b"\xff\xfe")
            # Invalid JSON
            (dtl_dir / "bad_json.json").write_text("{nope", encoding="utf-8")
            # Bad top-level shape
            (dtl_dir / "bad_top.json").write_text("[]\n", encoding="utf-8")
            # Wrong format and non-list cases and bad rules
            _write_json(dtl_dir / "bad_format.json", {"format": 2, "cases": {}, "rules": "nope"})
            # DTL case errors: non-dict, missing name, dup name, missing source, missing outcome, bad nondet, machine path
            _write_json(
                dtl_dir / "stdlib.json",
                {
                    "format": 1,
                    "cases": [
                        "not-a-dict",
                        {"name": "", "source": 123, "go": "nope", "nondeterministic": "bad"},
                        {"name": "dup", "source": "1", "go": {"value": 1}},
                        {"name": "dup", "source": "/" + "Users/alice/x", "go": {"value": 1}},
                        {"name": "no_out", "source": "1"},
                    ],
                },
            )
            # DTL rules errors
            _write_json(
                dtl_dir / "access_rules.json",
                {
                    "format": 1,
                    "cases": [{"name": "ok", "source": "a", "only": "lotaki", "answer": "yes"}],
                    "rules": [
                        "bad",
                        {"name": "", "allow": "x", "require": "y", "open": "z"},
                        {"name": "r1", "allow": [], "require": [], "open": False},
                        {"name": "r1", "allow": [], "require": [], "open": False},
                    ],
                },
            )
            # DQL errors
            _write_json(
                dql_dir / "text.json",
                {
                    "format": 1,
                    "cases": [
                        "bad",
                        {"name": "", "go": "maybe"},
                        {"name": "d", "text": "source a", "go": "same"},
                        {"name": "d", "text": "/private/" + "tmp/q", "go": "same", "expect": {"rows": []}},
                    ],
                },
            )
            # Missing directory check too
            errors = check_cases.validate_cases(root, dtl_spec, dql_spec, allow_missing_manifest=True)
            joined = "\n".join(errors)
            for needle in (
                "invalid UTF-8",
                "invalid JSON",
                "top-level JSON value must be an object",
                "format must be 1",
                "cases must be a list",
                "rules must be a list",
                "case must be an object",
                "missing or empty name",
                "duplicate case name",
                "source must be a string",
                "invalid nondeterministic tag",
                "machine-specific path",
                "missing go outcome",
                "rule must be an object",
                "duplicate rule name",
                "invalid allow/require/open",
                "missing text/document/raw",
                "invalid go status",
                "missing expect/standard/error/document",
                "spec table count mismatch",
                "unexpected file",
            ):
                self.assertIn(needle, joined)

    def test_missing_subdirs_reported(self):
        import check_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_spec = root / "dtl.md"
            dql_spec = root / "dql.md"
            dtl_spec.write_text("## The case files\n| `a.json` | 1 |\n", encoding="utf-8")
            dql_spec.write_text("## The case files\n| `b.json` | 1 |\n", encoding="utf-8")
            errors = check_cases.validate_cases(root, dtl_spec, dql_spec, allow_missing_manifest=True)
            joined = "\n".join(errors)
            self.assertIn("missing directory", joined)
            self.assertIn("missing file", joined)
            # Missing file inside an existing subdir
            (root / "dtl").mkdir()
            (root / "dql").mkdir()
            errors2 = check_cases.validate_cases(root, dtl_spec, dql_spec, allow_missing_manifest=True)
            self.assertIn("missing file listed in spec table", "\n".join(errors2))

    def test_manifest_validation_errors(self):
        import check_cases
        import common

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_spec, dql_spec = _make_minimal_fixture_tree(root, with_manifest=True, with_nondet=False)
            # Missing nondeterministic tags in manifest-backed stdlib.json
            errors = check_cases.validate_cases(root, dtl_spec, dql_spec)
            self.assertTrue(any("nondeterministic" in e for e in errors))

            # Rebuild with nondet tags, then break manifest fields
            _make_minimal_fixture_tree(root, with_manifest=True, with_nondet=True)
            mp = root / "go_tests.json"
            mp.write_bytes(b"\xff")
            self.assertTrue(any("invalid UTF-8" in e for e in check_cases.validate_cases(root, dtl_spec, dql_spec)))

            mp.write_text("{bad", encoding="utf-8")
            self.assertTrue(any("invalid JSON" in e for e in check_cases.validate_cases(root, dtl_spec, dql_spec)))

            _write_json(mp, [])
            self.assertTrue(any("manifest must be an object" in e for e in check_cases.validate_cases(root, dtl_spec, dql_spec)))

            manifest = common.build_manifest(root, "dtlcommit", "dqlcommit", "go version go1.27.4")
            manifest["schema_version"] = 2
            manifest["dtl_go_commit"] = ""
            manifest["dql_go_commit"] = ""
            manifest["go_version"] = "/" + "Users/alice/go"
            manifest["files"]["dtl/extra.json"] = {"cases": 1, "sha256": "0" * 64, "differs": 0, "differs_cases": []}
            manifest["files"].pop("dql/text.json")
            manifest["files"]["dtl/stdlib.json"]["sha256"] = "0" * 64
            manifest["files"]["dtl/stdlib.json"]["cases"] = 999
            manifest["files"]["dtl/stdlib.json"]["differs"] = 5
            manifest["files"]["dtl/stdlib.json"]["differs_cases"] = [{"name": "wrong", "differs": "D1"}]
            manifest["files"]["dtl/access_rules.json"]["rules"] = 99
            manifest["totals"]["all_cases"] = 0
            _write_json(mp, manifest)

            errors = check_cases.validate_cases(root, dtl_spec, dql_spec)
            joined = "\n".join(errors)
            for needle in (
                "schema_version must be 1",
                "missing dtl_go_commit",
                "missing dql_go_commit",
                "machine-specific path",
                "manifest extra file",
                "manifest missing file",
                "sha256 mismatch",
                "cases mismatch",
                "rules mismatch",
                "differs mismatch",
                "differs_cases mismatch",
                "totals mismatch",
            ):
                self.assertIn(needle, joined)

            # Non-dict files and totals
            _write_json(
                mp,
                {
                    "schema_version": 1,
                    "dtl_go_commit": "a",
                    "dql_go_commit": "b",
                    "go_version": "go 1.27",
                    "files": "bad",
                    "totals": "bad",
                },
            )
            errors2 = check_cases.validate_cases(root, dtl_spec, dql_spec)
            joined2 = "\n".join(errors2)
            self.assertIn("manifest files must be an object", joined2)
            self.assertIn("manifest totals must be an object", joined2)

            # Non-dict file entry inside manifest["files"]
            _write_json(
                mp,
                {
                    "schema_version": 1,
                    "dtl_go_commit": "a",
                    "dql_go_commit": "b",
                    "go_version": "go 1.27",
                    "files": {"dtl/stdlib.json": "bad"},
                    "totals": {},
                },
            )
            errors3 = check_cases.validate_cases(root, dtl_spec, dql_spec)
            self.assertTrue(any("manifest entry must be an object" in e for e in errors3))

            # Bool/float must not pass for schema_version or format
            _write_json(root / "dtl" / "stdlib.json", {"format": True, "cases": []})
            _write_json(
                mp,
                {
                    "schema_version": True,
                    "dtl_go_commit": "a",
                    "dql_go_commit": "b",
                    "go_version": "go 1.27",
                    "files": {},
                    "totals": {},
                },
            )
            errors4 = check_cases.validate_cases(root, dtl_spec, dql_spec)
            joined4 = "\n".join(errors4)
            self.assertIn("format must be 1", joined4)
            self.assertIn("schema_version must be 1", joined4)

            # Malformed JSON file while go_tests.json exists must not crash
            (root / "dtl" / "broken.json").write_text("{bad", encoding="utf-8")
            errors5 = check_cases.validate_cases(root, dtl_spec, dql_spec)
            self.assertTrue(any("invalid JSON" in e for e in errors5))


    def test_spec_table_breakdown_mismatches_reported(self):
        import check_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_spec, dql_spec = _make_minimal_fixture_tree(root, with_manifest=True, with_nondet=True)
            dtl_spec.write_text(
                dtl_spec.read_text(encoding="utf-8").replace("| `leftover.json` | 2 | 1 |", "| `leftover.json` | 2 | 0 |"),
                encoding="utf-8",
            )
            dql_spec.write_text(
                dql_spec.read_text(encoding="utf-8").replace("| `text.json` | 2 | 1 | 1 | 0 |", "| `text.json` | 2 | 2 | 0 | 0 |"),
                encoding="utf-8",
            )
            errors = check_cases.validate_cases(root, dtl_spec, dql_spec)
            joined = "\n".join(errors)
            self.assertIn("dtl/leftover.json: spec table differs mismatch (got 1, spec 0)", joined)
            self.assertIn("dql/text.json: spec table go_same mismatch (got 1, spec 2)", joined)
            self.assertIn("dql/text.json: spec table go_differs mismatch (got 1, spec 0)", joined)


class ExportAndSubExporterTests(unittest.TestCase):
    def test_preflight_blocks_writes_when_dtl_or_dql_accepts_leftover(self):
        import export_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_dir = root / "dtl_go"
            dql_dir = root / "dql_go"
            out_dir = root / "out"
            dtl_dir.mkdir()
            dql_dir.mkdir()
            (dtl_dir / "go.mod").write_text("module github.com/xraph/dtl\ngo 1.26.0\n", encoding="utf-8")
            (dql_dir / "go.mod").write_text("module github.com/xraph/dql\ngo 1.26.0\n", encoding="utf-8")

            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "caserun", root / "regdump", root / "h")),
                mock.patch("export_cases.run_dtl_preflight", return_value=[("two numbers", "1 2", {"value": 1})]),
                mock.patch("export_cases.run_dql_preflight", return_value=[("limit 5 of them", "source asset | limit 5 of them", {"doc": {}})]),
            ):
                buf = io.StringIO()
                with redirect_stderr(buf):
                    rc = export_cases.main(
                        ["--dtl-go-dir", str(dtl_dir), "--dql-go-dir", str(dql_dir), "--out-dir", str(out_dir)]
                    )
                self.assertEqual(rc, 1)
                self.assertIn("two numbers", buf.getvalue())
                self.assertIn("limit 5 of them", buf.getvalue())
                self.assertFalse(out_dir.exists())

    def test_preflight_only_passes_and_writes_nothing(self):
        import export_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_dir = root / "dtl_go"
            dql_dir = root / "dql_go"
            out_dir = root / "out"
            dtl_dir.mkdir()
            dql_dir.mkdir()
            (dtl_dir / "go.mod").write_text("module github.com/xraph/dtl\ngo 1.26.0\n", encoding="utf-8")
            (dql_dir / "go.mod").write_text("module github.com/xraph/dql\ngo 1.26.0\n", encoding="utf-8")

            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "caserun", root / "regdump", root / "h")),
                mock.patch("export_cases.run_dtl_preflight", return_value=[]),
                mock.patch("export_cases.run_dql_preflight", return_value=[]),
            ):
                buf = io.StringIO()
                with redirect_stdout(buf):
                    rc = export_cases.main(
                        [
                            "--dtl-go-dir",
                            str(dtl_dir),
                            "--dql-go-dir",
                            str(dql_dir),
                            "--out-dir",
                            str(out_dir),
                            "--preflight-only",
                        ]
                    )
                self.assertEqual(rc, 0)
                self.assertIn("preflight ok", buf.getvalue())
                self.assertFalse(out_dir.exists())

    def test_export_cases_invalid_go_dir_exits_nonzero(self):
        import export_cases

        buf = io.StringIO()
        with redirect_stderr(buf):
            rc = export_cases.main(["--dtl-go-dir", "", "--dql-go-dir", ""])
        self.assertEqual(rc, 1)
        self.assertIn("DTL_GO_DIR", buf.getvalue())

    def test_export_cases_harness_build_failure(self):
        import export_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_dir = root / "dtl_go"
            dql_dir = root / "dql_go"
            dtl_dir.mkdir()
            dql_dir.mkdir()
            (dtl_dir / "go.mod").write_text("module github.com/xraph/dtl\ngo 1.26.0\n", encoding="utf-8")
            (dql_dir / "go.mod").write_text("module github.com/xraph/dql\ngo 1.26.0\n", encoding="utf-8")
            with mock.patch("export_cases.build_harnesses", side_effect=RuntimeError("build failed")):
                buf = io.StringIO()
                with redirect_stderr(buf):
                    rc = export_cases.main(["--dtl-go-dir", str(dtl_dir), "--dql-go-dir", str(dql_dir)])
                self.assertEqual(rc, 1)
                self.assertIn("build failed", buf.getvalue())

    def test_export_cases_full_flow_and_staging_commit_and_validation_fail(self):
        import export_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_dir = root / "dtl_go"
            dql_dir = root / "dql_go"
            out_dir = root / "out"
            dtl_dir.mkdir()
            dql_dir.mkdir()
            (dtl_dir / "go.mod").write_text("module github.com/xraph/dtl\ngo 1.26.0\n", encoding="utf-8")
            (dql_dir / "go.mod").write_text("module github.com/xraph/dql\ngo 1.26.0\n", encoding="utf-8")

            def fake_dtl(caserun_bin, regdump_bin, dest_dir, *, baseline_bin=None):
                self.assertEqual(baseline_bin, root / "baseline")
                (dest_dir / "dtl").mkdir(parents=True, exist_ok=True)
                _write_json(dest_dir / "dtl" / "stdlib.json", {"format": 1, "cases": [{"name": "a", "source": "abs(-1)", "go": {"value": 1}}]})

            def fake_dql(h_bin, dest_dir, p8_file=None):
                (dest_dir / "dql").mkdir(parents=True, exist_ok=True)
                _write_json(dest_dir / "dql" / "text.json", {"format": 1, "cases": [{"name": "q", "text": "source a", "document": {"mode": "pipe"}, "go": "same"}]})

            dtl_base_dir = root / "dtl_baseline_go"
            dtl_base_dir.mkdir()
            (dtl_base_dir / "go.mod").write_text("module github.com/xraph/dtl\ngo 1.26.0\n", encoding="utf-8")

            # Missing DTL_BASELINE_GO_DIR fails closed after preflight passes.
            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "c", root / "r", root / "h")),
                mock.patch("export_cases.run_dtl_preflight", return_value=[]),
                mock.patch("export_cases.run_dql_preflight", return_value=[]),
            ):
                buf_base = io.StringIO()
                with redirect_stderr(buf_base):
                    rc = export_cases.main(
                        ["--dtl-go-dir", str(dtl_dir), "--dql-go-dir", str(dql_dir), "--out-dir", str(out_dir)]
                    )
                self.assertEqual(rc, 1)
                self.assertIn("DTL_BASELINE_GO_DIR", buf_base.getvalue())
                self.assertFalse(out_dir.exists())

            # Same directory for DTL_BASELINE_GO_DIR and DTL_GO_DIR fails closed.
            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "c", root / "r", root / "h")),
                mock.patch("export_cases.run_dtl_preflight", return_value=[]),
                mock.patch("export_cases.run_dql_preflight", return_value=[]),
            ):
                buf_same = io.StringIO()
                with redirect_stderr(buf_same):
                    rc = export_cases.main(
                        [
                            "--dtl-go-dir",
                            str(dtl_dir),
                            "--dtl-baseline-go-dir",
                            str(dtl_dir),
                            "--dql-go-dir",
                            str(dql_dir),
                            "--out-dir",
                            str(out_dir),
                        ]
                    )
                self.assertEqual(rc, 1)
                self.assertIn("must differ", buf_same.getvalue())
                self.assertFalse(out_dir.exists())

            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "c", root / "r", root / "h")),
                mock.patch("export_cases.build_dtl_binaries", return_value={"caserun": root / "baseline"}),
                mock.patch("export_cases.run_dtl_preflight", return_value=[]),
                mock.patch("export_cases.run_dql_preflight", return_value=[]),
                mock.patch("export_cases.export_dtl_cases", side_effect=fake_dtl),
                mock.patch("export_cases.export_dql_cases", side_effect=fake_dql),
                mock.patch("export_cases.git_commit", side_effect=["dtlh", "dqlh"]),
                mock.patch("export_cases.go_version", return_value="go version go1.27.4"),
                mock.patch("export_cases.validate_cases", return_value=[]),
            ):
                rc = export_cases.main(
                    [
                        "--dtl-go-dir",
                        str(dtl_dir),
                        "--dtl-baseline-go-dir",
                        str(dtl_base_dir),
                        "--dql-go-dir",
                        str(dql_dir),
                        "--out-dir",
                        str(out_dir),
                    ]
                )
                self.assertEqual(rc, 0)
                manifest = json.loads((out_dir / "go_tests.json").read_text(encoding="utf-8"))
                self.assertEqual(manifest["schema_version"], 1)
                self.assertEqual(manifest["dtl_go_commit"], "dtlh")
                self.assertEqual(manifest["dql_go_commit"], "dqlh")

            out_dir_bad = root / "out_bad"
            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "c", root / "r", root / "h")),
                mock.patch("export_cases.build_dtl_binaries", return_value={"caserun": root / "baseline"}),
                mock.patch("export_cases.run_dtl_preflight", return_value=[]),
                mock.patch("export_cases.run_dql_preflight", return_value=[]),
                mock.patch("export_cases.export_dtl_cases", side_effect=fake_dtl),
                mock.patch("export_cases.export_dql_cases", side_effect=fake_dql),
                mock.patch("export_cases.git_commit", side_effect=["dtlh", "dqlh"]),
                mock.patch("export_cases.go_version", return_value="go version go1.27.4"),
                mock.patch("export_cases.validate_cases", return_value=["bad staged case"]),
            ):
                buf = io.StringIO()
                with redirect_stderr(buf):
                    rc = export_cases.main(
                        [
                            "--dtl-go-dir",
                            str(dtl_dir),
                            "--dtl-baseline-go-dir",
                            str(dtl_base_dir),
                            "--dql-go-dir",
                            str(dql_dir),
                            "--out-dir",
                            str(out_dir_bad),
                        ]
                    )
                self.assertEqual(rc, 1)
                self.assertIn("bad staged case", buf.getvalue())
                self.assertFalse(out_dir_bad.exists())

            with (
                mock.patch("export_cases.build_harnesses", return_value=(root / "c", root / "r", root / "h")),
                mock.patch("export_cases.build_dtl_binaries", return_value={"caserun": root / "baseline"}),
                mock.patch("export_cases.run_dtl_preflight", return_value=[]),
                mock.patch("export_cases.run_dql_preflight", return_value=[]),
                mock.patch("export_cases.export_dtl_cases", side_effect=RuntimeError("export boom")),
            ):
                buf = io.StringIO()
                with redirect_stderr(buf):
                    rc = export_cases.main(
                        [
                            "--dtl-go-dir",
                            str(dtl_dir),
                            "--dtl-baseline-go-dir",
                            str(dtl_base_dir),
                            "--dql-go-dir",
                            str(dql_dir),
                            "--out-dir",
                            str(out_dir_bad),
                        ]
                    )
                self.assertEqual(rc, 1)
                self.assertIn("export boom", buf.getvalue())
                self.assertFalse(out_dir_bad.exists())

    def test_build_harnesses_and_preflight_runners(self):
        import export_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            dtl_dir = root / "dtl_go"
            dql_dir = root / "dql_go"
            work_dir = root / "work"
            dtl_dir.mkdir()
            dql_dir.mkdir()
            work_dir.mkdir()
            (dtl_dir / "go.mod").write_text("module github.com/xraph/dtl\ngo 1.26.0\n", encoding="utf-8")
            (dql_dir / "go.mod").write_text("module github.com/xraph/dql\ngo 1.26.0\n", encoding="utf-8")

            ok_cp = subprocess.CompletedProcess(args=["go"], returncode=0, stdout="", stderr="")
            with mock.patch("export_cases.run_offline", return_value=ok_cp) as m:
                caserun, regdump, h_bin = export_cases.build_harnesses(dtl_dir, dql_dir, work_dir)
                self.assertTrue(str(caserun).endswith("caserun-bin"))
                self.assertTrue(str(regdump).endswith("regdump-bin"))
                self.assertTrue(str(h_bin).endswith("h"))
                self.assertEqual(m.call_count, 3)

            fail_cp = subprocess.CompletedProcess(args=["go"], returncode=1, stdout="", stderr="compile err")
            with mock.patch("export_cases.run_offline", return_value=fail_cp):
                with self.assertRaises(RuntimeError):
                    export_cases.build_harnesses(dtl_dir, dql_dir, root / "work2")

            # Fail specifically on the 3rd build (DQL harness)
            with mock.patch("export_cases.run_offline", side_effect=[ok_cp, ok_cp, fail_cp]):
                with self.assertRaisesRegex(RuntimeError, "dql harness"):
                    export_cases.build_harnesses(dtl_dir, dql_dir, root / "work3")

            leftover = root / "leftover.json"
            _write_json(
                leftover,
                {"format": 1, "cases": [{"name": "two numbers", "source": "1 2", "differs": "D1", "go": {"value": 1}}]},
            )
            dtl_ok = subprocess.CompletedProcess(
                args=["caserun"],
                returncode=0,
                stdout='{"error":{"stage":"parse","kind":"syntax"}}\n',
                stderr="",
            )
            with mock.patch("export_cases.run_offline", return_value=dtl_ok):
                self.assertEqual(export_cases.run_dtl_preflight(root / "caserun", leftover), [])

            dtl_fail = subprocess.CompletedProcess(args=["caserun"], returncode=2, stdout="", stderr="boom")
            with mock.patch("export_cases.run_offline", return_value=dtl_fail):
                with self.assertRaises(RuntimeError):
                    export_cases.run_dtl_preflight(root / "caserun", leftover)

            dql_ok = subprocess.CompletedProcess(
                args=["h"],
                returncode=0,
                stdout='{"err":"unexpected"}\n{"err":"unexpected"}\n{"err":"unexpected"}\n',
                stderr="",
            )
            with mock.patch("export_cases.run_offline", return_value=dql_ok):
                self.assertEqual(export_cases.run_dql_preflight(root / "h"), [])

            dql_fail = subprocess.CompletedProcess(args=["h"], returncode=2, stdout="", stderr="boom")
            with mock.patch("export_cases.run_offline", return_value=dql_fail):
                with self.assertRaises(RuntimeError):
                    export_cases.run_dql_preflight(root / "h")

            bad_json_cp = subprocess.CompletedProcess(args=["x"], returncode=0, stdout="{bad\n", stderr="")
            with mock.patch("export_cases.run_offline", return_value=bad_json_cp):
                with self.assertRaisesRegex(RuntimeError, "invalid JSON"):
                    export_cases.run_dtl_preflight(root / "caserun", leftover)
                with self.assertRaisesRegex(RuntimeError, "invalid JSON"):
                    export_cases.run_dql_preflight(root / "h")

    def test_sub_exporters_dtl_and_dql(self):
        import importlib.util

        dtl_tools = TOOLS_DIR / "dtl"
        dql_py = TOOLS_DIR / "dql" / "py"
        dtl_spec = importlib.util.spec_from_file_location("dtl_export", dtl_tools / "export.py")
        dtl_export = importlib.util.module_from_spec(dtl_spec)
        dtl_spec.loader.exec_module(dtl_export)
        dql_spec = importlib.util.spec_from_file_location("dql_export", dql_py / "export.py")
        dql_export = importlib.util.module_from_spec(dql_spec)
        dql_spec.loader.exec_module(dql_export)

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            ok_cp = subprocess.CompletedProcess(args=["py"], returncode=0, stdout="", stderr="")
            with self.assertRaisesRegex(ValueError, "baseline_bin"):
                dtl_export.export_dtl_cases(root / "caserun", root / "regdump", root / "out")
            with self.assertRaisesRegex(ValueError, "differ"):
                dtl_export.export_dtl_cases(
                    root / "caserun",
                    root / "regdump",
                    root / "out",
                    baseline_bin=root / "caserun",
                )
            with mock.patch.object(dtl_export, "run_offline", return_value=ok_cp) as m:
                dtl_export.export_dtl_cases(
                    root / "caserun",
                    root / "regdump",
                    root / "out",
                    baseline_bin=root / "baseline",
                )
                self.assertEqual(m.call_count, 3)
                gen_env = m.call_args_list[1].kwargs["env"]
                self.assertEqual(gen_env["DTL_RUN_BIN"], str(root / "baseline"))
                self.assertEqual(gen_env["DTL_FIX_BIN"], str(root / "caserun"))
                self.assertNotEqual(gen_env["DTL_RUN_BIN"], gen_env["DTL_FIX_BIN"])

            fail_cp = subprocess.CompletedProcess(args=["py"], returncode=1, stdout="", stderr="bad")
            with mock.patch.object(dtl_export, "run_offline", return_value=fail_cp):
                with self.assertRaises(RuntimeError):
                    dtl_export.export_dtl_cases(
                        root / "caserun",
                        root / "regdump",
                        root / "out",
                        baseline_bin=root / "baseline",
                    )

            # regdump succeeds, gen.py fails
            with mock.patch.object(dtl_export, "run_offline", side_effect=[ok_cp, fail_cp]):
                with self.assertRaisesRegex(RuntimeError, "dtl/gen.py failed"):
                    dtl_export.export_dtl_cases(
                        root / "caserun",
                        root / "regdump",
                        root / "out",
                        baseline_bin=root / "baseline",
                    )

            # DQL p8 extraction fallback when p8.txt does not exist
            ref_text = root / "text.json"
            _write_json(ref_text, {"format": 1, "cases": [{"name": "a", "text": "source a"}, {"name": "b", "text": "source b"}]})
            p8_out = root / "p8.txt"
            dql_export.write_p8_texts(p8_out, ref_text_json=ref_text, existing_p8=None)
            self.assertEqual(p8_out.read_text(encoding="utf-8"), "source a\nsource b\n")

            existing_p8 = root / "src_p8.txt"
            existing_p8.write_text("source x\n", encoding="utf-8")
            dql_export.write_p8_texts(p8_out, ref_text_json=ref_text, existing_p8=existing_p8)
            self.assertEqual(p8_out.read_text(encoding="utf-8"), "source x\n")

            h_bin = root / "h"
            h_bin.write_text("#!/bin/sh\n", encoding="utf-8")
            ref_dql = root / "ref_dql"
            ref_dql.mkdir()
            _write_json(ref_dql / "errors.json", {"format": 1, "step": "errors", "cases": [{"name": "e1", "text": "x", "go": "skip", "expect": {"error": "bad"}}]})
            _write_json(ref_dql / "mixed.json", {"format": 1, "step": "mixed", "cases": [{"name": "m1", "text": "x", "go": "same", "expect": {"rows": []}}]})
            _write_json(
                ref_dql / "asof.json",
                {
                    "format": 1,
                    "step": "asof",
                    "cases": [
                        {"name": "base", "text": "source a", "go": "skip", "expect": {"rows": []}},
                        {"name": "extra", "text": "source b", "go": "skip", "expect": {"rows": []}},
                    ],
                },
            )
            dest_dql = root / "out" / "dql"
            dest_dql.mkdir(parents=True)
            _write_json(dest_dql / "asof.json", {"format": 1, "step": "asof", "cases": [{"name": "base", "text": "source a", "go": "skip", "expect": {"rows": []}}]})
            _write_json(dest_dql / "mixed.json", {"format": 1, "step": "mixed", "cases": [{"name": "m1", "text": "x", "go": "same", "expect": {"rows": []}}]})

            with mock.patch.object(dql_export, "run_offline", return_value=ok_cp) as m2:
                dql_export.export_dql_cases(h_bin, root / "out", p8_file=existing_p8, ref_dql_dir=ref_dql)
                self.assertEqual(m2.call_count, 2)
            self.assertTrue((dest_dql / "errors.json").exists())
            asof_after = json.loads((dest_dql / "asof.json").read_text(encoding="utf-8"))
            self.assertEqual([c["name"] for c in asof_after["cases"]], ["base", "extra"])

            # Missing ref_dql_dir is a no-op
            dql_export.carry_forward_skip_cases(dest_dql, root / "no_such_ref")

            with mock.patch.object(dql_export, "run_offline", return_value=fail_cp):
                with self.assertRaises(RuntimeError):
                    dql_export.export_dql_cases(h_bin, root / "out", p8_file=existing_p8, ref_dql_dir=ref_dql)

    def test_copy_tree_replace_overwrites_existing(self):
        import export_cases

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            src = root / "src"
            dst = root / "dst"
            (src / "dtl").mkdir(parents=True)
            (src / "dql").mkdir(parents=True)
            (src / "dtl" / "a.json").write_text("{}\n", encoding="utf-8")
            (src / "dql" / "b.json").write_text("{}\n", encoding="utf-8")
            (src / "go_tests.json").write_text("{}\n", encoding="utf-8")
            (dst / "dtl").mkdir(parents=True)
            (dst / "dtl" / "old.json").write_text("{}\n", encoding="utf-8")
            export_cases.commit_staged_export(src, dst)
            self.assertTrue((dst / "dtl" / "a.json").exists())
            self.assertTrue((dst / "dql" / "b.json").exists())
            self.assertTrue((dst / "go_tests.json").exists())
            self.assertFalse((dst / "dtl" / "old.json").exists())

            # Roll back existing dst if swap fails mid-way
            src2 = root / "src2"
            (src2 / "dtl").mkdir(parents=True)
            (src2 / "dql").mkdir(parents=True)
            (src2 / "dtl" / "new.json").write_text("{}\n", encoding="utf-8")
            (src2 / "dql" / "new.json").write_text("{}\n", encoding="utf-8")
            (src2 / "go_tests.json").write_text('{"v":2}\n', encoding="utf-8")
            real_rename = os.replace
            calls = {"n": 0}

            def flaky_replace(a, b):
                calls["n"] += 1
                if calls["n"] == 3:
                    raise OSError("disk full")
                return real_rename(a, b)

            with mock.patch("export_cases.os.replace", side_effect=flaky_replace):
                with self.assertRaises(OSError):
                    export_cases.commit_staged_export(src2, dst)
            self.assertTrue((dst / "dtl" / "a.json").exists())
            self.assertTrue((dst / "dql" / "b.json").exists())
            self.assertEqual((dst / "go_tests.json").read_text(encoding="utf-8"), "{}\n")

    def test_dtl_gen2_fails_on_runner_error_mismatch_and_contradiction(self):
        gen2_path = TOOLS_DIR / "dtl" / "gen2.py"
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            harness = root / "harness"
            harness.mkdir()
            (harness / "stats.json").write_text("{}\n", encoding="utf-8")
            out_dir = root / "out"

            def run_with_stub(script_body):
                stub = root / "stub_run.py"
                stub.write_text("#!/usr/bin/env python3\n" + script_body, encoding="utf-8")
                stub.chmod(0o755)
                env = dict(os.environ)
                env.update(
                    {
                        "DTL_GO_HARNESS": str(harness),
                        "DTL_RUN_BIN": str(stub),
                        "DTL_STATS_PATH": str(harness / "stats.json"),
                        "CASE_OUT_DIR": str(out_dir),
                    }
                )
                return subprocess.run(
                    [sys.executable, "-B", str(gen2_path)],
                    capture_output=True,
                    text=True,
                    env=env,
                    check=False,
                )

            r_fail = run_with_stub('import sys; sys.stderr.write("runner crash\\n"); sys.exit(2)\n')
            self.assertNotEqual(r_fail.returncode, 0)
            self.assertIn("runner crash", r_fail.stderr)
            self.assertFalse((out_dir / "dtl" / "access_rules.json").exists())

            r_short = run_with_stub('import sys; sys.stdin.read()\n')
            self.assertNotEqual(r_short.returncode, 0)
            self.assertIn("count mismatch", r_short.stderr)
            self.assertFalse((out_dir / "dtl" / "access_rules.json").exists())

            r_contra = run_with_stub(
                'import sys\n'
                'for _ in sys.stdin:\n'
                '    print(\'{"value": true}\')\n'
            )
            self.assertNotEqual(r_contra.returncode, 0)
            self.assertIn("contradiction", r_contra.stderr)
            self.assertFalse((out_dir / "dtl" / "access_rules.json").exists())

    def test_dql_corpus_go_fails_on_nonzero_and_count_mismatch(self):
        dql_py = str(TOOLS_DIR / "dql" / "py")
        if dql_py not in sys.path:
            sys.path.insert(0, dql_py)
        import corpus

        fail_cp = subprocess.CompletedProcess(args=["h"], returncode=2, stdout="", stderr="h boom")
        with mock.patch.object(corpus.subprocess, "run", return_value=fail_cp):
            buf = io.StringIO()
            with redirect_stderr(buf):
                with self.assertRaises(SystemExit) as ctx:
                    corpus.go(["source asset | limit 1"])
            self.assertEqual(ctx.exception.code, 1)
            self.assertIn("h boom", buf.getvalue())

        short_cp = subprocess.CompletedProcess(args=["h"], returncode=0, stdout="", stderr="")
        with mock.patch.object(corpus.subprocess, "run", return_value=short_cp):
            buf = io.StringIO()
            with redirect_stderr(buf):
                with self.assertRaises(SystemExit) as ctx:
                    corpus.go(["source asset | limit 1"])
            self.assertEqual(ctx.exception.code, 1)
            self.assertIn("count mismatch", buf.getvalue())

    def test_dql_build_fails_on_bad_cases_without_writing_output(self):
        build_path = TOOLS_DIR / "dql" / "py" / "build.py"
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            h_dir = root / "h"
            h_dir.mkdir()
            h_bin = h_dir / "h"
            h_bin.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "data = json.load(open(sys.argv[2], encoding='utf-8'))\n"
                "out = [{'sql': {'err': 'boom'}, 'mem': {'err': 'boom'}} for _ in data]\n"
                "open(sys.argv[3], 'w', encoding='utf-8').write(json.dumps(out))\n",
                encoding="utf-8",
            )
            h_bin.chmod(0o755)
            env = dict(os.environ)
            env["DQL_GO_HARNESS"] = str(root)
            res = subprocess.run(
                [sys.executable, "-B", str(build_path)],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("problem", res.stderr)
            self.assertFalse((root / "cases.out.json").exists())

    def test_dql_emit_runs_from_other_cwd_skips_unused_ops_and_fails_on_bad(self):
        emit_path = TOOLS_DIR / "dql" / "py" / "emit.py"
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            h_dir = root / "h"
            h_dir.mkdir()
            (root / "cases.out.json").write_text("[]\n", encoding="utf-8")
            (h_dir / "p8.txt").write_text("source asset | limit 1\n", encoding="utf-8")
            ops_log = root / "ops.called"
            h_bin = h_dir / "h"
            h_bin.write_text(
                "#!/usr/bin/env python3\n"
                "import json, pathlib, sys\n"
                "if sys.argv[1] == 'ops':\n"
                f"    pathlib.Path({str(ops_log)!r}).write_text('called', encoding='utf-8')\n"
                "    sys.exit(9)\n"
                "lines = [l for l in sys.stdin.read().splitlines() if l]\n"
                "doc = {'mode': 'pipe', 'from': {'dataset': 'asset'}, 'pipe': [{'op': 'limit', 'n': 1}]}\n"
                "for _ in lines:\n"
                "    print(json.dumps({'doc': doc}))\n",
                encoding="utf-8",
            )
            h_bin.chmod(0o755)
            other_cwd = root / "elsewhere"
            other_cwd.mkdir()
            out_dir = root / "out"
            env = dict(os.environ)
            env.update(
                {
                    "DQL_GO_HARNESS": str(root),
                    "CASE_OUT_DIR": str(out_dir),
                    "PYTHONHASHSEED": "0",
                }
            )
            res = subprocess.run(
                [sys.executable, "-B", str(emit_path)],
                cwd=str(other_cwd),
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr + res.stdout)
            self.assertFalse(ops_log.exists())
            self.assertTrue((out_dir / "dql" / "text.json").is_file())

            wrapper = (
                "import runpy, sys, types\n"
                "dql_py, emit_path = sys.argv[1], sys.argv[2]\n"
                "sys.argv = [emit_path]\n"
                "sys.path.insert(0, dql_py)\n"
                "mod = types.ModuleType('newcases')\n"
                "mod.N = [('bad', 'mismatch', 'wrong', 'source a |', 'why', {'error': 'nope'})]\n"
                "mod.SCHEMA = {}\n"
                "mod.DATA = {}\n"
                "mod.LINKS = {}\n"
                "sys.modules['newcases'] = mod\n"
                "runpy.run_path(emit_path, run_name='__main__')\n"
            )
            res_bad = subprocess.run(
                [sys.executable, "-B", "-c", wrapper, str(TOOLS_DIR / "dql" / "py"), str(emit_path)],
                cwd=str(other_cwd),
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertNotEqual(res_bad.returncode, 0)
            self.assertIn("bad", res_bad.stderr)

    def test_dtl_gen_fails_on_unclassified_bad_case(self):
        gen_path = TOOLS_DIR / "dtl" / "gen.py"
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            harness = root / "harness"
            harness.mkdir()
            stub = root / "stub_run.py"
            stub.write_text(
                "#!/usr/bin/env python3\n"
                "import sys\n"
                "for _ in sys.stdin:\n"
                "    print('{\"error\":{\"stage\":\"run\",\"kind\":\"UNCLASSIFIED\"}}')\n",
                encoding="utf-8",
            )
            stub.chmod(0o755)
            out_dir = root / "out"
            env = dict(os.environ)
            env.update(
                {
                    "DTL_GO_HARNESS": str(harness),
                    "DTL_RUN_BIN": str(stub),
                    "DTL_FIX_BIN": str(stub),
                    "DTL_REGISTRY_JSON": str(TOOLS_DIR / "dtl" / "registry.json"),
                    "DTL_STATS_PATH": str(harness / "stats.json"),
                    "CASE_OUT_DIR": str(out_dir),
                    "PYTHONHASHSEED": "0",
                }
            )
            res = subprocess.run(
                [sys.executable, "-B", str(gen_path)],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("bad", res.stderr)
            self.assertFalse((harness / "stats.json").exists())

    def test_legacy_dtl_helpers_pass_offline_go_env(self):
        import ast

        for rel in ("build.py", "gramcheck.py", "gramfuzz.py"):
            path = TOOLS_DIR / "dtl" / rel
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            calls = [
                node
                for node in ast.walk(tree)
                if isinstance(node, ast.Call)
                and isinstance(node.func, ast.Attribute)
                and isinstance(node.func.value, ast.Name)
                and node.func.value.id == "subprocess"
                and node.func.attr == "run"
            ]
            self.assertTrue(calls, f"expected subprocess.run call in {rel}")
            for call in calls:
                env_kw = [kw for kw in call.keywords if kw.arg == "env"]
                self.assertEqual(len(env_kw), 1, f"{rel} missing env=offline_go_env()")
                val = env_kw[0].value
                self.assertTrue(
                    isinstance(val, ast.Call)
                    and isinstance(val.func, ast.Name)
                    and val.func.id == "offline_go_env",
                    f"{rel} env keyword must call offline_go_env()",
                )

    def test_fresh_import_inserts_tools_dir_into_sys_path(self):
        import importlib.util

        saved = list(sys.path)
        try:
            sys.path[:] = [p for p in sys.path if pathlib.Path(p).resolve() != TOOLS_DIR]
            for name, path in (
                ("check_cases_fresh", TOOLS_DIR / "check_cases.py"),
                ("export_cases_fresh", TOOLS_DIR / "export_cases.py"),
                ("dtl_export_fresh", TOOLS_DIR / "dtl" / "export.py"),
                ("dql_export_fresh", TOOLS_DIR / "dql" / "py" / "export.py"),
            ):
                spec = importlib.util.spec_from_file_location(name, path)
                mod = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(mod)
                sys.path[:] = [p for p in sys.path if pathlib.Path(p).resolve() != TOOLS_DIR]
        finally:
            sys.path[:] = saved


if __name__ == "__main__":
    unittest.main()
