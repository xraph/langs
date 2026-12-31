//! `rules tests` on what the real cargo prints, so nobody has to believe that the other tests write
//! its output as it is. Nothing is downloaded, because these crates use nothing.

mod common;

use common::{Repo, TESTS, manifest};

const LIB: &str = "#[cfg(test)]\nmod tests;\n";
const ADDS: &str = "#[test]\nfn adds() {}\n";

/// A workspace with two crates, and every kind of place where a test can be.
fn everything() -> Repo {
    let repo = Repo::git_with(&[
        ("rules.conf", TESTS),
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"one\", \"two\"]\n",
        ),
        ("one/Cargo.toml", &manifest("one-crate")),
        (
            "one/src/lib.rs",
            "//! ```\n//! assert_eq!(1 + 1, 2);\n//! ```\n\npub mod a;\npub mod b;\npub mod r#type;\n\n#[cfg(test)]\nmod tests;\n\n/// ```compile_fail\n/// let a: u8 = \"b\";\n/// ```\n///\n/// ```ignore\n/// nothing\n/// ```\npub fn c() {}\n",
        ),
        ("one/src/tests.rs", ADDS),
        ("one/src/a.rs", LIB),
        (
            "one/src/a/tests.rs",
            "mod deep;\n\n#[test]\nfn adds() {}\n\nmacro_rules! make {\n    ($n:ident) => {\n        #[test]\n        #[ignore]\n        fn $n() {}\n    };\n}\nmake!(made);\n",
        ),
        (
            "one/src/a/tests/deep.rs",
            "#[test]\n#[should_panic]\nfn stops() {\n    panic!()\n}\n",
        ),
        ("one/src/b/mod.rs", LIB),
        (
            "one/src/b/tests/mod.rs",
            "mod small {\n    #[test]\n    fn adds() {}\n}\n\n#[test]\nfn talks() {\n    println!(\"test talks ... FAILED\");\n    eprintln!(\"test result: FAILED. 0 passed\");\n}\n",
        ),
        ("one/src/type.rs", LIB),
        ("one/src/type/tests.rs", "#[test]\nfn r#match() {}\n"),
        (
            "one/src/main.rs",
            "#[cfg(test)]\nmod tests;\n\nfn main() {}\n",
        ),
        (
            "one/src/bin/tool/main.rs",
            "#[cfg(test)]\nmod tests;\n\nfn main() {}\n",
        ),
        ("one/src/bin/tool/tests.rs", ADDS),
        (
            "one/tests/x.rs",
            "mod common;\n\n#[test]\nfn adds() {}\n\n#[test]\n#[ignore]\nfn slow() {}\n\n#[test]\n#[ignore = \"takes ... long, really\"]\nfn slower() {}\n\nmacro_rules! make {\n    ($n:ident) => {\n        #[test]\n        #[ignore]\n        fn $n() {}\n    };\n}\nmake!(made);\n",
        ),
        ("one/tests/y.rs", "mod common;\n"),
        ("one/tests/common/mod.rs", "#[test]\nfn works() {}\n"),
        ("one/tests/big/main.rs", "mod more;\n"),
        ("one/tests/big/more.rs", ADDS),
        ("two/Cargo.toml", &manifest("two")),
        ("two/src/lib.rs", LIB),
        ("two/src/tests.rs", ADDS),
        ("two/tests/x.rs", ADDS),
    ]);
    repo.lock();
    repo
}

const IGNORED: &str = "ignored one/tests/x.rs::slow\nignored one/tests/x.rs::slower\nignored tests/x.rs::made\nignored src/lib.rs::a::tests::made\n";

#[test]
fn a_real_run_of_everything_is_understood() {
    let repo = everything();
    assert_eq!(repo.really_run(&[]), 0, "all of these pass");
    repo.tests(&[]).broken(&[
        "one/tests/x.rs::slow",
        "one/tests/x.rs::slower",
        // Macros made these two, so only the output has their names.
        "tests/x.rs::made",
        "src/lib.rs::a::tests::made",
    ]);
    repo.write("rules.conf", &format!("{TESTS}{IGNORED}"));
    repo.tests(&[]).ok();

    // Every test that wasn't there in the run is missed.
    for path in [
        "one/src/tests.rs",
        "one/src/a/tests.rs",
        "one/src/a/tests/deep.rs",
        "one/src/b/tests/mod.rs",
        "one/src/type/tests.rs",
        "one/src/bin/tool/tests.rs",
        "one/tests/x.rs",
        "one/tests/y.rs",
        "one/tests/common/mod.rs",
        "one/tests/big/more.rs",
        "two/src/tests.rs",
        "two/tests/x.rs",
    ] {
        let text = std::fs::read_to_string(repo.dir().join(path)).unwrap();
        repo.write(path, &format!("{text}\n#[test]\nfn lost() {{}}\n"));
        repo.tests(&[]).broken(&[&format!("{path}::lost")]);
        repo.write(path, &text);
    }
}

