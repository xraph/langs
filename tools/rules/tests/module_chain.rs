//! `rules tests`: a file of tests inside `src` hangs on a plain chain of modules, so nothing else
//! can stand in for it.
//!
//! In every run here a test with the right name passed. Only the files can show that it may have
//! been another one. `real_runs.rs` does some of this with the real cargo.

mod common;

use common::{Ran, Repo, TESTS, manifest, mentions};

const LIB: &str = "#[cfg(test)]\nmod tests;\n";
const ADDS: &str = "#[test]\nfn adds() {}\n";

/// These files, and a complete run in which each of these programs had these tests.
fn ran(files: &[(&str, &str)], programs: &[(&str, &[&str])]) -> Ran {
    for (path, text) in files {
        println!("{path}:\n{text}");
    }
    Repo::ran(files, programs).tests(&[])
}

/// `src/lib.rs` and `src/tests.rs`, and `tests::adds` passed.
fn top(lib: &str) -> Ran {
    ran(
        &[("src/lib.rs", lib), ("src/tests.rs", ADDS)],
        &[("unittests src/lib.rs", &["tests::adds"])],
    )
}

/// `src/lib.rs`, `src/a.rs` and `src/a/tests.rs`, and `a::tests::adds` passed.
fn below(lib: &str, a: &str) -> Ran {
    ran(
        &[
            ("src/lib.rs", lib),
            ("src/a.rs", a),
            ("src/a/tests.rs", ADDS),
        ],
        &[("unittests src/lib.rs", &["a::tests::adds"])],
    )
}

#[test]
fn a_plain_chain_is_fine() {
    top(LIB).ok();
    below("mod a;\n", LIB).ok();
}

// Another module in its place.

/// The real module is switched off, and another one of the same name has a test of the same name.
#[test]
fn a_module_with_the_same_name_does_not_stand_in_for_the_tests() {
    let made = [
        "macro_rules! t {\n    ($a:ident $m:ident $n:ident) => {\n        mod $m {\n            #[$a]\n            fn $n() {}\n        }\n    };\n}\nt!(test tests adds);\n",
        "use core::prelude::v1::test as t;\nmod tests {\n    use super::t;\n    #[t]\n    fn adds() {}\n}\n",
    ];
    for off in [
        "#[cfg(windows)]\nmod tests;\n",
        "#[cfg(windows)]\n#[allow(unused)]\nmod tests;\n",
        "",
    ] {
        for made in made {
            top(&format!("{off}{made}")).broken(&["src/tests.rs"]);
            top(&format!("{made}{off}")).broken(&["src/tests.rs"]);
            below("mod a;\n", &format!("{off}{made}")).broken(&["src/a/tests.rs"]);
        }
    }
}

/// The same one level higher. `src/a.rs` looks as it should, and it isn't compiled.
#[test]
fn a_module_with_the_same_name_does_not_stand_in_for_one_on_the_way() {
    for off in ["#[cfg(windows)]\nmod a;\n", ""] {
        for made in [
            "macro_rules! t {\n    ($a:ident $o:ident $m:ident $n:ident) => {\n        mod $o {\n            mod $m {\n                #[$a]\n                fn $n() {}\n            }\n        }\n    };\n}\nt!(test a tests adds);\n",
            "use core::prelude::v1::test as t;\nmod a {\n    mod tests {\n        use super::super::t;\n        #[t]\n        fn adds() {}\n    }\n}\n",
        ] {
            below(&format!("{off}{made}"), LIB).broken(&["src/a/tests.rs"]);
        }
    }
}

// What breaks a chain.

#[test]
fn a_missing_line_is_reported() {
    for text in [
        "",
        "mod b;\nmod test;\n",
        "// mod a;\n// #[cfg(test)]\n// mod tests;\n",
        "/*\nmod a;\n#[cfg(test)]\nmod tests;\n*/\n",
        "const A: &str = \"\nmod a;\n#[cfg(test)]\nmod tests;\n\";\n",
        "mod a {}\nmod tests {}\n",
    ] {
        top(text).broken(&["src/tests.rs"]);
        below(text, LIB).broken(&["src/a/tests.rs"]);
        below("mod a;\n", text).broken(&["src/a/tests.rs"]);
    }
}

