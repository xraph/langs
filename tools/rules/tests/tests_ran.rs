//! `rules tests`: every test in the files ran, at its own place, and wasn't ignored.

mod common;

use common::{Ran, Repo, TESTS, manifest, mentions, output};

const LIB: &str = "#[cfg(test)]\nmod tests;\n";
const ADDS: &str = "#[test]\nfn adds() {}\n";

/// Only this file with the test `adds`, and a run of these programs.
fn one(path: &str, programs: &[(&str, &[&str])]) -> Ran {
    Repo::ran(&[(path, ADDS)], programs).tests(&[])
}

/// `path` holds `adds`. It has to run as `name` in `program`, and nothing else will do.
#[track_caller]
fn runs_as(path: &str, program: &str, name: &str) {
    println!("{path} runs as {name} in {program}");
    let repo = Repo::ran(&[(path, ADDS)], &[]);
    if let Some(first) = program.strip_prefix("unittests ") {
        repo.lead_to(first, path);
    }
    let run = |program: &str, name: &str| {
        repo.write("ran.txt", &output(&[(program, &[name])]));
        repo.tests(&[])
    };
    run(program, name).ok();
    let missing = format!("{path}::adds");
    let other = if program.starts_with("unittests") {
        "tests/other.rs"
    } else {
        "unittests src/lib.rs"
    };
    run(other, name).broken(&[&missing]);
    let longer = format!("more::{name}");
    let shorter = name.split_once("::").map_or("add", |(_, rest)| rest);
    for near in [&longer, shorter, "adds_more", "Adds", "other"] {
        run(program, near).broken(&[&missing]);
    }
}

// Places.

#[test]
fn a_file_of_tests_in_src_runs_with_its_module() {
    for program in ["unittests src/lib.rs", "unittests src/main.rs"] {
        runs_as("src/tests.rs", program, "tests::adds");
        runs_as("src/tests/mod.rs", program, "tests::adds");
        runs_as("src/a/tests.rs", program, "a::tests::adds");
        runs_as("src/a/tests/mod.rs", program, "a::tests::adds");
        runs_as("src/a/tests/deep.rs", program, "a::tests::deep::adds");
        runs_as("src/a/b/tests/c/mod.rs", program, "a::b::tests::c::adds");
    }
}

#[test]
fn a_file_next_to_src_is_a_program_of_its_own() {
    runs_as("tests/x.rs", "tests/x.rs", "adds");
    runs_as("tests/my-test_2.rs", "tests/my-test_2.rs", "adds");
    runs_as("tests/tests.rs", "tests/tests.rs", "adds");
    // It isn't in another program.
    one("tests/x.rs", &[("tests/y.rs", &["adds"])]).broken(&["tests/x.rs::adds"]);
    one("tests/x.rs", &[("tests/y.rs", &["x::adds"])]).broken(&["tests/x.rs::adds"]);
}

#[test]
fn a_folder_with_a_main_file_is_a_program_too() {
    runs_as("tests/big/main.rs", "tests/big/main.rs", "adds");
    let files = [
        ("tests/big/main.rs", "mod more;\n"),
        ("tests/big/more.rs", ADDS),
    ];
    let run = |program: &str, name: &str| Repo::ran(&files, &[(program, &[name])]).tests(&[]);
    run("tests/big/main.rs", "more::adds").ok();
    run("tests/big/main.rs", "adds").broken(&["tests/big/more.rs::adds"]);
    run("tests/more.rs", "adds").broken(&["tests/big/more.rs::adds"]);
    run("unittests src/lib.rs", "more::adds").broken(&["tests/big/more.rs::adds"]);
}

/// Programs under `tests` share files, and one that uses it is enough.
#[test]
fn a_shared_file_runs_in_some_program_under_tests() {
    for program in ["tests/x.rs", "tests/y.rs", "tests/big/main.rs"] {
        runs_as("tests/common/mod.rs", program, "common::adds");
        runs_as("tests/common/deep.rs", program, "common::deep::adds");
    }
    let twice: [(&str, &[&str]); 2] = [
        ("tests/x.rs", &["common::adds"]),
        ("tests/y.rs", &["common::adds"]),
    ];
    one("tests/common/mod.rs", &twice).ok();
}

