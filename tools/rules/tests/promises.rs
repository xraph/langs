//! `rules promises`

mod common;

use common::{Ran, Repo, manifest, output};
use std::os::unix::ffi::OsStrExt;

const PIECES: &str = "\
# The plan

| Level | Which pieces | What you do |
|---|---|---|
| 7.7 Not a piece, its table has other columns in another order | x | y |

### Phase 1: storage core

| Piece | Needs | Level |
|---|---|---|
| 1.1 Project setup, the same CI rules | 0.8, 0.11 | A |
| 1.2 Second piece | 1.1 | A |
| 1.10 Rows | 1.1 | A |
| 1.16 Transactions | 1.1, 1.10 | A |

### Phase 2: languages

| Piece | Needs | Level |
|---|---|---|
| 2.4 `dtl-lang`: reading the language | 1.1 | B |
";

/// A repository with `PIECES`, `docs/promises.md`, `finished.txt`, a root crate manifest, these
/// files, and cargo output in `ran.txt`. There is no `rules.conf`, because `rules promises` needs
/// none.
fn repo_with(
    doc: &str,
    finished: &str,
    files: &[(&str, &str)],
    programs: &[(&str, &[&str])],
) -> Repo {
    let repo = Repo::new();
    repo.write("docs/building.md", PIECES);
    repo.write("docs/promises.md", doc);
    repo.write("finished.txt", finished);
    repo.write("Cargo.toml", &manifest("small"));
    std::fs::create_dir_all(repo.dir().join("tests")).unwrap();
    for (path, text) in files {
        repo.write(path, text);
    }
    repo.write("ran.txt", &output(programs));
    repo
}

/// Runs `rules promises` with the standard files and `tests` as the covers folder.
fn run(repo: &Repo) -> Ran {
    run_with(repo, &["docs/promises.md"], &["tests"])
}

fn run_with(repo: &Repo, docs: &[&str], covers: &[&str]) -> Ran {
    let mut args = vec!["promises", "--pieces", "docs/building.md", "--docs"];
    args.extend(docs);
    args.extend(["--finished", "finished.txt", "--covers"]);
    args.extend(covers);
    args.extend(["--ran", "ran.txt"]);
    repo.run(&args)
}

/// A test function covered by these promise ids.
fn cover(ids: &[&str], name: &str) -> String {
    let lines: String = ids
        .iter()
        .map(|id| format!("// covers-promise: {id}\n"))
        .collect();
    format!("{lines}#[test]\nfn {name}() {{}}\n")
}

/// Asserts exact code and exact sorted `promises: <line>` entries.
#[track_caller]
fn has_exact(ran: &Ran, code: i32, expected: &[&str]) {
    if ran.code != code {
        ran.fail(&format!("expected code {code} for {expected:?}"));
    }
    let want: Vec<String> = expected
        .iter()
        .map(|line| format!("promises: {line}"))
        .collect();
    let got: Vec<String> = ran.lines().into_iter().map(str::to_string).collect();
    if got != want {
        ran.fail(&format!("expected lines {want:?}, got {got:?}"));
    }
}

/// Asserts a malformed mark line (exit 1, `<path>:<line>: <what is wrong>`).
#[track_caller]
fn is_malformed(ran: &Ran, prefix: &str) {
    if ran.code != 1 {
        ran.fail(&format!("expected exit 1 for malformed mark `{prefix}`"));
    }
    let lines = ran.lines();
    if lines.is_empty()
        || !lines
            .iter()
            .all(|line| line.starts_with(&format!("promises: {prefix}: ")))
    {
        ran.fail(&format!(
            "expected `promises: {prefix}: ...`, got {lines:?}"
        ));
    }
    if !lines.is_sorted() {
        ran.fail("the lines should be sorted");
    }
}

/// Asserts a direct `docs/promises.md` line 1 is malformed.
#[track_caller]
fn check_bad_line(line: &str) {
    let repo = repo_with(&format!("{line}\n"), "", &[], &[("tests/a.rs", &["p"])]);
    is_malformed(&run(&repo), "docs/promises.md:1");
}

// 1. Valid promise marks.

#[test]
fn valid_marks_with_passing_tests_are_ok() {
    let doc = "\
# Promises

<!-- promise: log-order | 1.1 -->
<!-- promise: key-nfc | 1.2, 1.10 -->
<!-- promise:compact|1.1-->
 \t<!-- promise: padded | 1.1 -->\t 
<!-- promise: has internal spaces | 1.1 -->
<!-- promise: café-日本語 | 1.1 -->
<!-- promise: `backticks` in id | 1.1 -->
";
    let test = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}",
        cover(&["log-order"], "t1"),
        cover(&["key-nfc"], "t2"),
        cover(&["compact"], "t3"),
        cover(&["padded"], "t4"),
        cover(&["has internal spaces"], "t5"),
        cover(&["café-日本語"], "t6"),
        cover(&["`backticks` in id"], "t7"),
    );
    let repo = repo_with(
        doc,
        "1.1\n1.2\n1.10\n",
        &[("tests/a.rs", &test)],
        &[("tests/a.rs", &["t1", "t2", "t3", "t4", "t5", "t6", "t7"])],
    );
    run(&repo).ok();
}

#[test]
fn empty_doc_and_doc_without_marks_are_ok() {
    for doc in ["", "# Title\n\nJust prose.\n"] {
        let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
        run(&repo).ok();
    }
}

#[test]
fn later_and_not_planned_marks_are_left_out() {
    let doc = "\
<!-- promise: someday | 1.1 later -->
<!-- promise: future-pair | 1.2 later, 9.9 later -->
<!-- promise: dropped | Not planned -->
<!-- promise: dropped-with-piece | Not planned, 1.1 -->
<!-- promise: dropped-note | Not planned for now -->
<!-- promise: kept | 1.1, 9.9 later -->
";
    let repo = repo_with(doc, "1.1\n", &[], &[("tests/a.rs", &["p"])]);
    has_exact(
        &run(&repo),
        1,
        &["kept: finished, but no passing test covers it"],
    );

    // Covering a left-out promise fails because it was not kept.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[(
            "tests/a.rs",
            &format!("{}\n{}", cover(&["kept"], "p"), cover(&["dropped"], "q")),
        )],
        &[("tests/a.rs", &["p", "q"])],
    );
    has_exact(
        &run(&repo),
        1,
        &["tests/a.rs:5: no promise has the id `dropped`"],
    );

    // Left-out marks do not collide with a kept mark sharing the same id.
    let doc = "\
<!-- promise: same | 1.1 -->
<!-- promise: same | 1.2 later -->
<!-- promise: same | Not planned -->
";
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("tests/a.rs", &cover(&["same"], "p"))],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).ok();
}