/// A Mac takes `src/tests.RS` for the file of the module, and other systems don't.
#[test]
fn the_end_of_a_name_in_capitals_does_not_hide_a_test() {
    for (path, name) in [
        ("src/tests.RS", "src/tests.RS"),
        ("src/a.Rs", "src/a.Rs"),
        ("tests/x.RS", "tests/x.RS::adds"),
    ] {
        ran(
            &[("src/lib.rs", ""), (path, ADDS), ("tests/y.rs", ADDS)],
            &[("tests/y.rs", &["adds"])],
        )
        .broken(&[name]);
    }
}

/// `mod tests;` without the attribute would do, but it isn't the exact pair.
#[test]
fn the_last_step_is_the_exact_pair() {
    for text in [
        "mod tests;\n",
        "pub mod tests;\n",
        "#[cfg(test)]\npub mod tests;\n",
        "#[cfg(test)]\n#[allow(unused)]\nmod tests;\n",
    ] {
        let ran = top(text);
        if ran.code != 1
            || !ran
                .lines()
                .iter()
                .any(|line| mentions(line, "src/tests.rs"))
        {
            ran.fail("src/tests.rs should be reported, with code 1");
        }
    }
}

/// Rust takes both attributes, so the module is only there if both of them hold.
#[test]
fn a_second_condition_above_the_exact_pair_is_reported() {
    for more in [
        "#[cfg(windows)]\n",
        "#[cfg(unix)]\n// Why it's here.\n",
        "#[cfg(windows)]\n#[allow(unused)]\n",
    ] {
        top(&format!("{more}{LIB}")).broken(&["src/tests.rs"]);
        below("mod a;\n", &format!("{more}{LIB}")).broken(&["src/a/tests.rs"]);
    }
    // Other attributes and comments change nothing.
    top(&format!("/// What it does.\n#[allow(unused)]\n{LIB}")).ok();
}

#[test]
fn a_line_that_is_not_at_the_top_level_is_reported() {
    for text in [
        "other! {\n    mod a;\n}\n",
        "other!(mod a;);\n",
        "macro_rules! m {\n    () => {\n        mod a;\n    };\n}\nm!();\n",
        "mod b {\n    mod a;\n}\n",
        "fn b() {\n    mod a;\n}\n",
    ] {
        below(text, LIB).broken(&["src/a/tests.rs"]);
    }
}

/// `b` is a module inside of `src/lib.rs`, so no file of its own leads on to `c`.
#[test]
fn a_chain_through_a_module_inside_a_file_is_reported() {
    ran(
        &[
            ("src/lib.rs", "mod b {\n    pub mod c;\n}\n"),
            ("src/b/c.rs", LIB),
            ("src/b/c/tests.rs", ADDS),
        ],
        &[("unittests src/lib.rs", &["b::c::tests::adds"])],
    )
    .broken(&["src/b/c/tests.rs"]);
}

#[test]
fn a_module_that_is_only_sometimes_there_is_reported() {
    for text in [
        "#[cfg(unix)]\nmod a;\n",
        "#[cfg(not(windows))]\npub mod a;\n",
        "#[cfg(any(target_os = \"linux\", target_os = \"macos\"))]\npub(crate) mod a;\n",
        "#[r#cfg(unix)]\nmod a;\n",
        "# [ cfg ( unix ) ] mod a ;",
        // Something else stands between the two.
        "#[cfg(unix)]\n// Why it's here.\n\n/// What it does.\n#[allow(unused)]\nmod a;\n",
        "#[allow(unused)]\n#[cfg(unix)]\nmod a;\n",
        "#[doc = \"mod a;\"] #[cfg(unix)] #[allow(unused)] pub(in crate) mod a;\n",
    ] {
        below(text, LIB).broken(&["src/a/tests.rs"]);
    }
}

/// The file with the condition is reported for the condition itself, and the tests behind it too.
#[test]
fn a_condition_that_is_refused_anyway_breaks_the_chain_too() {
    for text in [
        "#[cfg(any())]\nmod a;\n",
        "#[cfg(feature = \"a\")]\npub(crate) mod a;\n",
        "#[cfg_attr(unix, allow(unused))]\nmod a;\n",
        "#![cfg_attr(unix, allow(unused))]\nmod a;\n",
        "cfg_select! {\n    unix => {\n        mod a;\n    }\n    _ => {}\n}\n",
    ] {
        below(text, LIB).broken(&["src/lib.rs", "src/a/tests.rs"]);
    }
    let twice = format!("#[cfg_attr(unix, allow(unused))]\n{LIB}");
    top(&twice).broken(&["src/lib.rs", "src/tests.rs"]);
}