#[test]
fn a_program_among_several_in_src_has_its_own_modules() {
    runs_as(
        "src/bin/tool/tests.rs",
        "unittests src/bin/tool/main.rs",
        "tests::adds",
    );
}

/// `x.rs` and `x/` belong together, and a file in the folder is a module of `x`.
#[test]
fn a_module_can_have_a_file_beside_its_folder() {
    let deep = "mod deep;\n#[test]\nfn adds() {}\n";
    let files = [
        ("src/lib.rs", "mod x;\n"),
        ("src/x.rs", LIB),
        ("src/x/tests.rs", deep),
        ("src/x/tests/deep.rs", ADDS),
    ];
    let both = ["x::tests::adds", "x::tests::deep::adds"];
    let run = |names: &[&str]| Repo::ran(&files, &[("unittests src/lib.rs", names)]).tests(&[]);
    run(&both).ok();
    run(&both[..1]).broken(&["src/x/tests/deep.rs::adds"]);
    run(&both[1..]).broken(&["src/x/tests.rs::adds"]);
}

#[test]
fn a_test_in_a_module_inside_the_file_runs_with_that_module() {
    let text = "mod small {\n    #[test]\n    fn adds() {}\n}\nmod large {\n    pub(crate) mod r#in {\n        #[test]\n        fn adds() {}\n    }\n    fn helper() {}\n}\n#[test]\nfn plain() {}\n";
    for (path, program, before) in [
        ("tests/x.rs", "tests/x.rs", ""),
        ("src/a/tests.rs", "unittests src/lib.rs", "a::tests::"),
    ] {
        let run = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| format!("{before}{name}")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let repo = Repo::ran(&[(path, text)], &[(program, &names)]);
            if path.starts_with("src/") {
                repo.lead_to("src/lib.rs", path);
            }
            repo.tests(&[])
        };
        run(&["small::adds", "large::r#in::adds", "plain"]).ok();
        for wrong in [
            &["small::adds", "plain"][..],
            &["large::r#in::adds", "plain"],
            &["small::adds", "large::adds", "plain"],
            &["small::adds", "small::adds", "plain"],
        ] {
            println!("{wrong:?}");
            let lost: Vec<String> = ["small::adds", "large::r#in::adds"]
                .iter()
                .filter(|name| !wrong.contains(name))
                .map(|name| format!("{path}::{}", name.replace("r#", "")))
                .collect();
            let ran = run(wrong);
            let text = ran.text.replace("r#", "");
            if ran.code != 1 || ran.lines().len() != 1 || !mentions(&text, &lost[0]) {
                ran.fail(&format!("only {} should be reported, with code 1", lost[0]));
            }
        }
        run(&["small::adds", "large::r#in::adds"]).broken(&[&format!("{path}::plain")]);
    }
}

/// The compiler leaves such a test out and gives only a warning.
#[test]
fn a_test_inside_a_function_never_runs() {
    let text = "#[test]\nfn adds() {\n    #[test]\n    fn nested() {}\n}\n";
    let ran = Repo::ran(&[("tests/x.rs", text)], &[("tests/x.rs", &["adds"])]).tests(&[]);
    if ran.code != 1 || ran.lines().len() != 1 || !ran.text.contains("nested") {
        ran.fail("the test in the function should be reported, with code 1");
    }
}

/// Cargo writes `r#type` for the module, and its file is only called `type`.
#[test]
fn a_name_with_a_mark_in_front_is_found() {
    let text = "#[test]\nfn r#match() {}\n";
    let run = |name: &str| {
        let programs: [(&str, &[&str]); 1] = [("unittests src/lib.rs", &[name])];
        let repo = Repo::ran(&[("src/type/tests.rs", text)], &programs);
        repo.lead_to("src/lib.rs", "src/type/tests.rs");
        repo.tests(&[])
    };
    run("r#type::tests::r#match").ok();
    let ran = run("r#type::tests::matches");
    if ran.code != 1 || !ran.text.contains("src/type/tests.rs::") || !ran.text.contains("match") {
        ran.fail("the test didn't run, so it should be reported, with code 1");
    }
}