#[test]
fn multiple_docs_and_covers_args_work_in_both_forms() {
    let repo = repo_with(
        "<!-- promise: one | 1.1 -->\n",
        "1.1\n",
        &[
            ("docs/more.md", "<!-- promise: two | 1.1 -->\n"),
            ("tests/a.rs", &cover(&["one"], "p1")),
            ("tests/b.rs", &cover(&["two"], "p2")),
            ("other/c.rs", ""),
        ],
        &[("tests/a.rs", &["p1"]), ("tests/b.rs", &["p2"])],
    );
    for (docs, covers) in [
        (
            &["docs/promises.md", "docs/more.md"][..],
            &["tests", "other"][..],
        ),
        (
            &["docs/promises.md", "--docs", "docs/more.md"][..],
            &["tests", "--covers", "other"][..],
        ),
        (&["docs/"][..], &["tests/"][..]),
    ] {
        run_with(&repo, docs, covers).ok();
    }
}

// 2. Malformed promise marks.

#[test]
fn malformed_marks_are_reported_with_path_and_line() {
    for line in [
        "<!-- promise: id | 1.1",
        "<!-- promise: id 1.1 -->",
        "<!-- promise: a | b | 1.1 -->",
        "<!-- promise: a | 1.1 | 1.2 -->",
        "<!-- promise: | 1.1 -->",
        "<!-- promise:   | 1.1 -->",
        "<!-- promise: id | -->",
        "<!-- promise: id |   -->",
        "<!--promise: a | 1.1 -->",
        "<!--  promise: a | 1.1 -->",
        "<!-- Promise: a | 1.1 -->",
        "<!-- PROMISE: a | 1.1 -->",
        "<!-- promise: a\tb | 1.1 -->",
        "<!-- promise: a\x07b | 1.1 -->",
        "<!-- promise: a\x7fb | 1.1 -->",
        "<!-- promise: a --> b | 1.1 -->",
        "<!-- promise: a | 1.1 --> -->",
        "before <!-- promise: a | 1.1 -->",
        "<!-- promise: a | 1.1 --> after",
        "\u{00a0}<!-- promise: a | 1.1 -->",
        "<!-- promise: a | 1.1 -->\u{00a0}",
        "`example:` <!-- promise: a | 1.1 -->",
        "<!-- <!-- promise: a | 1.1 --> -->",
        "<!-- promise: a | 1.1 --> <!-- promise: b | 1.1 -->",
        "<!-- promise: a | 1.1 --> `x`",
        "` <!-- promise: a | 1.1 -->",
    ] {
        println!("malformed: {line:?}");
        check_bad_line(line);
    }

    // Correct line number when earlier lines are prose.
    let doc = "# Heading\n\nParagraph.\n<!-- promise: bad | -->\n";
    let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
    is_malformed(&run(&repo), "docs/promises.md:4");
}

#[test]
fn marks_inside_multiline_html_comments_are_still_parsed() {
    let doc = "<!--\n<!-- promise: hidden | 1.1 -->\n-->\n";
    let repo = repo_with(doc, "1.1\n", &[], &[("tests/a.rs", &["p"])]);
    has_exact(
        &run(&repo),
        1,
        &["hidden: finished, but no passing test covers it"],
    );

    let doc = "<!--\n<!-- promise: bad-hidden | 9.9 -->\n-->\n";
    let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
    has_exact(&run(&repo), 1, &["bad-hidden: `9.9` is no piece"]);
}

// 3. Fenced code blocks and inline code spans.

#[test]
fn marks_inside_fenced_code_blocks_are_ignored() {
    let doc = "\
```markdown
<!-- promise: ignored-bt | 9.9 -->
<!-- promise: malformed-bt | -->
~~~
```

~~~
<!-- promise: ignored-tilde | 9.9 -->
```
~~~

````
```
<!-- promise: ignored-four | 9.9 -->
```
````

<!-- promise: real | 1.1 -->
";
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("tests/a.rs", &cover(&["real"], "p"))],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).ok();

    // Four leading spaces do not start a fence, so the mark after them is parsed.
    let doc = "    ```\n<!-- promise: after-four-spaces | 9.9 -->\n    ```\n";
    let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
    has_exact(&run(&repo), 1, &["after-four-spaces: `9.9` is no piece"]);
}

#[test]
fn unclosed_code_fence_is_exit_2() {
    for fence in ["```", "~~~"] {
        let doc = format!("{fence}\n<!-- promise: a | 1.1 -->\n");
        let repo = repo_with(&doc, "", &[], &[("tests/a.rs", &["p"])]);
        let ran = run(&repo);
        ran.wrong();
        assert!(
            ran.text
                .contains("docs/promises.md has code that never ends"),
            "unexpected output: {}",
            ran.text
        );
    }

    let repo = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    repo.write("docs/building.md", &format!("{PIECES}\n```\n"));
    let ran = run(&repo);
    ran.wrong();
    assert!(
        ran.text
            .contains("docs/building.md has code that never ends"),
        "unexpected output: {}",
        ran.text
    );
}

