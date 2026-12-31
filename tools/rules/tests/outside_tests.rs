//! `rules tests`: what an ordinary source file may not have, because it could switch off a test or
//! stand in for one, and what no file may have.
//!
//! The Rust code in here is only text for the tests. The files it goes into are never compiled.

mod common;

use common::{Ran, Repo, TESTS};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const TEST: &str = "#[test]\nfn adds() {}\n";
const LIB: &str = "#[cfg(test)]\nmod tests;\n";

/// A crate with a test that ran and this file.
fn with(path: &str, text: &str) -> Ran {
    let files = [("tests/x.rs", TEST), (path, text)];
    Repo::ran(&files, &[("tests/x.rs", &["adds"])]).tests(&[])
}

/// Many files in one repository, one for each text, because each repository takes time.
fn with_each(texts: &[&str]) -> Ran {
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    for (number, text) in texts.iter().enumerate() {
        println!("src/n{number}.rs: {text}");
        repo.write(&format!("src/n{number}.rs"), text);
    }
    repo.tests(&[])
}

/// Every one of these texts is reported in its own file, and nothing else is.
#[track_caller]
fn each_is_broken(texts: &[&str]) {
    let names: Vec<String> = (0..texts.len()).map(|at| format!("src/n{at}.rs")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    with_each(texts).broken(&names);
}

/// Whether the line names `path` and, after it, this number of a line in it.
fn names_line(line: &str, path: &str, number: usize) -> bool {
    let after = line.split_once(path).map_or("", |(_, after)| after);
    after
        .split(|c: char| !c.is_ascii_digit())
        .any(|digits| digits == number.to_string())
}

// Attributes.

/// All of these make a test, leave one out, or change when one passes.
#[test]
fn attributes_about_tests_belong_in_the_files_for_tests() {
    each_is_broken(&[
        "#[test]\nfn adds() {}\n",
        "#[r#test]\nfn adds() {}\n",
        "#[tokio::test]\nasync fn adds() {}\n",
        "#[tokio::test(flavor = \"multi_thread\")]\nasync fn adds() {}\n",
        "#[core::prelude::v1::test]\nfn adds() {}\n",
        "#[cfg_attr(all(), test)]\nfn adds() {}\n",
        "#[bench]\nfn adds(b: &mut Bencher) {}\n",
        "#[ignore]\nfn adds() {}\n",
        "#[r#ignore]\nfn adds() {}\n",
        "#[ignore = \"slow\"]\nfn adds() {}\n",
        "#[cfg_attr(all(), ignore)]\nfn adds() {}\n",
        "#[should_panic]\nfn adds() {}\n",
        "#[should_panic(expected = \"b\")]\nfn adds() {}\n",
        "#[ test ]\nfn adds() {}\n",
        "# [test]\nfn adds() {}\n",
        "#[test /* } */]\nfn adds() {}\n",
        "#[\n    test\n]\nfn adds() {}\n",
        "#[\u{200e}test\u{200f}]\nfn adds() {}\n",
        // Inside something else, however deep.
        "mod a {\n    mod b {\n        #[test]\n        fn adds() {}\n    }\n}\n",
        "fn a() {\n    #[test]\n    fn adds() {}\n}\n",
        "other! {\n    #[test]\n    fn adds() {}\n}\n",
        "macro_rules! later {\n    ($i:item) => {\n        #[ignore]\n        $i\n    };\n}\n",
        "macro_rules! make {\n    ($n:ident) => {\n        #[test]\n        fn $n() {}\n    };\n}\n",
        "macro_rules! timed {\n    (#[test] fn $n:ident() $b:block) => {\n        fn $n() {}\n    };\n}\n",
    ]);
}

/// Code that's only there for tests, or only without them, behaves in another way when tests run.
#[test]
fn code_that_is_only_there_for_tests_is_reported() {
    each_is_broken(&[
        "#[cfg(test)]\nfn helper() {}\n",
        "#[cfg(test)]\nuse a::b;\n",
        "#[cfg(not(test))]\nfn real() {}\n",
        "#[cfg(any(test, feature = \"a\"))]\nfn helper() {}\n",
        "#[cfg(r#test)]\nfn helper() {}\n",
        "#[cfg_attr(test, derive(Debug))]\nstruct A;\n",
        "#[cfg_attr(not(test), no_std)]\nstruct A;\n",
        "#![cfg(test)]\nfn helper() {}\n",
        "#![cfg_attr(test, allow(unused))]\n",
        "fn a() -> bool {\n    cfg!(test)\n}\n",
        "fn a() -> bool {\n    cfg!(not(test))\n}\n",
        "fn a() -> bool {\n    cfg! { all(unix, r#test) }\n}\n",
        "fn a() -> bool {\n    std::cfg!(test)\n}\n",
        "fn a() -> bool {\n    r#cfg ! [test]\n}\n",
        "cfg_select! {\n    test => {\n        fn a() {}\n    }\n    _ => {}\n}\n",
        "fn a() -> bool {\n    cfg_select! { not(test) => true, _ => false }\n}\n",
        "fn a() -> bool {\n    std::cfg_select! { unix => false, any(r#test, windows) => true, _ => false }\n}\n",
        "r#cfg_select ! (test => { fn a() {} } _ => {});\n",
        "macro_rules! m {\n    () => {\n        cfg_select! { test => {} _ => {} }\n    };\n}\n",
    ]);
}

/// A test here is a mistake that's easy to see. Why a helper may not say `#[cfg(test)]` isn't, so
/// the message is another one.
#[test]
fn a_helper_that_is_only_there_for_tests_has_a_message_of_its_own() {
    let message = |text: &str| {
        let ran = with("src/lib.rs", text);
        ran.broken(&["src/lib.rs"]);
        assert_eq!(ran.lines().len(), 1, "{}", ran.text);
        ran.lines()[0].to_string()
    };
    let test = message("#[test]\nfn adds() {}\n");
    let helper = message("#[cfg(test)]\nfn helper() {}\n");
    assert!(helper.contains("#[cfg(test)]"), "{helper}");
    assert_ne!(helper, test);
    for text in [
        "#[cfg(test)]\nuse a::b;\n",
        "#[cfg(test)]\nimpl A {}\n",
        "#[cfg(test)]\nmod helpers;\n",
        "# [ cfg ( test ) ]\npub(crate) const A: u8 = 1;\n",
    ] {
        assert_eq!(message(text), helper, "{text}");
    }
}

#[test]
fn a_file_of_tests_is_named_by_the_only_line_for_it() {
    with("src/lib.rs", LIB).ok();
    let more = "//! What it does.\n\nmod a;\n\n// The tests are in another file.\n#[cfg(test)]\nmod tests;\n\npub fn b() {}\n";
    with("src/lib.rs", more).ok();
    with("src/a/mod.rs", "#[ cfg ( test ) ] mod tests ;").ok();
    each_is_broken(&[
        // The module is in the file, so it could be switched off from there.
        "#[cfg(test)]\nmod tests {}\n",
        "#[cfg(test)]\nmod tests {\n    fn helper() {}\n}\n",
        "#[cfg(test)]\nmod test;\n",
        "#[cfg(test)]\nmod more_tests;\n",
        "#[cfg(test)]\nuse tests;\n",
        "#[cfg(not(test))]\nmod tests;\n",
        "#[cfg(all(test, unix))]\nmod tests;\n",
        "#[cfg_attr(test, a)]\nmod tests;\n",
        // It isn't at the top of the file, or it's in a macro.
        "mod a {\n    #[cfg(test)]\n    mod tests;\n}\n",
        "fn a() {\n    #[cfg(test)]\n    mod tests;\n}\n",
        "other! {\n    #[cfg(test)]\n    mod tests;\n}\n",
        "other!(\n    #[cfg(test)]\n    mod tests;\n);\n",
        "macro_rules! m {\n    () => {\n        #[cfg(test)]\n        mod tests;\n    };\n}\n",
        // It isn't about the module any more.
        "#[cfg(test)]\nfn a() {}\nmod tests;\n",
    ]);
}

/// Clippy, the coverage or every build would pass over code that depends on anything else.
#[test]
fn code_can_depend_on_the_system_and_on_nothing_else() {
    with_each(&[
        "#[cfg(unix)]\nfn a() {}\n",
        "#![cfg(windows)]\nfn a() {}\n",
        "# [ r#cfg ( not ( unix ) ) ]\nfn a() {}\n",
        "#[cfg(target_os = \"linux\")]\nfn a() {}\n",
        "#[cfg(not(any(target_os = \"linux\", target_family = \"unix\")))]\nfn a() {}\n",
        "#[cfg(any(target_arch = \"x86_64\", target_env = \"musl\"))]\nfn a() {}\n",
        "fn a() {\n    #[cfg(unix)]\n    b();\n}\n",
        "// #[cfg(clippy)] cfg!(clippy)\nconst A: &str = \"#[cfg(clippy)] cfg_attr\";\n",
        "fn a(config: u8, is_cfg: u8) {}\n",
    ])
    .ok();
    each_is_broken(&[
        "#[cfg(clippy)]\nfn a() {}\n",
        "#[cfg(not(clippy))]\nfn a() {}\n",
        "#[cfg(panic = \"abort\")]\nfn a() {}\n",
        "#[cfg(debug_assertions)]\nfn a() {}\n",
        "#[cfg(coverage)]\nfn a() {}\n",
        "#[cfg(not(miri))]\nfn a() {}\n",
        "#[cfg(feature = \"test\")]\nfn a() {}\n",
        "#[cfg(target_feature = \"avx2\")]\nfn a() {}\n",
        "#[cfg(target_pointer_width = \"64\")]\nfn a() {}\n",
        "#[cfg(target_vendor = \"apple\")]\nfn a() {}\n",
        "#[cfg(false)]\nfn a() {}\n",
        "#![cfg(true)]\nfn a() {}\n",
        "#[r#cfg(clippy)]\nfn a() {}\n",
        "#[cfg(any(unix, clippy))]\nfn a() {}\n",
        "#[cfg(not(any(unix, panic = \"abort\")))]\nfn a() {}\n",
        // Some of these are true nowhere, and nobody could tell without trying them all.
        "#[cfg(any())]\nfn a() {}\n",
        "#[cfg(any(unix, any()))]\nfn a() {}\n",
        "#[cfg(all(unix, windows))]\nfn a() {}\n",
        "#[cfg(all(unix))]\nfn a() {}\n",
        "#[cfg(not(any( )))]\nfn a() {}\n",
        "#[cfg_attr(unix, allow(unused))]\nfn a() {}\n",
        "#[cfg_attr(clippy, allow(clippy::all))]\nfn a() {}\n",
        "#[cfg_attr(unix, cfg(clippy))]\nfn a() {}\n",
        "fn a() -> bool {\n    cfg!(unix)\n}\n",
        "fn a() -> bool {\n    core::cfg![panic = \"abort\"]\n}\n",
        "cfg_select! {\n    unix => {\n        fn a() {}\n    }\n    _ => {}\n}\n",
        // A macro puts these together.
        "macro_rules! m {\n    ($a:meta) => {\n        #[$a]\n        fn a() {}\n    };\n}\nm!(cfg(clippy));\n",
        "macro_rules! m {\n    ($a:ident $b:tt) => {\n        #[$a $b]\n        fn a() {}\n    };\n}\nm!(cfg (clippy));\n",
        "use core::cfg as is;\nfn a() -> bool {\n    is!(clippy)\n}\n",
        // One that's fine doesn't help the next one.
        "#[cfg(unix)]\n#[cfg(clippy)]\nfn a() {}\n",
        "#![cfg(test)]\nmod tests;\n",
        "#[cfg(test)]\nmod tests {}\n",
        "#[cfg(test, )]\nmod tests;\n",
    ]);
}

/// The macro can take it from anywhere in the call and put it into an attribute.
#[test]
fn a_cfg_somewhere_in_the_call_of_a_macro_counts() {
    with_each(&["made!(x cfg(unix));\n", "made!(1#cfg(unix));\n"]).ok();
    for call in [
        "made!(cfg(test));",
        "made!(x cfg(test));",
        "made!(1#cfg(test));",
    ] {
        println!("{call}");
        let ran = with("src/lib.rs", &format!("\n{call}\n"));
        ran.broken(&["src/lib.rs"]);
        let lines = ran.lines();
        if lines.len() != 1 || !names_line(lines[0], "src/lib.rs", 2) {
            ran.fail("it should report only line 2");
        }
    }
}

/// It takes a whole `impl` out of the coverage.
#[test]
fn code_that_says_a_macro_made_it_is_reported() {
    let texts = [
        "#[automatically_derived]\nimpl A {}\n",
        "#[r#automatically_derived]\nimpl A {}\n",
        "# [ automatically_derived ]\nimpl A {}\n",
        "#[allow(unused)]\n#[automatically_derived]\nimpl A {}\n",
        "mod a {\n    fn b() {\n        #[automatically_derived]\n        impl A {}\n    }\n}\n",
        "other! {\n    #[automatically_derived]\n    impl A {}\n}\n",
        // A macro puts these together.
        "macro_rules! m {\n    () => {\n        #[automatically_derived]\n        impl A {}\n    };\n}\nm!();\n",
        "macro_rules! m {\n    ($a:meta) => {\n        #[$a]\n        impl A {}\n    };\n}\nm!(automatically_derived);\n",
        "macro_rules! m {\n    ($a:ident) => {\n        #[$a]\n        impl A {}\n    };\n}\nm!(r#automatically_derived);\n",
    ];
    each_is_broken(&texts);
    for text in texts {
        let ran = with("src/lib.rs", text);
        let number = 1 + text[..text.find("automatically").unwrap()]
            .matches('\n')
            .count();
        let lines = ran.lines();
        if lines.len() != 1 || !names_line(lines[0], "src/lib.rs", number) {
            ran.fail(&format!("it should report only line {number} of\n{text}"));
        }
    }
}

/// In a file for tests nothing is hidden by them, because `rules tests` looks for every test.
#[test]
fn a_file_for_tests_can_depend_on_more() {
    let more = "#[automatically_derived]\nimpl A {}\n#[cfg(clippy)]\nfn a() {}\n#[cfg_attr(clippy, allow(unused))]\nfn b() -> bool {\n    cfg!(panic = \"abort\")\n}\n";
    with("tests/x.rs", &format!("{TEST}{more}")).ok();
}

/// The number stands before the message, one line for each.
#[test]
fn each_cfg_is_reported_once_and_with_its_line() {
    let text = "\n#[cfg(clippy)]\nfn a() {}\n\n#[cfg_attr(test, a)]\nfn b() -> bool {\n    cfg!(test)\n}\n";
    let ran = with("src/lib.rs", text);
    ran.broken(&["src/lib.rs"]);
    let lines = ran.lines();
    assert_eq!(lines.len(), 3, "{}", ran.text);
    for (line, number) in lines.iter().zip([2, 5, 7]) {
        assert!(names_line(line, "src/lib.rs", number), "{line}");
    }
}

/// With the attribute alone the file of tests is there, but it's another one that's compiled.
#[test]
fn a_second_attribute_that_names_a_test_is_reported_too() {
    with(
        "src/lib.rs",
        "#[cfg(test)]\n#[cfg(not(test))]\nmod tests;\n",
    )
    .broken(&["src/lib.rs"]);
    with(
        "src/lib.rs",
        "#[cfg(not(test))]\n#[cfg(test)]\nmod tests;\n",
    )
    .broken(&["src/lib.rs"]);
}

#[test]
fn the_same_words_somewhere_else_are_fine() {
    with_each(&[
        "#[doc = \"#[test]\"]\nfn a() {}\n",
        "#[testing]\n#[test_case(1)]\n#[untested]\nfn a() {}\n",
        "#[allow(clippy::ignored_unit_patterns)]\nfn a() {}\n",
        "// #[test]\n/* #[ignore] */\n/// #[test] and #[automatically_derived]\nfn a() {}\n",
        "const A: &str = \"#[automatically_derived]\";\n",
        "const A: &str = \"#[test] cfg!(test) include!(1)\";\n",
        "const A: &str = r#\"\n#[test]\n\"#;\n",
        "fn test() {}\nfn ignore() {\n    let bench = [test];\n    should_panic(ignore, bench);\n}\n",
        "mod test;\nmod tests;\n",
        "fn a(b: u8) {\n    if b != 1 {\n        test(b);\n    }\n}\n",
        "macro_rules! m {\n    ($a:expr) => {\n        [test, $a]\n    };\n}\n",
    ])
    .ok();
}

// Macros.

#[test]
fn a_block_of_properties_belongs_in_the_files_for_tests() {
    each_is_broken(&[
        "proptest! {\n    fn holds(a in 0..9u8) {}\n}\n",
        "proptest::proptest! {\n    fn holds(a in 0..9u8) {}\n}\n",
        "proptest!(|(a in 0..9u8)| {});\n",
        "r#proptest ! [];\n",
        "mod a {\n    other! { proptest! {} }\n}\n",
    ]);
    with(
        "src/lib.rs",
        "mod proptest {\n    fn holds() {}\n}\nuse proptest::prelude::*;\n",
    )
    .ok();
}

/// Every macro that Rust 1.101 brings along by itself, and the one for properties.
const NAMES: &str = "assert assert_eq assert_ne cfg cfg_select column compile_error concat dbg \
    debug_assert debug_assert_eq debug_assert_ne env eprint eprintln file format format_args \
    include include_bytes include_str is_x86_feature_detected line matches module_path option_env \
    panic print println proptest stringify thread_local todo try unimplemented unreachable vec \
    write writeln";

/// A macro in the source with the name of one that a test uses takes its place in all the tests of
/// the crate.
#[test]
fn a_macro_can_not_take_the_name_of_one_from_rust() {
    for made in [
        "macro_rules! NAME {\n    ($($t:tt)*) => {};\n}\n",
        "macro_rules! r#NAME { ($($t:tt)*) => {} }\n",
        "#[macro_export]\nmacro_rules ! NAME ( ($($t:tt)*) => {} );\n",
        "mod a {\n    fn b() {\n        macro_rules! NAME { () => {} }\n    }\n}\n",
        "other! {\n    macro_rules! NAME { () => {} }\n}\n",
        "use nothing as NAME;\n",
        "pub(crate) use crate::a::nothing as NAME;\n",
        "use a::{b, c::{nothing as NAME}, d};\n",
        "use a::nothing as r#NAME;\n",
    ] {
        println!("{made}");
        // All names in one file, and each has to be reported with its own line.
        let texts = NAMES
            .split_whitespace()
            .map(|name| made.replace("NAME", name));
        let text: String = texts.collect();
        each_made_name_is_reported(&text);
    }
}

/// Every line that makes a macro, or gives something its name, is reported.
#[track_caller]
fn each_made_name_is_reported(text: &str) {
    let ran = with("src/lib.rs", text);
    ran.broken(&["src/lib.rs"]);
    for (at, line) in text.lines().enumerate() {
        let is_made = line.contains("macro_rules") || line.contains(" as ");
        let mut lines = ran.lines().into_iter();
        if is_made && !lines.any(|found| names_line(found, "src/lib.rs", at + 1)) {
            ran.fail(&format!("line {} should be reported: {line}", at + 1));
        }
    }
}

/// Asks the compiler which macros there are, so no name is forgotten. Its documentation has every
/// macro of the standard library, and then each one is called without a `use`.
#[test]
fn no_macro_of_this_compiler_is_forgotten() {
    let repo = Repo::new();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let run = |tool: &str, text: &str, more: &[&str]| {
        repo.write("a.rs", text);
        let output = Command::new(Path::new(&cargo).with_file_name(tool))
            .args(["a.rs", "--crate-type=lib", "--edition=2024", "-o", "out"])
            .args(more)
            .current_dir(repo.dir())
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr).to_string();
        (output.status.success(), errors)
    };
    let all = "pub mod a {\n    #[doc(inline)]\n    pub use ::std::*;\n}\npub mod b {\n    #[doc(inline)]\n    pub use ::core::*;\n}\n";
    let (fine, errors) = run("rustdoc", all, &[]);
    assert!(fine, "{errors}");
    let mut names = BTreeSet::new();
    for module in ["a", "b"] {
        for entry in std::fs::read_dir(repo.dir().join("out/a").join(module)).unwrap() {
            let file = entry.unwrap().file_name().into_string().unwrap();
            let name = file
                .strip_prefix("macro.")
                .and_then(|file| file.strip_suffix(".html"));
            names.extend(name.filter(|name| !name.ends_with('!')).map(String::from));
        }
    }
    names.retain(|name| {
        let call = format!("fn a() {{ r#{name}!(); }}\n");
        let (_, errors) = run("rustc", &call, &["--emit=metadata"]);
        // It needs a `use`, or only the makers of Rust can use it.
        !errors.contains("cannot find macro") && !errors.contains("E0658")
    });
    let found: Vec<&str> = names.iter().map(String::as_str).collect();
    println!("{found:?}");
    assert!(found.contains(&"assert_eq") && found.contains(&"vec"));
    let made = |name| format!("macro_rules! {name} {{ () => {{}} }}\n");
    each_made_name_is_reported(&found.into_iter().map(made).collect::<String>());
}

