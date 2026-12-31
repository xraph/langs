//! `rules tests`: what cargo printed has to be complete, and everything in it has to have passed.
//!
//! The output here is written by hand, as cargo 1.101 prints it. `real_runs.rs` uses real ones.

mod common;

use common::{Ran, Repo, TESTS, manifest, mentions, output, program};

const LIB: &str = "#[cfg(test)]\nmod tests;\n";
const ADDS: &str = "#[test]\nfn adds() {}\n";

/// A crate with the test `adds` in `src/tests.rs` and in `tests/x.rs`.
const FILES: [(&str, &str); 3] = [
    ("src/lib.rs", LIB),
    ("src/tests.rs", ADDS),
    ("tests/x.rs", ADDS),
];
const UNIT: (&str, &[&str]) = ("unittests src/lib.rs", &["tests::adds"]);
const WHOLE: (&str, &[&str]) = ("tests/x.rs", &["adds"]);
const EXAMPLES: (&str, &[&str]) = ("Doc-tests small", &["src/lib.rs - (line 1)"]);

/// The crate above, with this output.
fn printed(text: &str) -> Ran {
    let repo = Repo::ran(&FILES, &[]);
    repo.write("ran.txt", text);
    repo.tests(&[])
}

/// Code 1, and a line that names this program.
#[track_caller]
fn broken_in(ran: &Ran, program: &str) {
    if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, program)) {
        ran.fail(&format!("{program} should be reported, with code 1"));
    }
}

#[test]
fn a_complete_run_is_fine() {
    printed(&output(&[UNIT, WHOLE, EXAMPLES])).ok();
    printed(&output(&[UNIT, WHOLE])).ok();
    let none = ("unittests src/main.rs", &[][..]);
    printed(&output(&[UNIT, none, WHOLE, ("Doc-tests small", &[])])).ok();
    // Other files named by a program are no reason to complain. A macro can have made this one.
    printed(&output(&[UNIT, WHOLE, ("tests/y.rs", &["made"])])).ok();
}

/// The whole output of a real run, with the paths made shorter.
#[test]
fn a_real_output_is_fine() {
    let text = "   Compiling a v0.1.0 (/work/run/a)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.38s
     Running unittests src/lib.rs (/work/t/debug/deps/a-767b110bbaf27152)

running 3 tests
test tests::i ... ignored, slow
test tests::adds ... ok
test tests::p - should panic ... ok

test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests/x.rs (/work/t/debug/deps/x-768022fd4ead8f81)

running 2 tests
test common::works ... ok
test x ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests a

running 1 test
test src/lib.rs - (line 1) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

all doctests ran in 0.48s; merged doctests compilation took 0.42s
";
    let files = [
        ("src/lib.rs", LIB),
        (
            "src/tests.rs",
            "#[test] fn adds() {}\n#[test] #[should_panic] fn p() { panic!() }\n#[test] #[ignore=\"slow\"] fn i() {}\n",
        ),
        ("tests/x.rs", "mod common;\n#[test] fn x() {}\n"),
        ("tests/common/mod.rs", "#[test] fn works() {}\n"),
    ];
    let repo = Repo::ran(&files, &[]);
    repo.write("ran.txt", text);
    repo.tests(&[]).broken(&["src/tests.rs::i"]);
    repo.write("rules.conf", &format!("{TESTS}ignored src/tests.rs::i\n"));
    repo.tests(&[]).ok();
    // The same with a test that ended the second program.
    let end = text.find("test common::works").unwrap();
    let next = text.find("   Doc-tests").unwrap();
    repo.write("ran.txt", &format!("{}{}", &text[..end], &text[next..]));
    broken_in(&repo.tests(&[]), "tests/x.rs");
}