/// Somebody forgot the `mod` line, or put the file where no crate is.
#[test]
fn a_file_that_nothing_compiles_is_reported() {
    let files = [
        ("src/lib.rs", ""),
        ("src/a/tests.rs", ADDS),
        ("tests/x.rs", ADDS),
        ("docs/tests/y.rs", ADDS),
    ];
    Repo::ran(&files, &[("tests/x.rs", &["adds"])])
        .tests(&[])
        // The first one is there twice: no module leads to it, and its test didn't run.
        .broken(&[
            "src/a/tests.rs",
            "src/a/tests.rs::adds",
            "docs/tests/y.rs::adds",
        ]);
}

/// A test of a crate whose folder has spaces and accents in its name.
#[test]
fn a_name_with_spaces_and_accents_is_reported_as_it_is() {
    let path = "der schöne ordner/tests/x.rs";
    let files = [
        ("der schöne ordner/Cargo.toml", manifest("other")),
        (
            path,
            "#[test]\nfn zählt() {}\n#[test]\n#[ignore]\nfn später() {}\n".to_string(),
        ),
    ];
    let files = files.each_ref().map(|(path, text)| (*path, text.as_str()));
    let later = format!("{path}::später");
    let run = |results: &[&str]| Repo::ran(&files, &[("tests/x.rs", results)]);
    run(&["zählt", "später ... ignored"])
        .tests(&[])
        .broken(&[&later]);
    run(&["später"])
        .tests(&[])
        .broken(&[&format!("{path}::zählt")]);
}

// Several crates.

/// A workspace in which the crates `one` and `two` have the same files, with this run.
fn two_crates(programs: &[(&str, &[&str])]) -> Ran {
    let repo = Repo::ran(&[], programs);
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"one\", \"two\"]\n",
    );
    for name in ["one", "two"] {
        repo.write(&format!("{name}/Cargo.toml"), &manifest(name));
        repo.write(&format!("{name}/src/lib.rs"), LIB);
        repo.write(&format!("{name}/src/tests.rs"), ADDS);
        repo.write(&format!("{name}/tests/x.rs"), ADDS);
    }
    repo.tests(&[])
}

/// Cargo doesn't say which crate a program is from, so either file may be named, or both.
#[test]
fn the_same_test_in_two_crates_has_to_run_twice() {
    let unit: (&str, &[&str]) = ("unittests src/lib.rs", &["tests::adds"]);
    let whole: (&str, &[&str]) = ("tests/x.rs", &["adds"]);
    two_crates(&[unit, whole, unit, whole]).ok();
    for (programs, file) in [
        (&[unit, whole, whole][..], "src/tests.rs"),
        (&[unit, whole, unit], "tests/x.rs"),
        (&[unit, whole, unit, ("tests/x.rs", &[])], "tests/x.rs"),
        (&[whole, whole], "src/tests.rs"),
    ] {
        let ran = two_crates(programs);
        let named = |line: &&str| {
            ["one", "two"]
                .iter()
                .any(|name| mentions(line, &format!("{name}/{file}::adds")))
        };
        if ran.code != 1 || ran.lines().is_empty() || !ran.lines().iter().all(named) {
            ran.fail(&format!(
                "one {file} didn't run, so it should be reported, with code 1"
            ));
        }
    }
}

#[test]
fn a_test_that_is_ignored_in_one_of_two_crates_is_reported() {
    for (first, second) in [("adds", "adds ... ignored"), ("adds ... ignored", "adds")] {
        println!("{first}, and then {second}");
        let ran = two_crates(&[
            ("unittests src/lib.rs", &["tests::adds"]),
            ("tests/x.rs", &[first]),
            ("unittests src/lib.rs", &["tests::adds"]),
            ("tests/x.rs", &[second]),
        ]);
        let named = |line: &&str| {
            mentions(line, "one/tests/x.rs::adds") || mentions(line, "two/tests/x.rs::adds")
        };
        if ran.code != 1 || !ran.lines().iter().all(named) {
            ran.fail("one of the two was ignored, so it should be reported, with code 1");
        }
    }
}