#[test]
fn macros_with_other_names_are_fine() {
    with_each(&[
        "macro_rules! assert_same {\n    ($a:expr, $b:expr) => {\n        assert_eq!($a, $b)\n    };\n}\n",
        "macro_rules! my_panic { () => { panic!() } }\n",
        "use a::assert_eq as same;\nuse b as assert_equal;\n",
        "fn matches(a: u8) -> bool {\n    assert!(a > 1);\n    a as usize == 1 && matches!(a, 1)\n}\n",
        "fn panic() {\n    let assert = 1;\n    panic!(\"{assert}\");\n}\n",
        "// macro_rules! assert { () => {} }\n",
    ])
    .ok();
}

// The files for tests.

/// They're guarded as a whole, so they may have all of that.
#[test]
fn files_for_tests_may_have_all_of_it() {
    let text = "#![cfg(test)]\n#[cfg(unix)]\nfn helper() -> bool {\n    cfg!(test)\n}\nmacro_rules! assert_eq {\n    ($a:expr, $b:expr) => {};\n}\nuse a::b as matches;\n#[test]\n#[should_panic]\nfn adds() {}\nproptest! {\n    fn holds(a in 0..9u8) {}\n}\n#[cfg(test)]\nmod tests {}\ncfg_select! {\n    test => {}\n    _ => {}\n}\n";
    for (path, program, before) in [
        ("tests/x.rs", "tests/x.rs", ""),
        ("src/tests.rs", "unittests src/lib.rs", "tests::"),
        ("src/a/tests/mod.rs", "unittests src/lib.rs", "a::tests::"),
    ] {
        println!("{path}");
        let names = ["adds - should panic", "holds"].map(|name| format!("{before}{name}"));
        let names = names.each_ref().map(String::as_str);
        let repo = Repo::ran(&[(path, text)], &[(program, &names)]);
        if path.starts_with("src/") {
            repo.lead_to("src/lib.rs", path);
        }
        repo.tests(&[]).ok();
    }
}