/// `#![cfg(windows)]` takes away the whole module that the file is.
#[test]
fn a_file_on_the_way_that_is_only_sometimes_there_is_reported() {
    for line in [
        "#![cfg(windows)]\n",
        "#![cfg(unix)]\n",
        "#![r#cfg(unix)]\n",
        "# ! [ cfg ( unix ) ]\n",
        "//! What it does.\n\n#![allow(unused)]\n#![cfg(windows)]\n",
    ] {
        top(&format!("{line}{LIB}")).broken(&["src/tests.rs"]);
        below("mod a;\n", &format!("{line}{LIB}")).broken(&["src/a/tests.rs"]);
        below(&format!("{line}mod a;\n"), LIB).broken(&["src/a/tests.rs"]);
    }
}

/// Every step counts, not only the first and the last one.
#[test]
fn a_long_chain_breaks_at_any_step() {
    let run = |steps: [&str; 4]| {
        ran(
            &[
                ("src/lib.rs", steps[0]),
                ("src/a/mod.rs", steps[1]),
                ("src/a/b.rs", steps[2]),
                ("src/a/b/c.rs", steps[3]),
                ("src/a/b/c/tests/mod.rs", ADDS),
            ],
            &[("unittests src/lib.rs", &["a::b::c::tests::adds"])],
        )
    };
    let whole = ["mod a;\n", "mod b;\n", "mod c;\n", LIB];
    run(whole).ok();
    for at in 0..whole.len() {
        for text in ["", &format!("#[cfg(windows)]\n{}", whole[at])] {
            let mut steps = whole;
            steps[at] = text;
            run(steps).broken(&["src/a/b/c/tests/mod.rs"]);
        }
    }
}

/// The chain goes on through the files of tests, down to the one with the test.
#[test]
fn a_file_below_the_tests_has_a_chain_too() {
    let run = |tests: &str| {
        ran(
            &[
                ("src/lib.rs", LIB),
                ("src/tests.rs", tests),
                ("src/tests/deep.rs", ADDS),
            ],
            &[("unittests src/lib.rs", &["tests::deep::adds"])],
        )
    };
    run("mod deep;\n").ok();
    run("use super::*;\n\n/// More of them.\npub(super) mod deep;\n").ok();
    for text in [
        "",
        "#[cfg(windows)]\nmod deep;\nother!(deep adds);\n",
        "other! {\n    mod deep;\n}\n",
        "#![cfg(windows)]\nmod deep;\n",
    ] {
        run(text).broken(&["src/tests/deep.rs"]);
    }
}

/// Everything below a broken step hangs on it, and what's beside it doesn't.
#[test]
fn only_the_files_behind_the_broken_step_are_reported() {
    let files = [
        ("src/lib.rs", "#[cfg(windows)]\nmod a;\nmod b;\n"),
        ("src/a.rs", "mod c;\n#[cfg(test)]\nmod tests;\n"),
        ("src/a/tests.rs", ADDS),
        ("src/a/c.rs", LIB),
        ("src/a/c/tests.rs", ADDS),
        ("src/b.rs", LIB),
        ("src/b/tests.rs", ADDS),
    ];
    let names = ["a::tests::adds", "a::c::tests::adds", "b::tests::adds"];
    ran(&files, &[("unittests src/lib.rs", &names)])
        .broken(&["src/a/tests.rs", "src/a/c/tests.rs"]);
}

/// Nobody knows the name of its test, so only the chain can say that something is wrong.
#[test]
fn a_file_with_only_tests_that_a_macro_made_has_a_chain_too() {
    let text = "macro_rules! make {\n    ($n:ident) => {\n        #[test]\n        fn $n() {}\n    };\n}\nmake!(made);\n";
    let run = |lib: &str| {
        ran(
            &[
                ("src/lib.rs", lib),
                ("src/tests.rs", text),
                ("tests/x.rs", ADDS),
            ],
            &[
                ("unittests src/lib.rs", &["tests::made"]),
                ("tests/x.rs", &["adds"]),
            ],
        )
    };
    run(LIB).ok();
    run("").broken(&["src/tests.rs"]);
    run("#[cfg(windows)]\nmod tests;\n").broken(&["src/tests.rs"]);
}