/// Cargo doesn't say which of the two was ignored, and one line in the settings allows one.
#[test]
fn a_line_for_an_ignored_test_in_one_of_two_crates_is_for_that_many() {
    const OFF: &str = "slow ... ignored";
    let text = "#[test]\n#[ignore]\nfn slow() {}\n";
    let run = |results: [&str; 2], lines: &str| {
        let programs = [("tests/x.rs", &results[..1]), ("tests/x.rs", &results[1..])];
        let repo = Repo::ran(&[], &programs);
        repo.write(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"one\", \"two\"]\n",
        );
        for name in ["one", "two"] {
            repo.write(&format!("{name}/Cargo.toml"), &manifest(name));
            repo.write(&format!("{name}/tests/x.rs"), text);
        }
        repo.write("rules.conf", &format!("{TESTS}{lines}"));
        repo.tests(&[])
    };
    let [one, two] = ["one", "two"].map(|name| format!("{name}/tests/x.rs::slow"));
    let [line, other] = [&one, &two].map(|name| format!("ignored {name}\n"));
    let both = format!("{line}{other}");
    for (one_line, without) in [(&line, &two), (&other, &one)] {
        run([OFF, "slow"], one_line).ok();
        run(["slow", OFF], one_line).ok();
        // The other one was ignored too, and it has no line.
        run([OFF, OFF], one_line).broken(&[without]);
    }
    run([OFF, OFF], &both).ok();
    // Neither was ignored, so nothing needs the line.
    run(["slow", "slow"], &line).broken(&[&one]);
    for results in [[OFF, "slow"], ["slow", OFF]] {
        // Here one of the two lines isn't needed.
        let ran = run(results, &both);
        if ran.code != 1
            || !ran
                .lines()
                .iter()
                .any(|line| line.contains("tests/x.rs::slow"))
        {
            ran.fail("one of them ran, so its line should be reported, with code 1");
        }
    }
}

// Results.

/// A repository with this as `tests/x.rs`, this run of it, and a line `ignored` for each name.
fn ignoring(text: &str, results: &[&str], names: &[&str]) -> Repo {
    let lines: String = names
        .iter()
        .map(|name| format!("ignored {name}\n"))
        .collect();
    ignoring_line(text, results, &lines)
}

/// The same with these lines, of whatever kind.
fn ignoring_line(text: &str, results: &[&str], lines: &str) -> Repo {
    let repo = Repo::ran(&[("tests/x.rs", text)], &[("tests/x.rs", results)]);
    repo.write("rules.conf", &format!("{TESTS}{lines}"));
    repo
}

const SLOW: &str = "tests/x.rs::slow";

#[test]
fn a_test_that_should_panic_is_found() {
    let text = "#[test]\n#[should_panic]\nfn adds() { panic!() }\n#[test]\n#[should_panic(expected = \"b\")]\n#[ignore]\nfn slow() { panic!(\"b\") }\n";
    let both = ["slow ... ignored", "adds - should panic"];
    ignoring(text, &both, &[SLOW]).tests(&[]).ok();
    ignoring(text, &both, &[]).tests(&[]).broken(&[SLOW]);
    ignoring(text, &both[..1], &[SLOW])
        .tests(&[])
        .broken(&["tests/x.rs::adds"]);
}

/// What counts is what cargo says about it, however it was ignored.
#[test]
fn an_ignored_test_is_reported_unless_it_has_a_line() {
    for text in [
        "#[test]\n#[ignore]\nfn slow() {}\n",
        "#[ignore = \"takes } long\"]\n#[test]\nfn slow() {}\n",
        "#[test]\n#[r#ignore]\nfn slow() {}\n",
        "later! {\n    #[test]\n    fn slow() {}\n}\n",
        "proptest! {\n    #[ignore]\n    fn slow(a in 0..9u8) {}\n}\n",
    ] {
        println!("{text}");
        for result in [
            "slow ... ignored",
            "slow ... ignored, takes long",
            "slow ... ignored, not ... ok, or is it ... ok",
        ] {
            let results = ["fast", result];
            ignoring(text, &results, &[]).tests(&[]).broken(&[SLOW]);
            ignoring(text, &results, &[SLOW]).tests(&[]).ok();
        }
    }
}