/// Every other Rust file counts, wherever it is.
#[test]
fn every_other_rust_file_counts() {
    let paths = [
        "build.rs",
        "examples/a.rs",
        "benches/a.rs",
        "src/bin/a.rs",
        "src/test.rs",
        "src/mytests/a.rs",
        "src/tests_too.rs",
        "deep/er/a.rs",
    ];
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    for path in paths {
        repo.write(path, TEST);
    }
    repo.write("src/a.txt", TEST);
    repo.tests(&[]).broken(&paths);
    // A line in the settings doesn't help.
    repo.write("rules.conf", &format!("{TESTS}ignored src/test.rs::adds\n"));
    let ran = repo.tests(&[]);
    ran.broken(&[&paths[..], &["src/test.rs::adds"]].concat());
}

// Names that a Mac takes for others.

/// Every sign outside ASCII that becomes plain letters, in the name of a folder, of a file, and in
/// the ending. For `mod a_tests;` a Mac opens the first one, and the coverage leaves it out.
#[test]
fn a_rust_file_with_a_sign_that_stands_for_plain_letters_is_refused() {
    let mut paths: Vec<String> = [
        "src/a_te\u{fb06}s.rs",
        "src/example\u{17f}/a.rs",
        "src/a.r\u{17f}",
        "src/b.R\u{17f}",
        "src/stra\u{df}e.RS",
        "\u{fb01}rst/src/a.rs",
        "benche\u{17f}/a.rs",
        "buil\u{fb02}y.rs",
        // It's no excuse that the file is for tests.
        "tests/\u{fb01}rst.rs",
        "tests/deep\u{212a}/a.rs",
    ]
    .map(String::from)
    .to_vec();
    for (at, sign) in [
        '\u{17f}', '\u{212a}', '\u{df}', '\u{1e9e}', '\u{131}', '\u{fb00}', '\u{fb01}', '\u{fb02}',
        '\u{fb03}', '\u{fb04}', '\u{fb05}', '\u{fb06}',
    ]
    .into_iter()
    .enumerate()
    {
        paths.push(format!("src/a{at}/x{sign}y.rs"));
        paths.push(format!("src/b{at}/{sign}/a.rs"));
    }
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    for path in &paths {
        repo.write(path, "pub fn a() {}\n");
    }
    let names: Vec<&str> = paths.iter().map(String::as_str).collect();
    repo.tests(&[]).broken(&names);
    repo.commit();
    repo.tests(&[]).broken(&names);
    // Each of them is enough.
    for path in &paths {
        repo.remove(path);
    }
    repo.tests(&[]).ok();
    for path in &paths[..3] {
        repo.write(path, "pub fn a() {}\n");
        repo.tests(&[]).broken(&[path]);
        repo.remove(path);
    }
}