// What a chain may have.

#[test]
fn a_module_can_have_comments_and_other_attributes() {
    for text in [
        "pub mod a;\n",
        "pub(crate) mod a;\n",
        "pub(in crate) mod a;\n",
        "/// What it does.\n/// And more.\nmod a;\n",
        "/** What it does. */ mod a;\n",
        "// #[cfg(any())]\nmod a;\n",
        "#[allow(unused)]\nmod a;\n",
        "#[allow(clippy::all)]\n/// What it does.\n#[macro_use]\npub(crate) mod a;\n",
        "#[doc = \"#[cfg(unix)]\"]\nmod a;\n",
        "mod /* the first */ a /* one */ ;\n",
        "mod r#a;\n",
        // An attribute of something else.
        "#[cfg(unix)]\nfn b() {}\nmod a;\n",
        "#[cfg(unix)]\nuse b::c;\nmod a;\n",
        "#[cfg(unix)]\nmod b;\nmod a;\n#[cfg(unix)]\nmod c;\n",
        "//! What the crate does.\n\n#![allow(unused)]\n\nuse a::c;\n\nmod b;\nmod a;\n\nfn d() {}\n",
    ] {
        below(text, LIB).ok();
    }
    below(
        "mod a;\n",
        "//! What it does.\n\n#![allow(unused)]\n\nfn b() {}\n\n// The tests are in another file.\n#[cfg(test)]\nmod tests;\n",
    )
    .ok();
}

/// Any attribute that Rust doesn't bring along can be a macro, and a macro can put another module
/// there.
#[test]
fn an_attribute_that_can_be_a_macro_is_reported() {
    for attribute in [
        "own::tidy",
        "tidy",
        "tidy(allow)",
        "allow::tidy",
        "own::allow(unused)",
    ] {
        below(&format!("#[{attribute}]\nmod a;\n"), LIB).broken(&["src/a/tests.rs"]);
        below("mod a;\n", &format!("#[{attribute}]\n{LIB}")).broken(&["src/a/tests.rs"]);
    }
    for attribute in [
        "doc = \"What it does.\"",
        "allow(unused)",
        "expect(unused)",
        "warn(unused)",
        "deny(unused)",
        "deprecated",
        "deprecated = \"Use b.\"",
        "macro_use",
    ] {
        below(&format!("#[{attribute}]\nmod a;\n"), LIB).ok();
    }
}

/// A module is `a.rs` or `a/mod.rs`, and the same goes for `tests`.
#[test]
fn a_module_can_be_a_file_or_a_folder() {
    for a in ["src/a.rs", "src/a/mod.rs"] {
        for tests in ["src/a/tests.rs", "src/a/tests/mod.rs"] {
            let run = |lib: &str, text: &str| {
                ran(
                    &[("src/lib.rs", lib), (a, text), (tests, ADDS)],
                    &[("unittests src/lib.rs", &["a::tests::adds"])],
                )
            };
            run("mod a;\n", LIB).ok();
            run("mod a;\n", "").broken(&[tests]);
            run("", LIB).broken(&[tests]);
        }
    }
}

// Where a chain begins.