#[test]
fn marks_inside_inline_code_spans_are_ignored() {
    let doc = "\
Use `<!-- promise: id | 1.1 -->` for a promise.
Or `` <!-- promise: id | 9.9 --> `` with double backticks.
Or `` ` <!-- promise: id | --> `` containing a single backtick.
Two spans `x` and `<!-- promise: id | -->` on one line.
";
    let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
    run(&repo).ok();
}

// 4. Piece validation, finished list, duplicates, and --pieces tables.

#[test]
fn invalid_and_unknown_pieces_are_reported() {
    let doc = "\
<!-- promise: partial | 1.1 -->
<!-- promise: leading-zero | 1.01 -->
<!-- promise: triple | 1.1.1 -->
<!-- promise: single | 1 -->
<!-- promise: bad-later-dot | 1. later -->
<!-- promise: bad-later-alpha | x.2 later -->
<!-- promise: phase-table | 7.7 -->
<!-- promise: trailing-comma | 1.1, -->
<!-- promise: leading-comma | , 1.1 -->
<!-- promise: only-comma | , -->
<!-- promise: late-not-planned | 1.1, Not planned -->
<!-- promise: lower-not-planned | not planned -->
<!-- promise: missing-num | 9.9 -->
";
    let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
    has_exact(
        &run(&repo),
        1,
        &[
            "bad-later-alpha: `x.2 later` is no piece",
            "bad-later-dot: `1. later` is no piece",
            "late-not-planned: `Not planned` is no piece",
            "leading-comma: `` is no piece",
            "leading-zero: `1.01` is no piece",
            "lower-not-planned: `not planned` is no piece",
            "missing-num: `9.9` is no piece",
            "only-comma: `` is no piece",
            "phase-table: `7.7` is no piece",
            "single: `1` is no piece",
            "trailing-comma: `` is no piece",
            "triple: `1.1.1` is no piece",
        ],
    );

    // Partial prefix check when only 1.10 exists and 1.1 does not.
    let repo = repo_with(
        "<!-- promise: alone | 1.1 -->\n",
        "",
        &[],
        &[("tests/a.rs", &["p"])],
    );
    repo.write(
        "docs/building.md",
        "| Piece | Needs |\n|---|---|\n| 1.10 Rows | |\n",
    );
    has_exact(&run(&repo), 1, &["alone: `1.1` is no piece"]);
}

#[test]
fn finished_list_trims_blanks_and_rejects_unknown_pieces() {
    let repo = repo_with(
        "<!-- promise: one | 1.1 -->\n",
        "\n  1.1  \n\n  3.5\n",
        &[],
        &[("tests/a.rs", &["p"])],
    );
    has_exact(
        &run(&repo),
        1,
        &[
            "finished.txt names 3.5, which is no piece",
            "one: finished, but no passing test covers it",
        ],
    );
}

#[test]
fn duplicate_ids_are_reported_within_one_file_two_files_and_overlapping_args() {
    let doc = "<!-- promise: dup | 1.1 -->\n<!-- promise: dup | 1.2 -->\n";
    let repo = repo_with(doc, "", &[], &[("tests/a.rs", &["p"])]);
    has_exact(&run(&repo), 1, &["dup: 2 marks have this promise"]);

    let repo = repo_with(
        "<!-- promise: shared | 1.1 -->\n",
        "",
        &[("docs/other.md", "<!-- promise: shared | 1.2 -->\n")],
        &[("tests/a.rs", &["p"])],
    );
    has_exact(
        &run_with(&repo, &["docs/promises.md", "docs/other.md"], &["tests"]),
        1,
        &["shared: 2 marks have this promise"],
    );

    // Overlapping --docs arguments are not deduplicated.
    let repo = repo_with(
        "<!-- promise: overlap | 1.1 -->\n",
        "",
        &[],
        &[("tests/a.rs", &["p"])],
    );
    has_exact(
        &run_with(&repo, &["docs", "docs/promises.md"], &["tests"]),
        1,
        &["overlap: 2 marks have this promise"],
    );
}

#[test]
fn pieces_with_zero_piece_tables_is_allowed_and_near_miss_heading_is_exit_2() {
    let repo = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    repo.write("docs/building.md", "# Empty plan\n\nNo tables yet.\n");
    run(&repo).ok();

    let repo = repo_with(
        "<!-- promise: one | 1.1 -->\n",
        "",
        &[],
        &[("tests/a.rs", &["p"])],
    );
    repo.write("docs/building.md", "# Empty plan\n");
    has_exact(&run(&repo), 1, &["one: `1.1` is no piece"]);

    for heading in ["piece", "Pieces", "**Piece**", "`piece`"] {
        let repo = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
        repo.write(
            "docs/building.md",
            &format!("| {heading} | Needs |\n|---|---|\n| 1.1 One | |\n"),
        );
        run(&repo).wrong();
    }
}

// 5. Rust test markers (// covers-promise:) and interaction with rules cases.

#[test]
fn unfinished_and_partly_finished_promises_behave_properly() {
    let doc = "\
<!-- promise: unfinished | 1.2 -->
<!-- promise: early | 1.2 -->
<!-- promise: both | 1.1, 1.2 -->
";
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("tests/a.rs", &cover(&["early"], "p"))],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).ok();

    // Once both pieces of `both` are finished, it requires a passing test.
    let repo = repo_with(
        doc,
        "1.1\n1.2\n",
        &[("tests/a.rs", &cover(&["early"], "p"))],
        &[("tests/a.rs", &["p"])],
    );
    has_exact(
        &run(&repo),
        1,
        &[
            "both: finished, but no passing test covers it",
            "unfinished: finished, but no passing test covers it",
        ],
    );
}

#[test]
fn unknown_promise_in_test_is_reported() {
    let repo = repo_with(
        "<!-- promise: real | 1.1 -->\n",
        "",
        &[(
            "tests/a.rs",
            &format!("{}\n{}", cover(&["ghost"], "p1"), cover(&[""], "p2")),
        )],
        &[("tests/a.rs", &["p1", "p2"])],
    );
    has_exact(
        &run(&repo),
        1,
        &[
            "tests/a.rs:1: no promise has the id `ghost`",
            "tests/a.rs:5: no promise has the id ``",
        ],
    );
}

#[test]
fn orphan_covers_promise_lines_are_reported() {
    let doc = "<!-- promise: real | 1.1 -->\n";
    let orphans = [
        "// covers-promise: real\n",
        "// covers-promise: real\n\n#[test]\nfn p() {}\n",
        "// covers-promise: real\n// plain comment\n#[test]\nfn p() {}\n",
        "// covers-promise: real\n/* block comment */\n#[test]\nfn p() {}\n",
        "// covers-promise: real\n//// four slashes\n#[test]\nfn p() {}\n",
        "#[test]\nfn p() {} // covers-promise: real\n#[test]\nfn q() {}\n",
        "// covers-promise: real\nfn not_a_test() {}\n",
        "macro_rules! m {\n    ($n:ident) => {\n        // covers-promise: real\n        #[test]\n        fn $n() {}\n    };\n}\nm!(p);\n",
    ];
    for suite in orphans {
        println!("orphan:\n{suite}");
        let repo = repo_with(doc, "", &[("tests/a.rs", suite)], &[("tests/a.rs", &["p"])]);
        let ran = run(&repo);
        if ran.code != 1 || !ran.text.contains("no test right under `real`") {
            ran.fail("expected orphan error for `real`");
        }
    }
}

#[test]
fn chaining_with_multiple_promise_lines_covers_lines_and_doc_comments_works() {
    let doc = "\
<!-- promise: p1 | 1.1 -->
<!-- promise: p2 | 1.1 -->
<!-- promise: p3 | 1.1 -->
<!-- promise: p4 | 1.1 -->
";
    let suite = "\
// covers-promise: p1
// covers-promise: p2
/// Doc comment
#[test]
fn first() {}

// covers: Case one
// covers-promise: p3
/** Block doc comment. */
#[test]
fn second() {}

// covers-promise: p4
// covers: Case two
/** Multi-line
 * doc comment. */
/// Another doc line.
#[test]
fn third() {}
";
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            (
                "docs/cases.md",
                "| Case | Piece |\n|---|---|\n| Case one | 1.1 |\n| Case two | 1.1 |\n",
            ),
            ("tests/a.rs", suite),
        ],
        &[("tests/a.rs", &["first", "second", "third"])],
    );
    run(&repo).ok();

    // `rules cases` ignores `// covers-promise:` and still chains `// covers:` across it.
    repo.run(&[
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "--finished",
        "finished.txt",
        "--covers",
        "tests",
    ])
    .ok();
}