#[test]
fn other_signs_and_other_files_may_have_any_name() {
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    repo.write("src/lib.rs", "mod \u{e9};\n");
    for path in [
        "src/\u{e9}.rs",
        "src/\u{c9}t\u{e9}/\u{fc}ber.rs",
        "src/\u{3b1}/\u{434}\u{430}.rs",
        "src/\u{6771}\u{4eac}.rs",
        "tests/\u{f1}.rs",
    ] {
        repo.write(path, "pub fn a() {}\n");
    }
    // These aren't Rust code.
    for path in [
        "docs/\u{fb01}rst.txt",
        "docs/stra\u{df}e/a.md",
        "src/a.r\u{17f}x",
        "src/\u{17f}rs",
        "src/a.rs.\u{17f}",
    ] {
        repo.write(path, TEST);
    }
    repo.tests(&[]).ok();
}

/// A Mac opens these for `mod a;`, so they are read like any other.
#[test]
fn an_ending_in_other_letters_is_rust_code_too() {
    let texts = [
        TEST,
        "#[cfg(debug_assertions)]\nfn a() {}\n",
        "#[path = \"b.txt\"]\nmod b;\n",
        "const A: &str = include_str!(\"../../a.txt\");\n",
        "macro_rules! assert {\n    () => {};\n}\n",
    ];
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    let mut paths = Vec::new();
    for ending in ["RS", "Rs", "rS"] {
        for text in texts {
            let path = format!("src/n{}.{ending}", paths.len());
            repo.write(&path, text);
            paths.push(path);
        }
    }
    let names: Vec<&str> = paths.iter().map(String::as_str).collect();
    repo.tests(&[]).broken(&names);
    // In a file for tests, a test has to run.
    for path in &paths {
        repo.remove(path);
    }
    repo.write("src/fine.RS", "pub fn a() {}\n");
    repo.tests(&[]).ok();
    repo.write("tests/y.RS", "#[test]\nfn lost() {}\n");
    repo.tests(&[]).broken(&["tests/y.RS::lost"]);
}