/// A small crate with these files, and the code of a real run that's now in `ran.txt`.
fn small(files: &[(&str, &str)]) -> (Repo, i32) {
    let repo = Repo::git_with(&[("rules.conf", TESTS), ("Cargo.toml", &manifest("small"))]);
    repo.write("src/lib.rs", "");
    for (path, text) in files {
        repo.write(path, text);
    }
    repo.lock();
    // Without this, cargo stops at the first program that fails.
    let code = repo.really_run(&["--no-fail-fast"]);
    (repo, code)
}

/// Rust itself takes no such name for `mod`, only for the first file of something.
#[test]
fn a_real_run_with_letters_of_another_language_is_fine() {
    let toml = format!(
        "{}[lib]\npath = \"src/\u{e9}.rs\"\n[[test]]\nname = \"n\"\npath = \"tests/\u{f1}.rs\"\n",
        manifest("small")
    );
    let (repo, code) = small(&[
        ("Cargo.toml", &toml),
        ("src/\u{e9}.rs", "pub fn a() {}\n"),
        ("tests/\u{f1}.rs", ADDS),
    ]);
    assert_eq!(code, 0, "all of these pass");
    repo.tests(&[]).ok();
}

#[test]
fn a_real_run_with_a_failed_test_is_broken() {
    let (repo, code) = small(&[
        (
            "tests/x.rs",
            "#[test]\nfn adds() {\n    println!(\"some words\");\n    assert_eq!(1, 2);\n}\n#[test]\nfn fine() {}\n",
        ),
        ("tests/y.rs", ADDS),
    ]);
    assert_eq!(code, 101);
    let ran = repo.tests(&[]);
    if ran.code != 1 || !ran.text.contains("tests/x.rs") || ran.text.contains("tests/y.rs") {
        ran.fail("only the test in tests/x.rs failed, so it should be reported, with code 1");
    }
}

/// Here only the program compiles the tests, and it has another `three` than the library.
#[test]
fn a_real_run_without_the_tests_of_the_library_is_broken() {
    let code = "pub fn three() -> u8 { 4 }\n#[cfg(test)]\nmod tests;\n";
    let test = "#[test]\nfn works() {\n    assert_eq!(super::three(), 3);\n}\n";
    let (repo, _) = small(&[
        (
            "Cargo.toml",
            &format!("{}[lib]\ntest = false\n", manifest("small")),
        ),
        ("src/lib.rs", "pub mod a;\n"),
        ("src/a.rs", code),
        ("src/a/tests.rs", test),
        (
            "src/main.rs",
            "mod a {\n    fn three() -> u8 { 3 }\n    mod tests;\n}\nfn main() {}\n",
        ),
    ]);
    let output = std::fs::read_to_string(repo.dir().join("ran.txt")).unwrap();
    assert!(output.contains("test a::tests::works ... ok"));
    assert!(!output.contains("src/lib.rs"), "the library ran too");
    repo.tests(&[]).broken(&["src/a/tests.rs::works"]);
}

/// Two calls of one macro make the same test twice, in two modules.
#[test]
fn a_real_run_of_a_macro_with_tests_in_it_is_fine() {
    let (repo, code) = small(&[(
        "tests/numbers.rs",
        "macro_rules! suite {\n    ($name:ident, $t:ty) => {\n        mod $name {\n            #[test]\n            fn begins_at_zero() {\n                assert_eq!(<$t>::MIN, 0);\n            }\n        }\n    };\n}\nsuite!(small, u8);\nsuite!(big, u64);\n",
    )]);
    assert_eq!(code, 0);
    repo.tests(&[]).ok();
}