#[test]
fn covers_promise_in_strings_or_block_comments_is_ignored_and_inner_attrs_allow_it() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    for suite in [
        "const S: &str = \"\n// covers-promise: p1\n#[test]\nfn p() {}\n\";\n",
        "/*\n// covers-promise: p1\n#[test]\nfn p() {}\n*/\n",
    ] {
        let repo = repo_with(
            doc,
            "1.1\n",
            &[("tests/a.rs", suite)],
            &[("tests/a.rs", &["p"])],
        );
        has_exact(
            &run(&repo),
            1,
            &["p1: finished, but no passing test covers it"],
        );
    }

    let repo = repo_with(
        doc,
        "1.1\n",
        &[(
            "tests/a.rs",
            "#![allow(dead_code)]\n// covers-promise: p1\n#[test]\nfn p() {}\n",
        )],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).ok();
}

#[test]
fn ignored_test_covers_nothing() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    for suite in [
        "// covers-promise: p1\n#[test]\n#[ignore]\nfn p() {}\n",
        "// covers-promise: p1\n#[ignore = \"slow\"]\n#[test]\nfn p() {}\n",
        "// covers-promise: p1\n#[test]\n#[r#ignore]\nfn p() {}\n",
    ] {
        let repo = repo_with(
            doc,
            "1.1\n",
            &[("tests/a.rs", suite)],
            &[("tests/a.rs", &["p ... ignored"])],
        );
        has_exact(
            &run(&repo),
            1,
            &["p1: finished, but no passing test covers it"],
        );
    }

    // When unfinished, an ignored test with a valid marker is not itself an error.
    let repo = repo_with(
        doc,
        "",
        &[(
            "tests/a.rs",
            "// covers-promise: p1\n#[test]\n#[ignore]\nfn p() {}\n",
        )],
        &[("tests/a.rs", &["p ... ignored"])],
    );
    run(&repo).ok();
}

#[test]
fn covers_and_covers_promise_do_not_satisfy_each_other() {
    let repo = repo_with(
        "<!-- promise: One | 1.1 -->\n",
        "1.1\n",
        &[
            (
                "docs/cases.md",
                "| Case | Piece |\n|---|---|\n| One | 1.1 |\n",
            ),
            ("tests/a.rs", "// covers: One\n#[test]\nfn p() {}\n"),
        ],
        &[("tests/a.rs", &["p"])],
    );
    has_exact(
        &run(&repo),
        1,
        &["One: finished, but no passing test covers it"],
    );

    let repo = repo_with(
        "<!-- promise: One | 1.1 -->\n",
        "1.1\n",
        &[
            (
                "docs/cases.md",
                "| Case | Piece |\n|---|---|\n| One | 1.1 |\n",
            ),
            ("tests/a.rs", &cover(&["One"], "p")),
        ],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).ok();
    repo.run(&[
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "--finished",
        "finished.txt",
        "--covers",
        "tests",
    ])
    .broken(&["One"]);
}

// 6. Matching --ran, root src/ files, src/ mod chains, shadowing, and tainting.

#[test]
fn empty_or_non_cargo_ran_is_exit_2() {
    for ran_text in [
        "",
        "Compiling small v0.1.0\n",
        &output(&[("tests/a.rs", &[])]),
    ] {
        let repo = repo_with("", "", &[], &[]);
        repo.write("ran.txt", ran_text);
        run(&repo).wrong();
    }

    // A program that stopped before printing its first result is not empty; it fails with exit 1.
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["p1"], "p"))],
        &[],
    );
    repo.write(
        "ran.txt",
        "     Running tests/a.rs (target/debug/deps/a-1)\n\nrunning 1 test\n",
    );
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );
}

#[test]
fn doc_tests_only_ran_is_not_empty_but_does_not_cover_promises() {
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["p1"], "p"))],
        &[("Doc-tests small", &["p"])],
    );
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );
}