/// The line is for this one test, and not for others with a name like it.
#[test]
fn a_line_for_an_ignored_test_is_an_exact_name() {
    let text = "#[test]\n#[ignore]\nfn slow() {}\n";
    for name in [
        "tests/x.rs::slo",
        "tests/y.rs::slow",
        "x.rs::slow",
        "slow",
        "tests/x.rs",
        "tests/**",
    ] {
        println!("{name}");
        let ran = ignoring(text, &["slow ... ignored"], &[name]).tests(&[]);
        ran.broken(&[SLOW, name]);
        assert_eq!(ran.lines().len(), 2, "{}", ran.text);
    }
}

/// It ran after all, or it's gone, so nothing needs the line any more.
#[test]
fn a_line_for_an_ignored_test_that_is_not_needed_is_reported() {
    let text = "#[test]\n#[ignore]\nfn slow() {}\n#[test]\nfn fast() {}\n";
    ignoring(text, &["slow", "fast"], &[]).tests(&[]).ok();
    ignoring(text, &["slow", "fast"], &[SLOW])
        .tests(&[])
        .broken(&[SLOW]);
    for name in [
        "tests/x.rs::fast",
        "tests/x.rs::gone",
        "old/tests/x.rs::slow",
    ] {
        println!("{name}");
        ignoring(text, &["slow ... ignored", "fast"], &[SLOW, name])
            .tests(&[])
            .broken(&[name]);
    }
}

/// The modules in the file are a part of the name, in what's printed and in the settings.
#[test]
fn an_ignored_test_in_a_module_of_its_file_is_named_with_it() {
    let text = "mod a {\n    mod b {\n        #[test]\n        #[ignore]\n        fn slow() {}\n    }\n}\n";
    let results = ["fast", "a::b::slow ... ignored"];
    let name = "tests/x.rs::a::b::slow";
    ignoring(text, &results, &[]).tests(&[]).broken(&[name]);
    ignoring(text, &results, &[name]).tests(&[]).ok();
    ignoring(text, &results, &[SLOW])
        .tests(&[])
        .broken(&[name, SLOW]);
}

#[test]
fn an_ignored_test_in_a_shared_file_needs_one_line() {
    let text = "#[test]\n#[ignore]\nfn slow() {}\n";
    let repo = Repo::ran(
        &[("tests/common/mod.rs", text)],
        &[
            ("tests/x.rs", &["adds", "common::slow ... ignored"]),
            ("tests/y.rs", &["common::slow ... ignored"]),
        ],
    );
    let name = "tests/common/mod.rs::slow";
    repo.tests(&[]).broken(&[name]);
    repo.write("rules.conf", &format!("{TESTS}ignored {name}\n"));
    repo.tests(&[]).ok();
}

/// It ran in one program and was ignored in the other, so the line is still needed.
#[test]
fn a_shared_file_can_be_ignored_in_only_one_of_its_programs() {
    let name = "tests/common/mod.rs::slow";
    let (on, off) = (["common::slow"], ["common::slow ... ignored"]);
    for [first, second] in [[&on, &off], [&off, &on]] {
        let repo = Repo::ran(
            &[(
                "tests/common/mod.rs",
                "later! {\n    #[test]\n    fn slow() {}\n}\n",
            )],
            &[("tests/x.rs", first), ("tests/y.rs", second)],
        );
        repo.tests(&[]).broken(&[name]);
        repo.write("rules.conf", &format!("{TESTS}ignored {name}\n"));
        repo.tests(&[]).ok();
    }
}

/// The settings have the name without `r#`, whatever cargo prints. There a `#` starts a comment, so
/// a name with one is cut off, and that may not pass without a sound.
#[test]
fn a_line_has_a_name_without_the_mark_in_front() {
    let text = "mod r#in {\n    #[test]\n    #[ignore]\n    fn r#match() {}\n}\n";
    let name = "tests/x.rs::in::match";
    let ignored = ["other", "r#in::r#match ... ignored"];
    let run = |results: &[&str], line: &str| ignoring_line(text, results, line).tests(&[]);
    run(&ignored, &format!("ignored {name}\n")).ok();
    run(&["other"], &format!("elsewhere {name}\n")).ok();
    for (marked, cut) in [
        ("tests/x.rs::r#in::r#match", "tests/x.rs::r"),
        ("tests/x.rs::in::r#match", "tests/x.rs::in::r"),
    ] {
        println!("{marked}");
        run(&ignored, &format!("ignored {marked}\n")).broken(&[name, cut]);
        run(&["other"], &format!("elsewhere {marked}\n")).broken(&[name, cut]);
    }
}