#[test]
fn a_chain_begins_at_the_first_file_of_a_program() {
    for (first, tests, name) in [
        ("src/lib.rs", "src/tests.rs", "tests::adds"),
        ("src/main.rs", "src/tests.rs", "tests::adds"),
        ("src/bin/x.rs", "src/bin/tests/mod.rs", "tests::adds"),
        ("src/bin/x/main.rs", "src/bin/x/tests.rs", "tests::adds"),
        ("src/bin/x/main.rs", "src/bin/x/tests/mod.rs", "tests::adds"),
    ] {
        let program = format!("unittests {first}");
        let run = |text: &str| ran(&[(first, text), (tests, ADDS)], &[(&program, &[name])]);
        run(LIB).ok();
        run(&format!("{LIB}\nfn main() {{}}\n")).ok();
        run("fn main() {}\n").broken(&[tests]);
        run(&format!("#![cfg(unix)]\n{LIB}")).broken(&[tests]);
        run("#[cfg(windows)]\nmod tests;\nother!(tests adds);\n").broken(&[tests]);
    }
    // The same with a module between them.
    for (first, a, tests) in [
        ("src/main.rs", "src/a.rs", "src/a/tests.rs"),
        ("src/bin/x.rs", "src/bin/a/mod.rs", "src/bin/a/tests.rs"),
        (
            "src/bin/x/main.rs",
            "src/bin/x/a.rs",
            "src/bin/x/a/tests.rs",
        ),
    ] {
        let program = format!("unittests {first}");
        let run = |text: &str| {
            ran(
                &[(first, text), (a, LIB), (tests, ADDS)],
                &[(&program, &["a::tests::adds"])],
            )
        };
        run("mod a;\nfn main() {}\n").ok();
        run("#[cfg(windows)]\nmod a;\nother!(a tests adds);\n").broken(&[tests]);
    }
}

/// A file with another name is a module and no beginning, whatever is in it.
#[test]
fn a_chain_does_not_begin_at_just_any_file() {
    ran(
        &[
            ("src/lib.rs", ""),
            ("src/a.rs", "mod b;\n"),
            ("src/a/b.rs", LIB),
            ("src/a/b/tests.rs", ADDS),
        ],
        &[("unittests src/lib.rs", &["a::b::tests::adds"])],
    )
    .broken(&["src/a/b/tests.rs"]);
}

/// With both, only the library counts. Otherwise a file could be switched off there and hang on the
/// program, next to other code than the one it's meant to test.
#[test]
fn a_crate_can_have_a_library_and_a_program() {
    const NAME: &[&str] = &["a::tests::adds"];
    let run = |lib: &str, main: &str, programs: &[(&str, &[&str])]| {
        ran(
            &[
                ("src/lib.rs", lib),
                ("src/main.rs", main),
                ("src/a.rs", LIB),
                ("src/a/tests.rs", ADDS),
            ],
            programs,
        )
    };
    let main = "fn main() {}\n";
    let both = format!("mod a;\n{main}");
    let (in_lib, in_main) = ("unittests src/lib.rs", "unittests src/main.rs");
    run("mod a;\n", main, &[(in_lib, NAME), (in_main, &[])]).ok();
    let reports = |ran: Ran| {
        let mut lines = ran.lines().into_iter();
        if ran.code != 1 || !lines.any(|line| mentions(line, "src/a/tests.rs")) {
            ran.fail("nothing leads there from the library, so this should give 1");
        }
    };
    reports(run("", &both, &[(in_lib, &[]), (in_main, NAME)]));
    let off = "#[cfg(windows)]\nmod a;\n";
    reports(run(off, &both, &[(in_lib, &[]), (in_main, NAME)]));
    run("mod a;\n", &both, &[(in_lib, NAME), (in_main, NAME)]).ok();
    // The chain is fine, but the library's own run is missing. `test = false` in `Cargo.toml` is
    // enough for that.
    for programs in [&[(in_main, NAME)][..], &[(in_lib, &[]), (in_main, NAME)]] {
        run("mod a;\n", &both, programs).broken(&["src/a/tests.rs::adds"]);
    }
    run("", main, &[(in_lib, NAME), (in_main, NAME)]).broken(&["src/a/tests.rs"]);
    let off = "#[cfg(windows)]\nmod a;\nother!(a tests adds);\n";
    run(off, main, &[(in_lib, NAME), (in_main, &[])]).broken(&["src/a/tests.rs"]);
}

/// Each crate has a beginning of its own.
#[test]
fn a_chain_of_another_crate_does_not_count() {
    let unit: (&str, &[&str]) = ("unittests src/lib.rs", &["tests::adds"]);
    let run = |second: &str| {
        let repo = Repo::ran(&[], &[unit, unit]);
        repo.write(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"one\", \"two\"]\n",
        );
        for (name, lib) in [("one", LIB), ("two", second)] {
            repo.write(&format!("{name}/Cargo.toml"), &manifest(name));
            repo.write(&format!("{name}/src/lib.rs"), lib);
            repo.write(&format!("{name}/src/tests.rs"), ADDS);
        }
        repo.tests(&[])
    };
    run(LIB).ok();
    run("#[cfg(windows)]\nmod tests;\nother!(tests adds);\n").broken(&["two/src/tests.rs"]);
}