#[test]
fn integration_tests_should_panic_and_raw_identifiers_match_ran() {
    let doc =
        "<!-- promise: p1 | 1.1 -->\n<!-- promise: p2 | 1.1 -->\n<!-- promise: p3 | 1.1 -->\n";
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            ("tests/a.rs", &cover(&["p1"], "p")),
            ("tests/b/main.rs", &cover(&["p2"], "boom")),
            (
                "tests/c.rs",
                "mod r#type {\n// covers-promise: p3\n#[test]\nfn r#match() {}\n}\n",
            ),
        ],
        &[
            ("tests/a.rs", &["p"]),
            ("tests/b/main.rs", &["boom - should panic"]),
            ("tests/c.rs", &["r#type::r#match"]),
        ],
    );
    run(&repo).ok();
}

#[test]
fn missing_failed_incomplete_and_filtered_ran_entries_do_not_pass() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    let suite = cover(&["p1"], "p");
    for ran_text in [
        output(&[("tests/a.rs", &["other"])]),
        output(&[("tests/a.rs", &["p ... FAILED"])]),
        output(&[("tests/a.rs", &["p ... ignored"])]),
        "     Running tests/a.rs (target/debug/deps/a-1)\n\nrunning 1 test\ntest p ... ok\n".into(),
        "     Running tests/a.rs (target/debug/deps/a-1)\n\nrunning 1 test\ntest p ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s\n".into(),
    ] {
        let repo = repo_with(doc, "1.1\n", &[("tests/a.rs", &suite)], &[]);
        repo.write("ran.txt", &ran_text);
        has_exact(
            &run(&repo),
            1,
            &["p1: finished, but no passing test covers it"],
        );
    }
}

#[test]
fn same_test_name_across_crates_fails_closed_when_one_fails_or_aborts() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    let suite = cover(&["p1"], "p");

    // Both pass.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("tests/a.rs", &suite)],
        &[("tests/a.rs", &["p"]), ("tests/a.rs", &["p"])],
    );
    run(&repo).ok();

    // One ok, one FAILED.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("tests/a.rs", &suite)],
        &[("tests/a.rs", &["p"]), ("tests/a.rs", &["p ... FAILED"])],
    );
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // One ok, one ignored.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("tests/a.rs", &suite)],
        &[("tests/a.rs", &["p"]), ("tests/a.rs", &["p ... ignored"])],
    );
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // One ok, one incomplete program that aborted before printing `p`.
    let repo = repo_with(doc, "1.1\n", &[("tests/a.rs", &suite)], &[]);
    let aborted = format!(
        "{}     Running tests/a.rs (target/debug/deps/other-1)\n\nrunning 2 tests\ntest other ... ok\n",
        output(&[("tests/a.rs", &["p"])])
    );
    repo.write("ran.txt", &aborted);
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );
}

#[test]
fn shared_test_module_tainting_and_unrelated_isolation() {
    let doc = "<!-- promise: shared | 1.1 -->\n";
    let shared = ("tests/common/mod.rs", cover(&["shared"], "p"));

    // Passing in tests/a.rs works when all programs are fine.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[(shared.0, &shared.1), ("tests/a.rs", "mod common;\n")],
        &[("tests/a.rs", &["common::p"])],
    );
    run(&repo).ok();

    // Tainted when another integration test binary is incomplete.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            (shared.0, &shared.1),
            ("tests/a.rs", "mod common;\n"),
            ("tests/b.rs", ""),
        ],
        &[],
    );
    let ran_text = format!(
        "{}     Running tests/b.rs (target/debug/deps/b-1)\n\nrunning 1 test\ntest other ... ok\n",
        output(&[("tests/a.rs", &["common::p"])])
    );
    repo.write("ran.txt", &ran_text);
    has_exact(
        &run(&repo),
        1,
        &["shared: finished, but no passing test covers it"],
    );

    // NOT tainted when an unrelated unit test binary (src/lib.rs) is incomplete.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[(shared.0, &shared.1), ("tests/a.rs", "mod common;\n")],
        &[],
    );
    let ran_text = format!(
        "{}     Running unittests src/lib.rs (target/debug/deps/lib-1)\n\nrunning 1 test\ntest other ... ok\n",
        output(&[("tests/a.rs", &["common::p"])])
    );
    repo.write("ran.txt", &ran_text);
    run(&repo).ok();

    // Unrelated tests/a.rs::p is NOT tainted when tests/b.rs is incomplete.
    let repo = repo_with(
        "<!-- promise: own | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["own"], "p")), ("tests/b.rs", "")],
        &[],
    );
    let ran_text = format!(
        "{}     Running tests/b.rs (target/debug/deps/b-1)\n\nrunning 1 test\ntest other ... ok\n",
        output(&[("tests/a.rs", &["p"])])
    );
    repo.write("ran.txt", &ran_text);
    run(&repo).ok();
}