/// No file has the name of such a test. Its line is the path of the program, as cargo prints it
/// after `Running` but without the word `unittests`, then `::` and the name in the output:
///
/// ```text
/// ignored tests/x.rs::a::made
/// ignored src/lib.rs::a::tests::made
/// ```
#[test]
fn an_ignored_test_whose_name_a_macro_made_is_named_as_in_the_output() {
    let text = "macro_rules! make {\n    ($n:ident) => {\n        #[test]\n        #[ignore]\n        fn $n() {}\n    };\n}\nmod a {\n    make!(made);\n}\n";
    for (path, program, in_output, name) in [
        ("tests/x.rs", "tests/x.rs", "a::made", "tests/x.rs::a::made"),
        (
            "tests/big/main.rs",
            "tests/big/main.rs",
            "a::made",
            "tests/big/main.rs::a::made",
        ),
        (
            "src/b/tests.rs",
            "unittests src/lib.rs",
            "b::tests::a::made",
            "src/lib.rs::b::tests::a::made",
        ),
    ] {
        println!("{name}");
        let run = |result: &str, lines: &str| {
            let repo = Repo::ran(&[(path, text)], &[(program, &["other", result])]);
            if path.starts_with("src/") {
                repo.lead_to("src/lib.rs", path);
            }
            repo.write("rules.conf", &format!("{TESTS}{lines}"));
            repo.tests(&[])
        };
        let line = format!("ignored {name}\n");
        for ignored in ["ignored", "ignored, takes long"] {
            let result = format!("{in_output} ... {ignored}");
            run(&result, "").broken(&[name]);
            run(&result, &line).ok();
        }
        // It ran, or it isn't there any more.
        run(in_output, "").ok();
        run(in_output, &line).broken(&[name]);
        run("another", &line).broken(&[name]);
    }
}

/// An example that's ignored isn't a test, so it needs no line.
#[test]
fn an_ignored_example_needs_no_line() {
    let examples = ["src/lib.rs - (line 1)", "src/lib.rs - (line 5) ... ignored"];
    Repo::ran(
        &[("tests/x.rs", ADDS)],
        &[("tests/x.rs", &["adds"]), ("Doc-tests small", &examples)],
    )
    .tests(&[])
    .ok();
}

/// The line is for a test that's marked, where everybody can see it. It isn't a way to leave a
/// test out of the build.
#[test]
fn a_line_for_an_ignored_test_does_not_help_one_that_is_not_there() {
    for text in [
        "#[test]\nfn slow() {}\n",
        "#[test]\n#[ignore]\nfn slow() {}\n",
        "#[cfg(any())]\n#[test]\n#[ignore]\nfn slow() {}\n",
    ] {
        println!("{text}");
        let ran = ignoring(text, &["other"], &[SLOW]).tests(&[]);
        ran.broken(&[SLOW]);
        // The line itself isn't wrong. It names a test, and that one didn't run.
        assert_eq!(ran.lines().len(), 1, "{}", ran.text);
    }
}

// Tests for another system.

const POWER: &str = "#[cfg(target_os = \"none\")]\n#[test]\nfn cuts() {}\n#[test]\nfn stays() {}\n";

/// `tests/power.rs` with the tests `cuts` and `stays`, these lines more in the settings, and this
/// run of it.
fn power(lines: &str, results: &[&str]) -> Repo {
    let repo = Repo::ran(&[("tests/power.rs", POWER)], &[("tests/power.rs", results)]);
    repo.write("rules.conf", &format!("{TESTS}{lines}"));
    repo
}

const CUTS: &str = "elsewhere tests/power.rs::cuts\n";