/// Nobody reads these folders here, whatever their names are.
#[test]
fn such_files_of_somebody_else_are_left_out() {
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    let paths = [
        "studio/src/a_te\u{fb06}s.rs",
        "studio/example\u{17f}/a.rs",
        "studio/a.r\u{17f}",
        "studio/b.RS",
        "o\u{fb03}ce/src/a.rs",
        "vendor/near/src/a_te\u{fb06}s.rs",
        "vendor/near/a.r\u{17f}",
        "vendor/near/b.RS",
        "vendor/\u{fb02}ow/src/a.rs",
    ];
    for path in paths {
        repo.write(path, TEST);
    }
    repo.tests(&[]).broken(&paths);
    let lines = "outside studio\noutside o\u{fb03}ce\n\
                 path_dependency near vendor/near MIT\npath_dependency flow vendor/\u{fb02}ow MIT\n";
    repo.write("rules.conf", &format!("{TESTS}{lines}"));
    repo.tests(&[]).ok();
}

#[test]
fn each_line_says_where_it_is() {
    let text = "// one\n#[test]\nfn a() {}\n\nproptest! {}\nfn b() -> bool { cfg!(test) }\nmacro_rules! assert { () => {} }\nuse a as panic;\n#[path = \"b.rs\"]\nmod c;\ninclude!(\"d.rs\");\n";
    let ran = with("src/lib.rs", text);
    ran.broken(&["src/lib.rs"]);
    for number in [2, 5, 6, 7, 8, 9, 11] {
        if !ran
            .lines()
            .iter()
            .any(|line| names_line(line, "src/lib.rs", number))
        {
            ran.fail(&format!("something is wrong in line {number}"));
        }
    }
    if ran.lines().len() != 7 {
        ran.fail("seven things are wrong, so it should print seven lines");
    }
}

// What no file may have.