#[test]
fn inline_mod_common_shadows_shared_common_module() {
    let doc = "<!-- promise: shared | 1.1 -->\n";
    let shared = ("tests/common/mod.rs", cover(&["shared"], "p"));
    let inline = "mod common {\n    #[test]\n    fn p() {}\n}\n";

    // Only tests/b.rs ran `common::p`, and its inline `mod common` shadows `tests/common/mod.rs`.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[(shared.0, &shared.1), ("tests/b.rs", inline)],
        &[("tests/b.rs", &["common::p"])],
    );
    has_exact(
        &run(&repo),
        1,
        &["shared: finished, but no passing test covers it"],
    );

    // Inline `common::p` ignored in fine `tests/b.rs` does not block `tests/a.rs` passing shared.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            (shared.0, &shared.1),
            ("tests/a.rs", "mod common;\n"),
            ("tests/b.rs", inline),
        ],
        &[
            ("tests/a.rs", &["common::p"]),
            ("tests/b.rs", &["common::p ... ignored"]),
        ],
    );
    run(&repo).ok();

    // Without inline `mod common` in `tests/b.rs`, ignored resolves to shared and blocks it.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            (shared.0, &shared.1),
            ("tests/a.rs", "mod common;\n"),
            ("tests/b.rs", "mod common;\n"),
        ],
        &[
            ("tests/a.rs", &["common::p"]),
            ("tests/b.rs", &["common::p ... ignored"]),
        ],
    );
    has_exact(
        &run(&repo),
        1,
        &["shared: finished, but no passing test covers it"],
    );

    // Inline `common::p` FAILED in `tests/b.rs` still taints shared `tests/common/mod.rs`.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            (shared.0, &shared.1),
            ("tests/a.rs", "mod common;\n"),
            ("tests/b.rs", inline),
        ],
        &[
            ("tests/a.rs", &["common::p"]),
            ("tests/b.rs", &["common::p ... FAILED"]),
        ],
    );
    has_exact(
        &run(&repo),
        1,
        &["shared: finished, but no passing test covers it"],
    );

    // Submodule beside `tests/b/main.rs` matches via the folder prefix.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            ("tests/b/main.rs", "mod sub;\n"),
            ("tests/b/sub.rs", &cover(&["shared"], "p")),
        ],
        &[("tests/b/main.rs", &["sub::p"])],
    );
    run(&repo).ok();
}

#[test]
fn root_src_files_and_lib_precedence_over_main() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    let test = cover(&["p1"], "p");

    // src/lib.rs, src/main.rs (without src/lib.rs), src/bin/tool.rs, src/bin/sub/main.rs.
    for (file, program) in [
        ("src/lib.rs", "unittests src/lib.rs"),
        ("src/main.rs", "unittests src/main.rs"),
        ("src/bin/tool.rs", "unittests src/bin/tool.rs"),
        ("src/bin/sub/main.rs", "unittests src/bin/sub/main.rs"),
    ] {
        println!("root file: {file}");
        let repo = repo_with(doc, "1.1\n", &[(file, &test)], &[(program, &["p"])]);
        run_with(&repo, &["docs/promises.md"], &["src"]).ok();
    }

    // src/main.rs WITH src/lib.rs present does NOT count as a unit-test root.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("src/lib.rs", ""), ("src/main.rs", &test)],
        &[("unittests src/main.rs", &["p"])],
    );
    has_exact(
        &run_with(&repo, &["docs/promises.md"], &["src"]),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // Incomplete src/lib.rs taints src/lib.rs::p, but not src/bin/tool.rs::p.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("src/lib.rs", ""), ("src/bin/tool.rs", &test)],
        &[],
    );
    let ran_text = format!(
        "{}     Running unittests src/lib.rs (target/debug/deps/lib-1)\n\nrunning 1 test\ntest other ... ok\n",
        output(&[("unittests src/bin/tool.rs", &["p"])])
    );
    repo.write("ran.txt", &ran_text);
    run_with(&repo, &["docs/promises.md"], &["src"]).ok();

    let repo = repo_with(doc, "1.1\n", &[("src/lib.rs", &test)], &[]);
    repo.write(
        "ran.txt",
        "     Running unittests src/lib.rs (target/debug/deps/lib-1)\n\nrunning 2 tests\ntest other ... ok\n",
    );
    has_exact(
        &run_with(&repo, &["docs/promises.md"], &["src"]),
        1,
        &["p1: finished, but no passing test covers it"],
    );
}

#[test]
fn nested_src_module_chains_require_plain_mod_lines_inside_covers() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    let test = cover(&["p1"], "p");

    for path in ["src/a/tests.rs", "src/a/tests/mod.rs"] {
        let repo = repo_with(
            doc,
            "1.1\n",
            &[(path, &test)],
            &[("unittests src/lib.rs", &["a::tests::p"])],
        );
        repo.lead_to("src/lib.rs", path);
        run_with(&repo, &["docs/promises.md"], &["src"]).ok();

        // Reading only `src/a` cannot see parent modules outside --covers.
        has_exact(
            &run_with(&repo, &["docs/promises.md"], &["src/a"]),
            1,
            &["p1: finished, but no passing test covers it"],
        );
    }

    // Missing `mod a;` in `src/lib.rs`.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            ("src/lib.rs", ""),
            ("src/a.rs", "#[cfg(test)]\nmod tests;\n"),
            ("src/a/tests.rs", &test),
        ],
        &[("unittests src/lib.rs", &["a::tests::p"])],
    );
    has_exact(
        &run_with(&repo, &["docs/promises.md"], &["src"]),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // Non-plain `#[cfg(feature = "x")]` on `mod a;`.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[
            ("src/lib.rs", "#[cfg(feature = \"x\")]\nmod a;\n"),
            ("src/a.rs", "#[cfg(test)]\nmod tests;\n"),
            ("src/a/tests.rs", &test),
        ],
        &[("unittests src/lib.rs", &["a::tests::p"])],
    );
    has_exact(
        &run_with(&repo, &["docs/promises.md"], &["src"]),
        1,
        &["p1: finished, but no passing test covers it"],
    );
}