#[test]
fn a_test_for_elsewhere_may_be_missing() {
    power("", &["stays"])
        .tests(&[])
        .broken(&["tests/power.rs::cuts"]);
    power(CUTS, &["stays"]).tests(&[]).ok();
    power(CUTS, &["cuts", "stays"]).tests(&[]).ok();
    // The line is only about that one.
    power(CUTS, &["cuts"])
        .tests(&[])
        .broken(&["tests/power.rs::stays"]);
}

#[test]
fn a_test_for_elsewhere_that_ran_has_to_pass() {
    let ran = power(CUTS, &["cuts ... FAILED", "stays"]).tests(&[]);
    if ran.code != 1 {
        ran.fail("it failed, so this should give 1");
    }
}

/// It's there, and somebody switched it off.
#[test]
fn a_test_for_elsewhere_that_was_ignored_is_reported() {
    let results = ["cuts ... ignored", "stays"];
    power(CUTS, &results)
        .tests(&[])
        .broken(&["tests/power.rs::cuts"]);
    // It can have both lines, and then it can be missing or ignored.
    let both = format!("{CUTS}ignored tests/power.rs::cuts\n");
    power(&both, &results).tests(&[]).ok();
    power(&both, &["stays"]).tests(&[]).ok();
    power(&both, &["cuts", "stays"])
        .tests(&[])
        .broken(&["tests/power.rs::cuts"]);
}

/// The modules in the file are a part of the name here too.
#[test]
fn a_test_for_elsewhere_in_a_module_of_its_file_is_named_with_it() {
    let text = "mod a {\n    #[test]\n    fn cuts() {}\n}\n#[test]\nfn stays() {}\n";
    let repo = Repo::ran(
        &[("tests/power.rs", text)],
        &[("tests/power.rs", &["stays"])],
    );
    repo.tests(&[]).broken(&["tests/power.rs::a::cuts"]);
    repo.write(
        "rules.conf",
        &format!("{TESTS}elsewhere tests/power.rs::a::cuts\n"),
    );
    repo.tests(&[]).ok();
    repo.write("rules.conf", &format!("{TESTS}{CUTS}"));
    repo.tests(&[])
        .broken(&["tests/power.rs::a::cuts", "tests/power.rs::cuts"]);
}

/// Cargo doesn't say in which of the two it ran, and one of them may be missing.
#[test]
fn a_line_for_elsewhere_is_only_about_its_own_crate() {
    for (own, other) in [("one", "two"), ("two", "one")] {
        let run = |programs: &[(&str, &[&str])]| {
            let repo = Repo::ran(&[], programs);
            for name in ["one", "two"] {
                repo.write(&format!("{name}/Cargo.toml"), &manifest(name));
                repo.write(&format!("{name}/tests/x.rs"), ADDS);
            }
            let line = format!("elsewhere {own}/tests/x.rs::adds\n");
            repo.write("rules.conf", &format!("{TESTS}{line}"));
            repo.tests(&[])
        };
        let ran: (&str, &[&str]) = ("tests/x.rs", &["adds"]);
        run(&[ran, ran]).ok();
        run(&[ran, ("tests/x.rs", &[])]).ok();
        // The other one is missing too, and it has no line.
        run(&[("tests/x.rs", &[]), ("tests/y.rs", &["more"])])
            .broken(&[&format!("{other}/tests/x.rs::adds")]);
    }
}

#[test]
fn a_line_for_elsewhere_that_names_no_test_is_reported() {
    for name in [
        "tests/power.rs::gone",
        "tests/power.rs::cut",
        "tests/gone.rs::cuts",
        "power.rs::cuts",
    ] {
        println!("{name}");
        power(&format!("{CUTS}elsewhere {name}\n"), &["stays"])
            .tests(&[])
            .broken(&[name]);
        power(&format!("elsewhere {name}\n"), &["stays"])
            .tests(&[])
            .broken(&[name, "tests/power.rs::cuts"]);
    }
}

// Which files.