/// The file above the tests counts, and not another one that looks the same.
#[test]
fn a_good_line_in_another_file_does_not_count() {
    let unit = "unittests src/lib.rs";
    // The first file has tests of its own.
    ran(
        &[
            ("src/lib.rs", &format!("mod a;\n{LIB}")),
            ("src/tests.rs", ADDS),
            ("src/a.rs", ""),
            ("src/a/tests.rs", ADDS),
        ],
        &[(unit, &["tests::adds", "a::tests::adds"])],
    )
    .broken(&["src/a/tests.rs"]);
    // Another module has the same name further down.
    ran(
        &[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", ""),
            ("src/a/tests.rs", ADDS),
            ("src/b.rs", "mod a;\n"),
            ("src/b/a.rs", LIB),
            ("src/b/a/tests.rs", ADDS),
        ],
        &[(unit, &["a::tests::adds", "b::a::tests::adds"])],
    )
    .broken(&["src/a/tests.rs"]);
}

/// The library counts in every crate that has one, and not only in the first. A crate without one
/// needs the run of its program, and the library of another crate doesn't stand in for it.
#[test]
fn a_library_beside_a_program_counts_in_every_crate() {
    const NAME: &[&str] = &["tests::adds"];
    let (in_lib, in_main) = ("unittests src/lib.rs", "unittests src/main.rs");
    let run = |second: Option<&str>, programs: &[(&str, &[&str])]| {
        let repo = Repo::ran(&[], programs);
        repo.write(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"one\", \"two\"]\n",
        );
        for (name, lib) in [("one", Some(LIB)), ("two", second)] {
            repo.write(&format!("{name}/Cargo.toml"), &manifest(name));
            repo.write(&format!("{name}/src/tests.rs"), ADDS);
            if let Some(lib) = lib {
                repo.write(&format!("{name}/src/lib.rs"), lib);
            }
        }
        repo.write("two/src/main.rs", &format!("{LIB}\nfn main() {{}}\n"));
        repo.tests(&[])
    };
    let both = [(in_lib, NAME), (in_lib, NAME), (in_main, NAME)];
    run(Some(LIB), &both).ok();
    let only_main = [(in_lib, NAME), (in_lib, &[]), (in_main, NAME)];
    run(Some(""), &both).broken(&["two/src/tests.rs"]);
    // Cargo doesn't say which of the two libraries it was, so either may be named.
    let ran = run(Some(LIB), &only_main);
    if ran.code != 1 || !ran.text.contains("/src/tests.rs::adds") {
        ran.fail("one of the libraries didn't run its test, so this should give 1");
    }
    run(None, &[(in_lib, NAME), (in_main, NAME)]).ok();
    run(None, &[(in_lib, NAME), (in_lib, NAME), (in_main, &[])])
        .broken(&["two/src/tests.rs::adds"]);
}

/// A line in the settings is about one test, and not about where its file hangs.
#[test]
fn a_line_in_the_settings_does_not_help() {
    for (kind, result) in [
        ("elsewhere", "other"),
        ("ignored", "tests::adds ... ignored"),
    ] {
        let files = [
            ("src/lib.rs", "#[cfg(windows)]\nmod tests;\n"),
            ("src/tests.rs", ADDS),
        ];
        let repo = Repo::ran(&files, &[("unittests src/lib.rs", &[result])]);
        repo.write("rules.conf", &format!("{TESTS}{kind} src/tests.rs::adds\n"));
        repo.tests(&[]).broken(&["src/tests.rs"]);
    }
}

/// A file next to `src` is a program itself, so nothing has to lead to it.
#[test]
fn files_next_to_src_need_no_chain() {
    ran(
        &[
            ("src/lib.rs", ""),
            ("tests/x.rs", "#[cfg(unix)]\nmod common;\n"),
            ("tests/common/mod.rs", ADDS),
        ],
        &[("tests/x.rs", &["common::adds"])],
    )
    .ok();
}