#[test]
fn files_without_a_real_enclosing_cargo_toml_or_outside_src_and_tests_do_not_match() {
    let doc = "<!-- promise: p1 | 1.1 -->\n";
    let test = cover(&["p1"], "p");

    // No Cargo.toml anywhere.
    let repo = Repo::new();
    repo.write("docs/building.md", PIECES);
    repo.write("docs/promises.md", doc);
    repo.write("finished.txt", "1.1\n");
    repo.write("tests/a.rs", &test);
    repo.write("ran.txt", &output(&[("tests/a.rs", &["p"])]));
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // Cargo.toml is a symlink.
    repo.write("elsewhere/Cargo.toml", &manifest("small"));
    repo.link("elsewhere/Cargo.toml", "Cargo.toml");
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // Cargo.toml is a directory.
    repo.remove("Cargo.toml");
    std::fs::create_dir(repo.dir().join("Cargo.toml")).unwrap();
    has_exact(
        &run(&repo),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // File in `suite/` (neither `src/` nor `tests/`) does not match any program place.
    let repo = repo_with(
        doc,
        "1.1\n",
        &[("suite/a.rs", &test)],
        &[("tests/a.rs", &["p"])],
    );
    has_exact(
        &run_with(&repo, &["docs/promises.md"], &["suite"]),
        1,
        &["p1: finished, but no passing test covers it"],
    );

    // Nested workspace crate resolves relative to the closest enclosing Cargo.toml.
    let repo = Repo::new();
    repo.write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    repo.write("crates/one/Cargo.toml", &manifest("one"));
    repo.write("crates/one/tests/a.rs", &test);
    repo.write("docs/building.md", PIECES);
    repo.write("docs/promises.md", doc);
    repo.write("finished.txt", "1.1\n");
    repo.write("ran.txt", &output(&[("tests/a.rs", &["p"])]));
    run_with(&repo, &["docs/promises.md"], &["crates/one/tests"]).ok();
}

// 7. --docs, --covers, rules.conf, outside, symlinks, non-UTF-8, unreadable, and CLI errors.

#[test]
fn docs_reading_handles_extensionless_files_non_recursive_dirs_and_uppercase_md() {
    // Direct file without `.md` extension works.
    let repo = repo_with(
        "",
        "1.1\n",
        &[
            ("docs/notes", "<!-- promise: ext | 1.1 -->\n"),
            ("tests/a.rs", &cover(&["ext"], "p")),
        ],
        &[("tests/a.rs", &["p"])],
    );
    run_with(&repo, &["docs/notes"], &["tests"]).ok();

    // Directory scan is non-recursive and skips subdirectories even named `notes.md/`.
    let repo = repo_with(
        "<!-- promise: top | 1.1 -->\n",
        "1.1\n",
        &[
            ("docs/sub/bad.md", "<!-- promise: bad | -->\n"),
            ("docs/notes.md/bad.md", "<!-- promise: bad2 | -->\n"),
            ("docs/UPPER.MD", "<!-- promise: upper | 1.1 -->\n"),
            (
                "tests/a.rs",
                &format!("{}\n{}", cover(&["top"], "p1"), cover(&["upper"], "p2")),
            ),
        ],
        &[("tests/a.rs", &["p1", "p2"])],
    );
    run_with(&repo, &["docs"], &["tests"]).ok();

    // Directory with zero `.md` files (after skipping subdirectories) is exit 2.
    let repo = repo_with(
        "",
        "",
        &[
            ("only/notes.txt", "<!-- promise: a | 1.1 -->\n"),
            ("only/notes.md/inner.md", "<!-- promise: b | 1.1 -->\n"),
        ],
        &[("tests/a.rs", &["p"])],
    );
    run_with(&repo, &["only"], &["tests"]).wrong();
}

#[test]
fn symlinks_and_missing_or_wrong_kind_paths_are_exit_2() {
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["p1"], "p"))],
        &[("tests/a.rs", &["p"])],
    );

    // Missing --docs, --pieces, --finished, --ran, --covers.
    run_with(&repo, &["docs/missing.md"], &["tests"]).wrong();
    run_with(&repo, &["docs/promises.md"], &["missing"]).wrong();
    for path in ["docs/building.md", "finished.txt", "ran.txt"] {
        let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
        copy.remove(path);
        run(&copy).wrong();
    }

    // Direct --docs symlink to file or dir is exit 2.
    repo.link("docs/promises.md", "docs/link.md");
    run_with(&repo, &["docs/link.md"], &["tests"]).wrong();
    repo.link("docs", "linked_docs");
    run_with(&repo, &["linked_docs"], &["tests"]).wrong();
    run_with(&repo, &["linked_docs/promises.md"], &["tests"]).wrong();

    // Symlink named `a.md` or `A.MD` in a --docs directory is exit 2.
    repo.write("plain_docs/real.md", "<!-- promise: p1 | 1.1 -->\n");
    repo.link("../docs/promises.md", "plain_docs/a.md");
    run_with(&repo, &["plain_docs"], &["tests"]).wrong();
    repo.remove("plain_docs/a.md");
    repo.link("../docs/promises.md", "plain_docs/A.MD");
    run_with(&repo, &["plain_docs"], &["tests"]).wrong();

    // Symlink to non-`.md` entry in a --docs directory is ignored.
    repo.remove("plain_docs/A.MD");
    repo.link("../docs/promises.md", "plain_docs/notes.txt");
    run_with(&repo, &["plain_docs"], &["tests"]).ok();

    // --covers as a file or symlink is exit 2.
    run_with(&repo, &["docs/promises.md"], &["tests/a.rs"]).wrong();
    repo.link("tests/a.rs", "tests/linked.rs");
    run(&repo).wrong();
    repo.remove("tests/linked.rs");
    repo.link("tests", "linked_tests");
    run_with(&repo, &["docs/promises.md"], &["linked_tests"]).wrong();

    // Inherited disk/conf path restrictions fail with exit 2.
    for bad in [".", "./docs", "docs/../docs", "docs//promises.md", "/"] {
        run_with(&repo, &[bad], &["tests"]).wrong();
    }
    for bad in [".", "./tests", "docs/../tests", "tests//a", "/"] {
        run_with(&repo, &["docs/promises.md"], &[bad]).wrong();
    }
}