#[test]
fn a_file_that_git_ignores_is_left_out() {
    let files = [
        (".gitignore", "/target/\n"),
        ("target/tests/made.rs", ADDS),
        ("tests/x.rs", ADDS),
    ];
    Repo::ran(&files, &[("tests/x.rs", &["adds"])])
        .tests(&[])
        .ok();
}

/// Git ignores only files it doesn't track, so a new line in `.gitignore` hides nothing.
#[test]
fn a_file_that_git_tracks_counts_even_if_it_is_listed_as_ignored() {
    let repo = Repo::ran(&[("tests/lost.rs", ADDS)], &[("tests/x.rs", &["other"])]);
    repo.commit();
    repo.write(".gitignore", "tests/lost.rs\n");
    repo.tests(&[]).broken(&["tests/lost.rs::adds"]);
}

#[test]
fn committed_staged_and_untracked_files_all_count() {
    let repo = Repo::ran(&[("tests/a.rs", ADDS)], &[("tests/x.rs", &["other"])]);
    repo.commit();
    repo.write("tests/b.rs", ADDS);
    repo.git(&["add", "tests/b.rs"]);
    repo.write("tests/new/folder/c.rs", ADDS);
    repo.tests(&[]).broken(&[
        "tests/a.rs::adds",
        "tests/b.rs::adds",
        "tests/new/folder/c.rs::adds",
    ]);
}

/// What counts is what's in the folder now, not what git remembers.
#[test]
fn a_removed_file_has_nothing_to_run() {
    let files = [("tests/a.rs", ADDS), ("tests/b.rs", ADDS)];
    let repo = Repo::ran(&files, &[("tests/b.rs", &["adds"])]);
    repo.commit();
    repo.remove("tests/a.rs");
    repo.tests(&[]).ok();
}

/// Only the settings of today say where tests live.
#[test]
fn the_settings_say_which_files_hold_tests() {
    let programs: [(&str, &[&str]); 1] = [("tests/x.rs", &["adds"])];
    let repo = Repo::ran(&[("tests/x.rs", ADDS)], &programs);
    repo.tests(&[]).ok();
    repo.write("rules.conf", "tests **/tests.rs\n");
    // Now it's an ordinary file, and those may not hold tests.
    repo.tests(&[]).broken(&["tests/x.rs"]);
}

#[test]
fn text_that_only_looks_like_a_test_does_not_have_to_run() {
    let text = "/// #[test]\n/// fn in_docs() {}\nfn a() {}\n// #[test] fn in_a_comment() {}\n/* #[test]\nfn in_a_block() {} */\nconst T: &str = r#\"\n#[test]\nfn in_a_string() {}\nproptest! { fn in_a_block_in_a_string(a in 0..1) {} }\n\"#;\n";
    let files = [
        ("tests/x.rs", text),
        ("tests/notes.md", "#[test]\nfn in_a_text() {}\n"),
    ];
    Repo::ran(&files, &[("tests/x.rs", &["other"])])
        .tests(&[])
        .ok();
}

#[test]
fn everything_wrong_is_reported_at_once_and_sorted() {
    let files = [
        (
            "tests/z.rs",
            "#[test]\nfn lost() {}\n#[test]\n#[ignore]\nfn slow() {}\n",
        ),
        ("src/a.rs", "\n#[cfg(test)]\nfn helper() {}\n"),
        (
            "src/a/tests.rs",
            "#[test]\nfn lost_too() {}\n#[test]\nfn fine() {}\n",
        ),
    ];
    let repo = Repo::ran(&files, &[]);
    repo.lead_to("src/lib.rs", "src/a/tests.rs");
    repo.write(
        "rules.conf",
        &format!("{TESTS}elsewhere old.rs::power\nignored old.rs::gone\n"),
    );
    repo.write(
        "ran.txt",
        &output(&[
            ("unittests src/lib.rs", &["a::tests::fine"]),
            ("tests/z.rs", &["slow ... ignored"]),
            ("tests/w.rs", &["made ... FAILED"]),
        ]),
    );
    repo.tests(&[]).broken(&[
        "tests/z.rs::lost",
        "tests/z.rs::slow",
        "src/a.rs",
        "src/a/tests.rs::lost_too",
        "tests/w.rs",
        "old.rs::power",
        "old.rs::gone",
    ]);
}