/// A test that calls `exit(0)` ends its program, and cargo says that all is well.
#[test]
fn a_program_that_ended_early_is_reported() {
    let start = "\nrunning 1 test\n";
    let half = "\nrunning 2 tests\ntest adds ... ok\n";
    let no_result = "\nrunning 1 test\ntest adds ... ok\n\n";
    let before = output(&[UNIT]);
    let running = "     Running tests/x.rs (target/debug/deps/x-0123456789abcdef)\n";
    let after = "   Doc-tests small\n".to_string() + &program(EXAMPLES.1);
    for printed_by_it in ["", "\n", start, half, no_result, "something of its own\n"] {
        for next in ["", &after] {
            println!("{printed_by_it:?}, and then {next:?}");
            let text = format!("{before}{running}{printed_by_it}{next}");
            broken_in(&printed(&text), "tests/x.rs");
        }
    }
    // The first program can end early too, and so can the examples.
    let running = "     Running unittests src/lib.rs (target/debug/deps/small-0123456789abcdef)\n";
    let rest = output(&[WHOLE]);
    broken_in(&printed(&format!("{running}{start}{rest}")), "src/lib.rs");
    let text = format!("{}   Doc-tests small\n{start}", output(&[UNIT, WHOLE]));
    let ran = printed(&text);
    if ran.code != 1 {
        ran.fail("the examples ended early, so this should give 1");
    }
}

/// The missing part isn't only a missing line of one test: nothing of that program is known.
#[test]
fn a_program_without_a_test_in_the_files_has_to_end_too() {
    let text = output(&[UNIT, WHOLE, ("tests/y.rs", &["made"])]);
    printed(&text).ok();
    let at = text.rfind("test result").unwrap();
    broken_in(&printed(&text[..at]), "tests/y.rs");
}

#[test]
fn a_failed_test_is_reported() {
    let text = output(&[UNIT, ("tests/x.rs", &["adds ... FAILED"])]);
    let details = "failures:\n\n---- adds stdout ----\n\nthread 'adds' (1) panicked at tests/x.rs:2:14:\nno\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\nfailures:\n    adds\n\ntest result: FAILED";
    let text = text.replace("test result: FAILED", details)
        + "error: test failed, to rerun pass `--test x`\n";
    broken_in(&printed(&text), "tests/x.rs");
    // One that no file knows, and an example.
    let text = output(&[UNIT, WHOLE, ("tests/y.rs", &["made ... FAILED"])]);
    broken_in(&printed(&text), "tests/y.rs");
    let ran = printed(&output(&[
        UNIT,
        WHOLE,
        ("Doc-tests small", &["src/lib.rs - (line 1) ... FAILED"]),
    ]));
    if ran.code != 1 {
        ran.fail("an example failed, so this should give 1");
    }
}

/// Each of these could hide something, whatever the reason for it is.
#[test]
fn numbers_that_do_not_add_up_are_reported() {
    let good = output(&[
        UNIT,
        ("tests/x.rs", &["adds", "slow ... ignored"]),
        EXAMPLES,
    ]);
    let (before, x) = good.split_at(good.find("     Running tests/x.rs").unwrap());
    let files = [
        FILES[0],
        FILES[1],
        (
            "tests/x.rs",
            "#[test]\nfn adds() {}\n#[test]\n#[ignore]\nfn slow() {}\n",
        ),
    ];
    let repo = Repo::ran(&files, &[]);
    repo.write("rules.conf", &format!("{TESTS}ignored tests/x.rs::slow\n"));
    let run = |text: &str| {
        repo.write("ran.txt", text);
        repo.tests(&[])
    };
    run(&good).ok();
    for (old, new) in [
        // Another number of results.
        ("running 2 tests", "running 3 tests"),
        ("running 2 tests", "running 1 test"),
        ("running 2 tests", "running 0 tests"),
        (
            "test slow ... ignored\n",
            "test slow ... ignored\ntest more ... ok\n",
        ),
        (
            "test slow ... ignored\n",
            "test slow ... ignored\ntest adds ... ok\n",
        ),
        // Another sum.
        ("1 passed", "2 passed"),
        ("1 passed", "0 passed"),
        ("1 ignored", "0 ignored"),
        (
            "1 passed; 0 failed; 1 ignored",
            "2 passed; 0 failed; 0 ignored",
        ),
        ("0 failed", "1 failed"),
        ("0 measured", "1 measured"),
        // Something was left out, or it isn't ok.
        ("0 filtered out", "1 filtered out"),
        ("0 filtered out", "10 filtered out"),
        ("test result: ok.", "test result: FAILED."),
    ] {
        println!("{old:?} becomes {new:?}");
        assert!(x.contains(old));
        broken_in(
            &run(&format!("{before}{}", x.replacen(old, new, 1))),
            "tests/x.rs",
        );
    }
}