#[test]
fn non_utf8_content_and_names_and_unreadable_files_are_exit_2() {
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["p1"], "p"))],
        &[("tests/a.rs", &["p"])],
    );

    // Non-UTF-8 content in --docs file and --covers .rs file.
    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    copy.write_bytes("docs/promises.md", b"# \xff\n");
    run(&copy).wrong();

    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    copy.write_bytes("tests/a.rs", b"// \xff\n");
    run(&copy).wrong();

    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    copy.write_bytes("ran.txt", b"\xff\n");
    run(&copy).wrong();

    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    copy.write_bytes("docs/building.md", b"# \xff\n");
    run(&copy).wrong();

    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    copy.write_bytes("finished.txt", b"\xff\n");
    run(&copy).wrong();

    // Non-UTF-8 entry name in --docs directory (macOS returns EILSEQ 92).
    let name = std::ffi::OsStr::from_bytes(b"\xff.md");
    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    match std::fs::write(copy.dir().join("docs").join(name), "") {
        Ok(()) => run_with(&copy, &["docs"], &["tests"]).wrong(),
        Err(why) => assert_eq!(why.raw_os_error(), Some(92), "a Mac says EILSEQ: {why}"),
    }

    // Non-UTF-8 entry name in --covers directory (macOS returns EILSEQ 92).
    let name = std::ffi::OsStr::from_bytes(b"\xff.rs");
    let copy = repo_with("", "", &[], &[("tests/a.rs", &["p"])]);
    match std::fs::write(copy.dir().join("tests").join(name), "") {
        Ok(()) => run(&copy).wrong(),
        Err(why) => assert_eq!(why.raw_os_error(), Some(92), "a Mac says EILSEQ: {why}"),
    }

    // Unreadable files and folders.
    for path in [
        "docs/promises.md",
        "docs/building.md",
        "finished.txt",
        "ran.txt",
        "tests/a.rs",
    ] {
        println!("unreadable: {path}");
        repo.while_unreadable(path, || run(&repo)).wrong();
    }
    repo.while_unreadable("docs", || run_with(&repo, &["docs"], &["tests"]))
        .wrong();
    repo.while_unreadable("tests", || run(&repo)).wrong();
}

#[test]
fn invalid_rust_bodyless_test_and_unreadable_separate_docs_folder_are_exit_2() {
    let repo = repo_with(
        "",
        "",
        &[("tests/a.rs", "fn open( {\n")],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).wrong();

    let repo = repo_with(
        "",
        "",
        &[("tests/a.rs", "#[test]\nfn p();\n")],
        &[("tests/a.rs", &["p"])],
    );
    run(&repo).wrong();

    let repo = repo_with(
        "",
        "",
        &[("other_docs/a.md", "")],
        &[("tests/a.rs", &["p"])],
    );
    repo.while_unreadable("other_docs", || {
        run_with(&repo, &["other_docs"], &["tests"])
    })
    .wrong();
}

#[test]
fn optional_rules_conf_and_outside_folders_are_honoured() {
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["p1"], "p"))],
        &[("tests/a.rs", &["p"])],
    );

    // Valid rules.conf without existing `outside` folder is fine.
    repo.write("rules.conf", "licence MIT\noutside studio\n");
    run(&repo).ok();

    // Invalid rules.conf is exit 2.
    repo.write("rules.conf", "colour blue\n");
    run(&repo).wrong();
    repo.write_bytes("rules.conf", b"# \xff\n");
    run(&repo).wrong();

    // `outside` entry that is a plain file or symlink is exit 2.
    repo.write("rules.conf", "outside studio\n");
    repo.write("studio", "not a folder\n");
    run(&repo).wrong();
    repo.remove("studio");
    repo.link("docs", "studio");
    run(&repo).wrong();
    repo.remove("studio");

    // --docs and --covers inside `outside` are skipped (even with bad marks or broken Rust).
    repo.write("studio/bad.md", "<!-- promise: bad | -->\n");
    repo.write("studio/broken.rs", "fn open( {\n");
    run_with(
        &repo,
        &["docs/promises.md", "studio", "studio/bad.md"],
        &["tests", "studio"],
    )
    .ok();

    // Paths containing `/..` are not skipped as `outside`.
    run_with(&repo, &["studio/../docs/promises.md"], &["tests"]).wrong();
    run_with(&repo, &["docs/promises.md"], &["studio/../tests"]).wrong();

    // Folders::of is case-sensitive: `Studio` is not skipped by `outside studio`.
    run_with(&repo, &["docs/promises.md", "Studio"], &["tests"]).wrong();

    // A promise covered only inside `outside` counts as uncovered.
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("studio/tests/a.rs", &cover(&["p1"], "p"))],
        &[("tests/a.rs", &["p"])],
    );
    repo.write("rules.conf", "outside studio\n");
    has_exact(
        &run_with(&repo, &["docs/promises.md"], &["studio/tests"]),
        1,
        &["p1: finished, but no passing test covers it"],
    );
}

#[test]
fn wrong_cli_arguments_and_unknown_command_message_are_exit_2() {
    let repo = repo_with(
        "<!-- promise: p1 | 1.1 -->\n",
        "1.1\n",
        &[("tests/a.rs", &cover(&["p1"], "p"))],
        &[("tests/a.rs", &["p"])],
    );

    // Different option ordering works.
    let pieces = ["--pieces", "docs/building.md"];
    let docs = ["--docs", "docs/promises.md"];
    let finished = ["--finished", "finished.txt"];
    let covers = ["--covers", "tests"];
    let ran = ["--ran", "ran.txt"];
    repo.run(&[&["promises"][..], &ran, &covers, &finished, &docs, &pieces].concat())
        .ok();

    let calls: [&[&[&str]]; 14] = [
        &[],
        &[&docs, &finished, &covers, &ran],
        &[&pieces, &finished, &covers, &ran],
        &[&pieces, &docs, &covers, &ran],
        &[&pieces, &docs, &finished, &ran],
        &[&pieces, &docs, &finished, &covers],
        &[&pieces, &pieces, &docs, &finished, &covers, &ran],
        &[&pieces, &docs, &finished, &finished, &covers, &ran],
        &[&pieces, &docs, &finished, &covers, &ran, &ran],
        &[&pieces, &["--docs"], &finished, &covers, &ran],
        &[&pieces, &docs, &finished, &["--covers"], &ran],
        &[&pieces, &docs, &finished, &covers, &ran, &["--fast"]],
        &[&["extra"], &pieces, &docs, &finished, &covers, &ran],
        &[&["--pieces"], &docs, &finished, &covers, &ran],
    ];
    for call in calls {
        repo.run(&[&["promises"][..], &call.concat()].concat())
            .wrong();
    }

    // Unknown command lists `promises`.
    let unknown = repo.run(&["nonsense"]);
    unknown.wrong();
    assert_eq!(
        unknown.text,
        "rules: `nonsense` isn't layers, dependencies, change, tests, cases or promises\n"
    );
}