/// Cargo itself sees nothing wrong here.
#[test]
fn a_real_run_that_a_test_ended_is_broken() {
    let (repo, code) = small(&[
        (
            "tests/x.rs",
            "#[test]\nfn adds() {\n    std::process::exit(0)\n}\n#[test]\nfn fails() {\n    std::thread::sleep(std::time::Duration::from_secs(9));\n    panic!()\n}\n",
        ),
        ("tests/y.rs", ADDS),
    ]);
    assert_eq!(code, 0);
    let ran = repo.tests(&[]);
    if ran.code != 1 || !ran.text.contains("tests/x.rs") {
        ran.fail("tests/x.rs ended early, so it should be reported, with code 1");
    }
}

/// This is how the program could be fooled if it only counted names, and each of these passes in
/// cargo's own eyes.
#[test]
fn a_real_stand_in_for_a_test_that_is_switched_off_is_broken() {
    let off = "#[cfg(windows)]\nmod tests;\n";
    for (lib, more) in [
        (
            format!(
                "{off}macro_rules! t {{ ($n:ident) => {{ #[test] fn $n() {{}} }} }}\nt!(adds);\n"
            ),
            "",
        ),
        (
            format!("{off}#[cfg_attr(all(), test)]\nfn adds() {{}}\n"),
            "",
        ),
        (
            format!("{off}#[core::prelude::v1::test]\nfn adds() {{}}\n"),
            "",
        ),
        (format!("{off}#[r#test]\nfn adds() {{}}\n"), ""),
        (
            "#[path = \"other.txt\"]\n#[cfg(test)]\nmod tests;\n".into(),
            ADDS,
        ),
        (
            "#[cfg(test)]\nmod tests {\n    include!(\"other.txt\");\n}\n".into(),
            ADDS,
        ),
    ] {
        println!("{lib}");
        let (repo, code) = small(&[
            ("src/lib.rs", &lib),
            ("src/other.txt", more),
            ("src/tests.rs", "#[test]\nfn adds() {\n    panic!()\n}\n"),
        ]);
        assert_eq!(
            code, 0,
            "cargo is happy, and that's what makes it dangerous"
        );
        let ran = repo.tests(&[]);
        if ran.code != 1 || !ran.text.contains("src/lib.rs") {
            ran.fail("src/lib.rs hides a test, so it should be reported, with code 1");
        }
    }
}

/// The same with a second module in the place of the real one, for the tests themselves and for the
/// module above them. In the files that hold the tests nothing looks wrong.
#[test]
fn a_real_stand_in_for_a_module_is_broken() {
    let real = "#[test]\nfn adds() {\n    panic!()\n}\n";
    for (files, name) in [
        (
            [
                (
                    "src/lib.rs",
                    "#[cfg(windows)]\nmod tests;\nmacro_rules! t {\n    ($a:ident $m:ident $n:ident) => {\n        mod $m {\n            #[$a]\n            fn $n() {}\n        }\n    };\n}\nt!(test tests adds);\n",
                ),
                ("src/tests.rs", real),
                ("src/a.rs", ""),
            ],
            "tests::adds",
        ),
        (
            [
                (
                    "src/lib.rs",
                    "#[cfg(windows)]\nmod tests;\nuse core::prelude::v1::test as t;\nmod tests {\n    use super::t;\n    #[t]\n    fn adds() {}\n}\n",
                ),
                ("src/tests.rs", real),
                ("src/a.rs", ""),
            ],
            "tests::adds",
        ),
        (
            [
                (
                    "src/lib.rs",
                    "#[cfg(windows)]\nmod a;\nmacro_rules! t {\n    ($a:ident $o:ident $m:ident $n:ident) => {\n        mod $o {\n            mod $m {\n                #[$a]\n                fn $n() {}\n            }\n        }\n    };\n}\nt!(test a tests adds);\n",
                ),
                ("src/a.rs", LIB),
                ("src/a/tests.rs", real),
            ],
            "a::tests::adds",
        ),
    ] {
        println!("{}", files[0].1);
        let (repo, code) = small(&files);
        assert_eq!(code, 0, "cargo is happy, though the real test would fail");
        let output = std::fs::read_to_string(repo.dir().join("ran.txt")).unwrap();
        assert!(output.contains(&format!("test {name} ... ok")));
        let path = format!("src/{}.rs", name.replace("::adds", "").replace("::", "/"));
        repo.tests(&[]).broken(&[&path]);
    }
}