/// The end counts once. After the first one, a second could hide what it says.
#[test]
fn a_program_with_two_ends_is_reported() {
    let good = output(&[UNIT, WHOLE]);
    let (before, x) = good.split_at(good.find("     Running tests/x.rs").unwrap());
    let end = x
        .lines()
        .find(|line| line.starts_with("test result: "))
        .unwrap();
    let failed = end.replace("ok. 1 passed; 0 failed", "FAILED. 0 passed; 1 failed");
    for ends in [
        [end, end],
        [end, &failed],
        [&failed, end],
        [end, "test result: ok."],
        [end, "test result: "],
    ] {
        println!("{ends:?}");
        let x = x.replace(end, &ends.join("\n"));
        broken_in(&printed(&format!("{before}{x}")), "tests/x.rs");
        // The same with other lines between them.
        let x = x.replace("\ntest result: ", "\nsome words\n\ntest result: ");
        broken_in(&printed(&format!("{before}{x}")), "tests/x.rs");
    }
}

/// A test failed, whatever the last line says about it.
#[test]
fn a_failed_test_under_an_end_that_says_all_is_well_is_reported() {
    let files = [
        FILES[0],
        FILES[1],
        ("tests/x.rs", "#[test]\nfn adds() {}\n#[test]\nfn b() {}\n"),
    ];
    let good = output(&[UNIT, ("tests/x.rs", &["adds", "b"]), EXAMPLES]);
    let failed = good.replace("test b ... ok\n", "test b ... FAILED\n");
    let repo = Repo::ran(&files, &[]);
    repo.write("ran.txt", &good);
    repo.tests(&[]).ok();
    for text in [
        failed.clone(),
        // It's only one of the results, and the number of the others is right.
        failed.replace("test b ... FAILED\n", "test b ... FAILED\ntest c ... ok\n"),
        failed.replace("test b ... FAILED\n", "test b ... ok\ntest b ... FAILED\n"),
        failed.replace("2 passed; 0 failed", "1 passed; 0 failed"),
    ] {
        repo.write("ran.txt", &text);
        broken_in(&repo.tests(&[]), "tests/x.rs");
    }
    // The same for an example.
    let example = "src/lib.rs - (line 1) ... ";
    repo.write(
        "ran.txt",
        &good.replace(&format!("{example}ok"), &format!("{example}FAILED")),
    );
    let ran = repo.tests(&[]);
    if ran.code != 1 {
        ran.fail("an example failed, so this should give 1");
    }
}

/// Only what a test prints with `print!` is kept from the screen. A program it starts, or another
/// way to print, puts lines between the results.
#[test]
fn lines_that_a_test_printed_itself_are_no_results() {
    let good = output(&[UNIT, ("tests/x.rs", &["adds", "b"]), EXAMPLES]);
    let files = [
        FILES[0],
        FILES[1],
        ("tests/x.rs", "#[test]\nfn adds() {}\n#[test]\nfn b() {}\n"),
    ];
    let repo = Repo::ran(&files, &[]);
    for line in [
        "hello",
        "",
        "   Compiling other v0.1.0",
        "warning: unused variable: `a`",
        "test",
        "testing b ... ok",
        "tests b ... ok",
        "result: ok. 5 passed",
        // Cargo begins a part with a number of tests, and these are something else.
        "running",
        "running ",
        "running fast",
        "running all tests",
        "running 2 checks",
        "running -1 tests",
        "running 2 tests now",
        // The runner itself says this about a test that takes long.
        "test adds has been running for over 60 seconds",
    ] {
        println!("{line:?}");
        repo.write(
            "ran.txt",
            &good.replace(
                "test b ... ok\n",
                &format!("{line}\ntest b ... ok\n{line}\n"),
            ),
        );
        repo.tests(&[]).ok();
    }
}