/// With these, a module is another file than the one with its name.
#[test]
fn no_file_may_send_the_compiler_to_another_file() {
    let texts = [
        "#[path = \"tests.in\"]\nmod tests;\n",
        "#[path=\"b.rs\"] mod a;\n",
        "#[r#path = \"b.rs\"]\nmod a;\n",
        "#[cfg_attr(all(), path = \"b.rs\")]\nmod a;\n",
        "mod a {\n    #[path = \"b.rs\"]\n    mod c;\n}\n",
        "other! {\n    #[path = \"b.rs\"]\n    mod c;\n}\n",
        "include!(\"tests.in\");\n",
        "std::include!(\"tests.in\");\n",
        "fn a() {\n    include ! { \"b.rs\" }\n}\n",
        "r#include!(\"b.rs\");\n",
        "macro_rules! m {\n    () => {\n        include!(\"b.rs\");\n    };\n}\n",
    ];
    each_is_broken(&texts);
    // Files for tests are no exception.
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    let mut names = Vec::new();
    for (number, text) in texts.iter().enumerate() {
        names.push(format!("tests/common/n{number}.rs"));
        repo.write(&names[number], text);
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    repo.tests(&[]).broken(&names);
}

/// Nobody can say what such an attribute is without knowing how the crate is built, so a test
/// could be there in the file and not in the program, or be ignored in only one of them.
#[test]
fn no_file_may_have_a_test_that_is_only_sometimes_one() {
    let texts = [
        "#[cfg_attr(unix, test)]\nfn adds() {}\n",
        "#[cfg_attr(unix, core::prelude::v1::test)]\nfn adds() {}\n",
        "#[cfg_attr(unix, tokio::test)]\nasync fn adds() {}\n",
        "#[test]\n#[cfg_attr(unix, ignore)]\nfn adds() {}\n",
        "#[cfg_attr(unix, ignore = \"slow\")]\n#[test]\nfn adds() {}\n",
        "#[test]\n#[cfg_attr(unix, allow(unused), r#ignore)]\nfn adds() {}\n",
        "#[test]\n#[r#cfg_attr(unix, ignore)]\nfn adds() {}\n",
        "#[test]\n#[cfg_attr(unix, cfg_attr(windows, ignore))]\nfn adds() {}\n",
        "#[test]\nfn adds() {}\nmacro_rules! m {\n    ($n:ident) => {\n        #[cfg_attr(unix, test)]\n        fn $n() {}\n    };\n}\n",
        "proptest! {\n    #[cfg_attr(unix, ignore)]\n    fn adds(a in 0..9u8) {}\n}\n",
    ];
    each_is_broken(&texts);
    // Files for tests are no exception. Each one is a program here, and its test ran.
    let paths: Vec<String> = (0..texts.len())
        .map(|at| format!("tests/n{at}.rs"))
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let programs: Vec<(&str, &[&str])> = paths.iter().map(|path| (*path, &["adds"][..])).collect();
    let files: Vec<(&str, &str)> = paths.iter().copied().zip(texts).collect();
    let ran = Repo::ran(&files, &programs).tests(&[]);
    ran.broken(&paths);
    for (path, text) in files {
        let number = 1 + text[..text.find("cfg_attr").unwrap()].matches('\n').count();
        if !ran
            .lines()
            .iter()
            .any(|line| names_line(line, path, number))
        {
            ran.fail(&format!("something is wrong in line {number} of {path}"));
        }
    }
    // Another attribute that's only sometimes there is fine.
    let fine = "#[test]\n#[cfg_attr(unix, allow(unused))]\n#[cfg_attr(feature = \"test\", allow(dead_code))]\nfn adds() {}\n";
    with("tests/common/mod.rs", &fine.replace("#[test]\n", "")).ok();
    Repo::ran(&[("tests/x.rs", fine)], &[("tests/x.rs", &["adds"])])
        .tests(&[])
        .ok();
}

/// Coverage leaves these files out, so nobody would hear of code in them without a test.
#[test]
fn a_file_in_src_with_a_name_that_coverage_leaves_out_is_refused() {
    for path in [
        "src/write_tests.rs",
        "src/deep/er/write-tests.rs",
        "crates/a/src/_tests.rs",
        "crates/a/src/bin/-tests.rs",
        // The folder for tests has to be in the `src`, and not the other way round.
        "a/tests/src/b_tests.rs",
    ] {
        println!("{path}");
        for text in ["", "fn a() {}\n"] {
            with(path, text).broken(&[path]);
        }
    }
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    for path in [
        "src/latests.rs",
        "src/write_test.rs",
        "src/write_tests_a.rs",
        "src/write_tests/a.rs",
        "src/write_tests.txt",
        "tests/common/write_tests.rs",
        "tools/write_tests.rs",
    ] {
        repo.write(path, "");
    }
    repo.tests(&[]).ok();
}

/// A folder for tests isn't measured anyway.
#[test]
fn a_file_in_a_folder_for_tests_may_have_such_a_name() {
    for path in [
        "src/tests/write_tests.rs",
        "src/deep/tests/write_tests.rs",
        "src/deep/tests/er/write_tests.rs",
    ] {
        println!("{path}");
        let files = [("tests/x.rs", TEST), (path, "")];
        let repo = Repo::ran(&files, &[("tests/x.rs", &["adds"])]);
        repo.lead_to("src/lib.rs", path);
        repo.tests(&[]).ok();
    }
}

/// These are only words, and none of them leads to a file.
#[test]
fn the_same_words_for_something_else_are_fine() {
    with_each(&[
        "fn path(include: u8) {\n    let path = include;\n    path != include;\n}\n",
        "#[doc = \"path\"]\nfn a() {\n    // include!(\"b.rs\")\n}\n",
        "fn a(include_str: u8, include_bytes: u8) -> bool {\n    include_str != include_bytes\n}\n",
        "// include_str!(concat!(\"a\"))\nconst A: &str = \"include_bytes!(A)\";\n",
        "fn include_str(a: &str) {\n    include_str(a);\n}\n",
    ])
    .ok();
}

// Files that code reads.

/// A repository with a file in each kind of place, and `studio` and `site` are folders of other
/// projects.
fn with_places() -> Repo {
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    repo.write(
        "rules.conf",
        &format!("{TESTS}outside studio\noutside site\n"),
    );
    for folder in [
        "",
        "src/",
        "src/deep/",
        "docs/",
        "studio/",
        "studio/deep/",
        "studio2/",
        "docs/studio/",
        "../",
    ] {
        repo.write(&format!("{folder}a.txt"), "one\n");
    }
    repo
}

/// Both macros, on each of these files, in `src` and in a file for tests.
fn read_by(path: &str, literals: &[&str]) -> (Repo, Vec<String>) {
    let repo = with_places();
    let mut names = Vec::new();
    for literal in literals {
        for name in ["include_str", "include_bytes"] {
            let file = path.replace('*', &names.len().to_string());
            let text = format!("const A: &[u8] = {name}!({literal});\n");
            println!("{file}: {text}");
            repo.write(&file, &text);
            names.push(file);
        }
    }
    (repo, names)
}

#[track_caller]
fn all_named(repo: &Repo, names: &[String]) {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    repo.tests(&[]).broken(&names);
}

/// The path begins in the folder of the file that has it.
#[test]
fn code_may_read_a_file_of_ours() {
    for (path, literals) in [
        (
            "src/n*.rs",
            &[
                "\"a.txt\"",
                "\"./a.txt\"",
                "\"deep/a.txt\"",
                "\"../a.txt\"",
                "\"../docs/a.txt\"",
                "\"deep/../../docs/a.txt\"",
                "r\"../docs/a.txt\"",
                "r#\"../docs/a.txt\"#",
                " \"a.txt\" ",
                "/* why */ \"a.txt\"",
                // These only look like the folders of the others.
                "\"../studio2/a.txt\"",
                "\"../docs/studio/a.txt\"",
            ][..],
        ),
        (
            "src/deep/n*.rs",
            &["\"a.txt\"", "\"../a.txt\"", "\"../../a.txt\""],
        ),
        ("tests/common/n*.rs", &["\"../../docs/a.txt\""]),
        ("n*.rs", &["\"a.txt\"", "\"docs/a.txt\""]),
    ] {
        read_by(path, literals).0.tests(&[]).ok();
    }
}

/// Nobody sees a change to one of the others, and it would change what we build.
#[test]
fn code_may_not_read_a_file_of_another_project() {
    for (path, literals) in [
        (
            "src/n*.rs",
            &[
                "\"../studio/a.txt\"",
                "\"../studio/deep/a.txt\"",
                "r\"../studio/a.txt\"",
                "r##\"../studio/a.txt\"##",
                "\"./../studio/a.txt\"",
                "\"..//studio/a.txt\"",
                "\"deep/../../studio/a.txt\"",
                "\"../docs/../studio/a.txt\"",
                // Other ways to write the same letters.
                "\"../\\x73tudio/a.txt\"",
                "\"../\\u{73}tudio/a.txt\"",
                "\"../stu\\\n    dio/a.txt\"",
            ][..],
        ),
        ("src/deep/n*.rs", &["\"../../studio/a.txt\""]),
        ("tests/common/n*.rs", &["\"../../studio/a.txt\""]),
        ("n*.rs", &["\"studio/a.txt\""]),
    ] {
        let (repo, names) = read_by(path, literals);
        all_named(&repo, &names);
        // It's the line that makes the difference, for what is written plainly.
        if !path.starts_with("src/n") {
            repo.write("rules.conf", TESTS);
            repo.tests(&[]).ok();
        }
    }
}

/// On a Mac, `Studio` is the same folder as `studio`. Elsewhere there's no such file.
#[test]
fn code_may_not_read_it_under_a_name_that_only_the_disk_knows() {
    let (repo, names) = read_by("src/n*.rs", &["\"../Studio/a.txt\"", "\"../STUDIO/a.txt\""]);
    if repo.dir().join("Studio/a.txt").exists() {
        all_named(&repo, &names);
    }
}

#[test]
fn code_may_not_read_a_file_outside_the_repository() {
    for (path, literals) in [
        (
            "src/n*.rs",
            &[
                "\"../../a.txt\"",
                "\"../../../a.txt\"",
                "r\"../../a.txt\"",
                "\"deep/../../../a.txt\"",
                "\"/etc/hosts\"",
                "r\"/etc/hosts\"",
            ][..],
        ),
        ("n*.rs", &["\"../a.txt\""]),
        ("tests/common/n*.rs", &["\"../../../a.txt\""]),
    ] {
        let (repo, names) = read_by(path, literals);
        all_named(&repo, &names);
    }
}

/// Every file there is critical, so nobody can change it unseen.
#[test]
fn code_may_read_a_file_of_a_crate_from_elsewhere() {
    let (repo, _) = read_by(
        "src/n*.rs",
        &["\"../docs/a.txt\"", "\"../docs/studio/a.txt\""],
    );
    repo.write(
        "rules.conf",
        &format!("{TESTS}path_dependency near docs MIT\n"),
    );
    repo.tests(&[]).ok();
}

/// Rust reads `a.b` here, and that one is ignored. The file with this very name is ours.
#[test]
fn a_name_with_an_escape_is_not_the_name_of_a_file() {
    let (repo, names) = read_by("src/n*.rs", &["\"a\\x2eb\""]);
    repo.write("src/a\\x2eb", "one\n");
    repo.write("src/a.b", "one\n");
    repo.write(".gitignore", "a.b\n");
    all_named(&repo, &names);
}

/// Nobody sees a change to it, and somebody else doesn't even have it.
#[test]
fn code_may_not_read_a_file_that_git_ignores() {
    let (repo, names) = read_by("src/n*.rs", &["\"made.txt\"", "\"../docs/made.txt\""]);
    repo.write("src/made.txt", "one\n");
    repo.write("docs/made.txt", "one\n");
    repo.tests(&[]).ok();
    repo.write(".gitignore", "made.txt\n");
    all_named(&repo, &names);
    // It's the same once the others are committed.
    repo.commit();
    assert_eq!(repo.git(&["ls-files", "*made.txt"]), "");
    all_named(&repo, &names);
}

/// The path names the link, and what's behind it can be another file tomorrow.
#[test]
fn code_may_not_read_through_a_link_even_to_a_file_of_ours() {
    let (repo, names) = read_by("src/n*.rs", &["\"link.txt\"", "\"../docs/link.txt\""]);
    repo.write("src/link.txt", "one\n");
    repo.write("docs/link.txt", "one\n");
    repo.tests(&[]).ok();
    repo.link("a.txt", "src/link.txt");
    repo.link("../src/a.txt", "docs/link.txt");
    all_named(&repo, &names);
    repo.commit();
    assert_eq!(repo.git(&["ls-files", "src/a.txt"]), "src/a.txt");
    all_named(&repo, &names);
}

/// Then nobody can tell which file it is without building it.
#[test]
fn the_file_that_code_reads_is_one_plain_text() {
    let (repo, names) = read_by(
        "src/n*.rs",
        &[
            "concat!(\"a\", \".txt\")",
            "concat!(\"a.txt\")",
            "env!(\"A\")",
            "concat!(env!(\"OUT_DIR\"), \"/a.txt\")",
            "std::env!(\"A\")",
            "stringify!(a.txt)",
            "NAME",
            "b\"a.txt\"",
            "br\"a.txt\"",
            "c\"a.txt\"",
            "'a'",
            "",
            "\"a.txt\" \"b\"",
            "\"a.txt\", \"b\"",
            "(\"a.txt\")",
            "{ \"a.txt\" }",
        ],
    );
    all_named(&repo, &names);
}

/// However it's written and wherever it stands, it's the same macro.
#[test]
fn every_way_to_call_it_is_seen() {
    let calls = [
        "const A: &str = std::include_str!(PATH);\n",
        "const A: &[u8] = ::core::include_bytes!(PATH);\n",
        "const A: &str = r#include_str!(PATH);\n",
        "const A: &str = include_str ! [ PATH ];\n",
        "const A: &[u8] = include_bytes! { PATH };\n",
        "const A: &str = include_str /* a */ !\n(\n    PATH\n);\n",
        "fn a() {\n    other!(1, include_str!(PATH));\n}\n",
        "fn a() {\n    vec![Some(include_bytes!(PATH))];\n}\n",
        "macro_rules! m {\n    () => {\n        include_str!(PATH)\n    };\n}\n",
        "#![doc = include_str!(PATH)]\n",
        "#[doc = include_str!(PATH)]\nfn a() {}\n",
        "mod a {\n    fn b() {\n        include_str!(PATH);\n    }\n}\n",
        // The first one is fine, and there's another.
        "const A: &str = include_str!(\"a.txt\");\nconst B: &str = include_str!(PATH);\n",
    ];
    for (path, fine) in [
        ("\"../docs/a.txt\"", true),
        ("\"../studio/a.txt\"", false),
        ("concat!(\"a.txt\")", false),
    ] {
        let repo = with_places();
        let mut names = Vec::new();
        for (number, call) in calls.iter().enumerate() {
            names.push(format!("src/n{number}.rs"));
            let text = call.replace("PATH", path);
            println!("{}: {text}", names[number]);
            repo.write(&names[number], &text);
        }
        if fine {
            repo.tests(&[]).ok();
        } else {
            all_named(&repo, &names);
        }
    }
    // What a macro gets could be any file.
    with(
        "src/lib.rs",
        "macro_rules! m {\n    ($a:literal) => {\n        include_str!($a)\n    };\n}\n",
    )
    .broken(&["src/lib.rs"]);
}

#[test]
fn it_says_in_which_line_the_other_file_is_read() {
    let repo = with_places();
    repo.write(
        "src/lib.rs",
        "// one\nconst A: &str = include_str!(\"a.txt\");\nconst B: &str = include_str!(\"../studio/a.txt\");\n",
    );
    let ran = repo.tests(&[]);
    ran.broken(&["src/lib.rs"]);
    if ran.lines().len() != 1 || !names_line(ran.lines()[0], "src/lib.rs", 3) {
        ran.fail("only line 3 is wrong");
    }
}

// Another name for one of these macros.

/// Every way to give this macro another name.
fn renamed(name: &str) -> Vec<String> {
    [
        "use core::NAME as is;\n",
        "use std::NAME as is;\n",
        "use ::core::r#NAME as is;\n",
        "use NAME as is;\n",
        "pub use core::NAME as is;\n",
        "pub(crate) use std::NAME as r#is;\n",
        "use core::NAME as _;\n",
        "use core::NAME /* a */ as\n    is;\n",
        "use core::{NAME as is};\n",
        "use core::{fmt, NAME as is, str};\n",
        "use {std::fmt as f, core::{self as c, str::{self}, r#NAME as is}};\n",
        "use std::{a::{b, c::{d as e, NAME as is}}, f};\n",
        "fn a() {\n    use core::NAME as is;\n}\n",
        "#[allow(unused)]\nuse core::NAME as is;\n",
        "macro_rules! m {\n    () => {\n        use core::NAME as is;\n    };\n}\n",
    ]
    .map(|text| text.replace("NAME", name))
    .into()
}

/// Under another name, nobody would see that a file is read or a part switched off.
#[test]
fn none_of_these_macros_may_get_another_name() {
    let mut texts = Vec::new();
    for name in ["include", "include_str", "include_bytes", "cfg"] {
        texts.extend(renamed(name));
    }
    texts.push("use core::{cfg as is, include_str as text};\n".into());
    texts.push("use core::{include_str, include_str as text};\n".into());
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    each_is_broken(&texts);
    let ran = with("src/lib.rs", "use a::b;\n\nuse core::include as is;\n");
    ran.broken(&["src/lib.rs"]);
    if ran.lines().len() != 1 || !names_line(ran.lines()[0], "src/lib.rs", 3) {
        ran.fail("only line 3 is wrong");
    }
}

/// `cfg` is free there, and the others aren't.
#[test]
fn in_a_file_for_tests_only_cfg_may_get_another_name() {
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    for (number, text) in renamed("cfg").iter().enumerate() {
        repo.write(&format!("tests/common/fine{number}.rs"), text);
    }
    repo.tests(&[]).ok();
    let mut names = Vec::new();
    for name in ["include", "include_str", "include_bytes"] {
        let both = format!("use core::{{cfg as is, {name} as text}};\n");
        for text in renamed(name).iter().chain([&both]) {
            names.push(format!("tests/common/n{}.rs", names.len()));
            println!("{}: {text}", names[names.len() - 1]);
            repo.write(&names[names.len() - 1], text);
        }
    }
    all_named(&repo, &names);
}

/// A cast has the same word in it, and so has a new name for something else.
#[test]
fn a_cast_and_a_new_name_for_something_else_are_fine() {
    let texts = [
        "fn a(cfg: u8) -> u64 {\n    cfg as u64\n}\n",
        "fn a(cfg: u8) -> S {\n    S { a: cfg as u64 }\n}\n",
        "fn a(cfg: u8) -> S {\n    S { b: 1, a: cfg as u64, c: { cfg as u8 } }\n}\n",
        "fn a(cfg: u8) {\n    b(cfg as u64, [cfg as u8; 2]);\n}\n",
        "fn a(include: u8, include_str: u8, include_bytes: u8) -> S {\n    S { a: include as u64, b: include_str as u64, c: include_bytes as u64 }\n}\n",
        // These stand in no `use` that gives a name.
        "fn a(cfg: u8) -> impl Sized + use<> {\n    cfg as u64\n}\n",
        "fn a() -> u64 {\n    b::cfg as u64\n}\n",
        "use a::{b, c};\nfn a(cfg: u8) -> u64 {\n    { cfg as u64 }\n}\n",
        "use a::cfg;\n",
        "use a::{cfg, b::cfg::C};\n",
        "use a::b as cfg_of;\n",
        "use a::{b as cfg_of, cfg_b as c};\n",
        "use a::cfg::b as c;\n",
        "use a::{cfg, b as c, cfg::{d as e}};\n",
        "use core::{include_str, include_bytes};\n",
        "// use core::include as is;\nconst A: &str = \"use core::cfg as is;\";\n",
    ];
    with_each(&texts).ok();
}

// The name `cfg`.

/// It's a good name for settings, and it switches nothing off here.
#[test]
fn a_parameter_a_field_or_a_variable_may_be_called_cfg() {
    with_each(&[
        "pub fn drive_store(seed: u64, cfg: StoreDriveConfig) -> u64 {\n    seed + cfg.steps + cfg.sizes[0]\n}\n",
        "struct A {\n    cfg: u8,\n}\nfn a(b: &A) -> u8 {\n    b.cfg\n}\n",
        "struct A {\n    pub(crate) cfg: Config,\n}\nfn a(cfg: Config) -> A {\n    A { cfg }\n}\n",
        "fn a() -> u8 {\n    let mut cfg = 1;\n    cfg += 1;\n    cfg\n}\n",
        // No other `=` or `(` is near it.
        "fn a(cfg: u8) -> bool { cfg != 3 }\n",
        "fn a(cfg: u8, b: u8) -> bool {\n    cfg != b && b != cfg && !(cfg == 3)\n}\n",
        "fn a(cfg: u8) {\n    b(cfg, &cfg);\n    c(|cfg| cfg.d);\n    e(1, cfg);\n}\n",
        "fn a(cfg: u8) {\n    assert_eq!(cfg, 1);\n    println!(\"{cfg}\");\n    vec![cfg; 2];\n}\n",
        "fn a(cfg: u8) -> u8 {\n    match cfg {\n        cfg if cfg > 1 => 2,\n        _ => 3,\n    }\n}\n",
        "use crate::cfg::Config;\nfn a(b: crate::cfg::Config) {}\n",
        "fn a(r#cfg: u8) -> u8 {\n    r#cfg\n}\n",
        // The attribute has ended.
        "struct A {\n    #[allow(unused)]\n    cfg: u8,\n    #[b([1], c = \"]\")] cfg2: u8,\n}\nfn a(#[allow(unused)] cfg: u8) {}\n",
        "#[doc = \"cfg\"]\nfn a(#[cfg(unix)] cfg: u8) {}\n",
    ])
    .ok();
}

/// There it could be the attribute or the macro, whatever stands before it or between.
#[test]
fn cfg_is_refused_wherever_it_could_switch_something_off() {
    each_is_broken(&[
        "#[a(cfg)]\nfn a() {}\n",
        "#[cfg]\nfn a() {}\n",
        "#[a(b, r#cfg, c)]\nfn a() {}\n",
        "#![a(cfg = \"b\")]\n",
        "#[a([1], cfg)]\nfn a() {}\n",
        "fn a(#[b(cfg)] cfg: u8) {}\n",
        "fn a(cfg: u8) -> bool {\n    cfg.b && cfg!(clippy)\n}\n",
        "fn a() -> bool {\n    cfg /* b */ ! /* c */ (clippy)\n}\n",
        "fn a() -> bool {\n    cfg\n    !\n    { clippy }\n}\n",
        "made!(x cfg\n(clippy));\n",
        "made!(x cfg /* b */ (clippy));\n",
        "made!(x r#cfg(clippy));\n",
        "made!(x cfg!(clippy));\n",
        // Only a word and a bracket, so it can't be told from the one in a macro.
        "fn a(b: &B) {\n    b.cfg();\n}\n",
        "fn cfg() {}\n",
    ]);
    // Files for tests may have any of them.
    let repo = Repo::ran(&[("tests/x.rs", TEST)], &[("tests/x.rs", &["adds"])]);
    repo.write(
        "tests/common/mod.rs",
        "#[a(cfg)]\nfn cfg(cfg: u8) -> bool {\n    cfg!(clippy)\n}\n",
    );
    repo.tests(&[]).ok();
}