/// A test could print the line of another one. Then there are more results than tests.
#[test]
fn a_printed_line_does_not_stand_in_for_a_result() {
    let good = output(&[UNIT, ("tests/x.rs", &["b", "c"]), EXAMPLES]);
    let files = [
        FILES[0],
        FILES[1],
        ("tests/x.rs", "#[test]\nfn adds() {}\n#[test]\nfn b() {}\n"),
    ];
    let repo = Repo::ran(&files, &[]);
    repo.write(
        "ran.txt",
        &good.replace("test b ... ok\n", "test adds ... ok\ntest b ... ok\n"),
    );
    broken_in(&repo.tests(&[]), "tests/x.rs");
}

/// A test can start another program with tests. What that one prints says nothing about this one.
#[test]
fn a_program_with_two_parts_is_reported() {
    for parts in [
        program(&["adds"]) + &program(&["more"]),
        program(&["other"]) + &program(&["adds"]),
        // Only the inner one came to its end.
        "\nrunning 2 tests\n".to_string() + &program(&["adds"]),
    ] {
        println!("{parts}");
        let running = "     Running tests/x.rs (target/debug/deps/x-0123456789abcdef)\n";
        broken_in(
            &printed(&format!("{}{running}{parts}", output(&[UNIT]))),
            "tests/x.rs",
        );
    }
}

/// Cargo puts most examples into one program and those that mustn't compile into another. Both
/// come after one `Doc-tests` line.
#[test]
fn examples_can_come_in_two_parts() {
    let more = program(&["src/lib.rs - (line 4) - compile fail"]);
    let text = output(&[UNIT, WHOLE, EXAMPLES]) + &more;
    printed(&text).ok();
    printed(&format!(
        "{text}all doctests ran in 0.42s; merged doctests compilation took 0.27s\n"
    ))
    .ok();
    // The second part has to be complete as well.
    let ran = printed(text.trim_end().rsplit_once("\n\n").unwrap().0);
    if ran.code != 1 {
        ran.fail("the second part has no result, so this should give 1");
    }
    let failed = program(&["src/lib.rs - (line 4) - compile fail ... FAILED"]);
    let ran = printed(&(output(&[UNIT, WHOLE, EXAMPLES]) + &failed));
    if ran.code != 1 {
        ran.fail("an example failed, so this should give 1");
    }
}

/// An example isn't a function with `#[test]`, so it's no test, whatever it's called.
#[test]
fn an_example_is_no_test() {
    let examples = [
        "src/lib.rs - adds (line 3)",
        "src/lib.rs - tests::adds (line 3)",
        "src/lib.rs - (line 9) - compile",
        "src/lib.rs - (line 12) - should panic",
        "src/lib.rs - (line 15) ... ignored",
    ];
    printed(&output(&[UNIT, WHOLE, ("Doc-tests small", &examples)])).ok();
    printed(&output(&[UNIT, ("Doc-tests small", &examples)])).broken(&["tests/x.rs::adds"]);
    printed(&output(&[UNIT, ("Doc-tests small", &["adds"])])).broken(&["tests/x.rs::adds"]);
}

/// Nobody can say what ran.
#[test]
fn an_output_that_is_not_from_cargo_is_an_error() {
    let good = output(&[UNIT, WHOLE]);
    for text in [
        "",
        "\n\n",
        "hello\n",
        // The list of tests, which says what there is and not what ran.
        "tests::adds: test\nadds: test\n\n2 tests, 0 benchmarks\n",
        // Results of nobody knows which program, as with `cargo test --quiet` or only one stream.
        &program(&["tests::adds", "adds"]),
        // The other stream alone, and a cargo that didn't come to the tests.
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.38s\n",
        "   Compiling small v0.1.0 (/work/small)\nerror: could not compile `small` (lib test) due to 1 previous error\n",
    ] {
        println!("{text:?}");
        printed(text).wrong();
    }
    printed(&good).ok();
}

/// Some crates have nothing else, and each example really ran.
#[test]
fn an_output_with_only_examples_is_fine() {
    let text = output(&[("unittests src/lib.rs", &[]), EXAMPLES]);
    let repo = Repo::ran(&[("src/lib.rs", "")], &[]);
    repo.write("ran.txt", &text);
    repo.tests(&[]).ok();
    // They don't stand in for a test that's in the files.
    printed(&text).broken(&["src/tests.rs::adds", "tests/x.rs::adds"]);
}

#[test]
fn an_output_without_any_test_is_an_error() {
    let text = output(&[("unittests src/lib.rs", &[]), ("tests/x.rs", &[])]);
    printed(&text).wrong();
    // Even if there's none in the files.
    let repo = Repo::ran(&[("src/lib.rs", "")], &[]);
    repo.write("ran.txt", &text);
    repo.tests(&[]).wrong();
    repo.write("ran.txt", &output(&[("Doc-tests small", &[])]));
    repo.tests(&[]).wrong();
}

/// Some editors put a mark at the start of a file. It's no text.
#[test]
fn the_mark_at_the_start_of_the_output_is_no_text() {
    let good = output(&[UNIT, WHOLE]);
    printed(&format!("\u{feff}{good}")).ok();
    let from_running = &good[good.find("     Running").unwrap()..];
    printed(from_running).ok();
    printed(&format!("\u{feff}{from_running}")).ok();
}

// How it's called.

#[test]
fn something_that_can_not_be_read_is_an_error() {
    let repo = Repo::ran(&FILES, &[UNIT, WHOLE]);
    repo.tests(&[]).ok();
    repo.run(&["tests", "--ran", "no-such-file.txt"]).wrong();
    repo.run(&["tests", "--ran", "src"]).wrong();
    let good = output(&[UNIT, WHOLE]);
    repo.write_bytes("ran.txt", &[good.as_bytes(), b"\xff\n"].concat());
    repo.tests(&[]).wrong();

    // Only git knows what's ignored.
    let no_git = Repo::new();
    no_git.write("rules.conf", TESTS);
    no_git.write("Cargo.toml", &manifest("small"));
    for (path, text) in FILES {
        no_git.write(path, text);
    }
    no_git.write("ran.txt", &good);
    no_git.tests(&[]).wrong();
}

/// Without them nobody knows which files hold tests.
#[test]
fn missing_or_bad_settings_are_an_error() {
    let repo = Repo::ran(&FILES, &[UNIT, WHOLE]);
    repo.write("rules.conf", &format!("{TESTS}colour blue\n"));
    repo.tests(&[]).wrong();
    repo.remove("rules.conf");
    repo.tests(&[]).wrong();
}

#[test]
fn a_wrong_command_line_is_an_error() {
    let repo = Repo::ran(&FILES, &[UNIT, WHOLE]);
    let calls: [&[&str]; 9] = [
        &["tests"],
        &["tests", "--ran"],
        &["tests", "ran.txt"],
        &["tests", "--ran", "ran.txt", "--ran", "ran.txt"],
        &["tests", "--ran", "ran.txt", "extra"],
        &["tests", "--ran", "ran.txt", "--fast"],
        &["tests", "--ran", "ran.txt", "--approve"],
        &[
            "tests",
            "--ran",
            "ran.txt",
            "--approve",
            "src/tests.rs::adds",
        ],
        &[
            "tests",
            "--ran",
            "ran.txt",
            "--ignored",
            "src/tests.rs::adds",
        ],
    ];
    for call in calls {
        repo.run(call).wrong();
    }
}
