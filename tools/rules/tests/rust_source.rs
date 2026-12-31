//! How `rules tests` reads Rust: which tests a file has and what's only text.
//!
//! The Rust code in here is only text for the tests. The files it goes into are never compiled.

mod common;

use common::{Ran, Repo};

/// `rules tests` with this as `tests/x.rs`, and a run of that file with these results.
fn ran(text: &str, results: &[&str]) -> Ran {
    Repo::ran(&[("tests/x.rs", text)], &[("tests/x.rs", results)]).tests(&[])
}

/// Exactly these tests are in the text.
#[track_caller]
fn has(text: &str, names: &[&str]) {
    let full: Vec<String> = names
        .iter()
        .map(|name| format!("tests/x.rs::{name}"))
        .collect();
    let full: Vec<&str> = full.iter().map(String::as_str).collect();
    let none = ran(text, &["other"]);
    if names.is_empty() {
        none.ok();
    } else {
        none.broken(&full);
        ran(text, names).ok();
    }
}

// Code that isn't proper.

/// If something is still open, nobody can say what's code and what's only text.
#[test]
fn code_that_is_open_or_does_not_match_is_an_error() {
    let files = ["tests/x.rs", "src/lib.rs"];
    let repo = Repo::ran(&[(files[0], "")], &[("tests/y.rs", &["other"])]);
    for (what, open) in [
        ("round bracket", "fn a() { f(1; }"),
        ("curly bracket", "fn a() { if b { }"),
        ("closing bracket", "fn a() { } }"),
        ("closing bracket first", ") fn a() {}"),
        ("mismatched brackets", "fn a() { b(] }"),
        ("crossed brackets", "fn a() { b([1)]; }"),
        ("string", "const A: &str = \"open;\nfn a() {}"),
        ("string with an escaped end", "const A: &str = \"open\\\";"),
        ("raw string", "const A: &str = r\"open;"),
        (
            "raw string with too few marks",
            "const A: &str = r##\"open\"#;",
        ),
        ("raw byte string", "const A: &[u8] = br#\"open\";"),
        ("raw c string", "const A: &CStr = cr#\"open\";"),
        ("character at the end", "const A: char = '"),
        ("character of one letter at the end", "const A: char = 'a"),
        ("escaped character", "const A: char = '\\n;"),
        ("escaped quote", "const A: char = '\\'"),
        ("character of a bracket", "fn a() { let b = '{; }"),
        ("comment", "fn a() {} /* open"),
        ("comment in a comment", "fn a() {} /* /* */"),
        ("start of a comment", "fn a() {} /*/"),
    ] {
        println!("open: {what}");
        for path in files {
            repo.write(path, &format!("fn b() {{}}\n\n{open}"));
            repo.tests(&[]).wrong();
            repo.write(path, "");
        }
    }
    repo.tests(&[]).ok();
}

/// The file stops in the middle of a test, and the compiler wouldn't take it either.
#[test]
fn a_test_at_the_end_of_a_file_without_its_body_is_an_error() {
    for text in [
        "#[test] fn a()",
        "#[test]\nfn a",
        "fn b() {}\n#[test]\nfn a() -> u8\n",
    ] {
        println!("{text}");
        ran(text, &["a"]).wrong();
    }
    // Nothing is open here, and it's no test.
    has("fn a()", &[]);
    has("#[test]", &[]);
    has("#[test] fn", &[]);
}

#[test]
fn a_file_can_end_in_a_comment_without_a_line_break() {
    has("#[test]\nfn adds() {}\n// the end }", &["adds"]);
}

/// The mark isn't a part of the text, and `#!` right after it still begins a first line.
#[test]
fn a_file_can_begin_with_a_mark() {
    has("\u{feff}#[test]\nfn adds() {}\n", &["adds"]);
    has("\u{feff}#!/bin/sh '\n#[test]\nfn adds() {}\n", &["adds"]);
}

/// Rust skips such a line, whatever is in it. `rules` has to skip exactly the same.
#[test]
fn a_first_line_for_the_shell_is_skipped() {
    for first in [
        "#!/bin/sh /*",
        "#!/usr/bin/env -S sh -c 'x \"",
        "#! /bin/sh {",
        "#!",
        "#!/bin/sh #[path = \"b.rs\"]",
    ] {
        println!("{first}");
        has(
            &format!("{first}\n#[test]\nfn adds() {{}}\n// */\n"),
            &["adds"],
        );
        // Only the first line of the file is one.
        let ran = ran(&format!("\nfn a() {{}}\n{first} (\n"), &["other"]);
        if ran.code == 0 {
            ran.fail("the bracket in the third line is open");
        }
    }
}

/// `#![...]` in the first line is an attribute, also with spaces or a comment in it.
#[test]
fn an_attribute_in_the_first_line_is_not_skipped() {
    for first in [
        "#![allow(unused)]",
        "#! [allow(unused)]",
        "#!\n[allow(unused)]",
        "#! /* why */ [allow(unused)]",
        "#! // why\n[allow(unused)]",
    ] {
        println!("{first}");
        has(&format!("{first} #[test] fn adds() {{}}\n"), &["adds"]);
    }
}

// What's a test.

#[test]
fn the_attribute_of_a_test_can_be_written_in_other_ways() {
    for attribute in [
        "#[test]",
        "#[ test ]",
        "# [test]",
        "#[r#test]",
        "#[tokio::test]",
        "#[tokio :: test]",
        "#[::tokio::test]",
        "#[tokio::test(start_paused = true)]",
        "#[test /* } */]",
        "#[test]\n#[allow(unused)]\n// why\n#[should_panic(expected = \"}\")]",
        "/// Says why.\n#[doc(hidden)]\n#[test]",
    ] {
        println!("attribute: {attribute}");
        has(&format!("{attribute}\nasync fn adds() {{}}\n"), &["adds"]);
    }
    for attribute in [
        "#[testing]",
        "#[cfg(test)]",
        "#[other::test]",
        "#[doc = \"#[test]\"]",
        "#[test_case(1)]",
        "#[ignore]",
    ] {
        println!("attribute: {attribute}");
        has(&format!("{attribute}\nfn adds() {{}}\n"), &[]);
    }
}

/// Whatever stands between the attributes and `fn`, the attributes belong to the test.
#[test]
fn a_test_is_found_whatever_stands_before_its_name() {
    for words in [
        "pub",
        "async",
        "extern \"C\"",
        "extern",
        "pub extern \"C\"",
        "pub(crate) unsafe extern r#\"C\"#",
        "pub(in crate::a) async",
        "const",
        "default async",
        "unsafe",
        "safe",
        "// why\n",
    ] {
        println!("words: {words}");
        has(&format!("#[test]\n{words} fn adds() {{}}\n"), &["adds"]);
    }
}

/// The attribute of one function says nothing about the next.
#[test]
fn an_attribute_belongs_to_one_function() {
    has("#[test]\nfn adds() {}\nfn helper() {}\n", &["adds"]);
    has(
        "#[test]\nfn adds() {}\nstruct A {}\nfn helper() {}\n",
        &["adds"],
    );
    has("#[test]\nconst A: u8 = 1;\nfn helper() {}\n", &[]);
}

/// Rust takes these two invisible marks for spaces, although they aren't spaces anywhere else.
#[test]
fn invisible_marks_are_spaces() {
    for mark in ['\u{200e}', '\u{200f}'] {
        let text = format!("#[{mark}test{mark}]{mark}\nfn{mark}adds{mark}() {{}}\n");
        has(&text, &["adds"]);
    }
}

#[test]
fn a_name_can_have_letters_of_any_language() {
    has("#[test]\nfn zählt_größe() {}\n", &["zählt_größe"]);
    ran("#[test]\nfn zählt_größe() {}\n", &["zählt"]).broken(&["tests/x.rs::zählt_größe"]);
}

#[test]
fn a_name_ends_where_its_types_begin() {
    has(
        "#[test]\nfn adds<T>() {}\n#[test]\nfn takes <const N: usize>() {}\n",
        &["adds", "takes"],
    );
}

/// The `{` in the type isn't where the body begins, so nothing after it is outside of a module.
#[test]
fn braces_before_the_body_do_not_end_a_test() {
    for head in [
        "fn odd() -> Foo<{ 1 }>",
        "fn odd() -> Foo<Bar<{ 1 }>, { 2 + 2 }>",
        "fn odd<const N: usize, T: Fn() -> u8>() -> Foo<{ 1 }>",
        "fn odd() -> [u8; { 1 }]",
        "fn odd() -> unit! {}",
        "fn odd()\nwhere\n    Foo<{ 1 }>: Copy,\n    [u8; { 1 }]: Copy,\n",
    ] {
        println!("{head}");
        has(
            &format!("#[test]\n{head} {{}}\n#[test]\nfn next() {{}}\n"),
            &["odd", "next"],
        );
    }
}

/// `->` and `>>` in a head, and a comparison in a body.
#[test]
fn signs_in_code_do_not_hide_the_next_test() {
    has(
        "#[test]\nfn odd() -> impl Fn(u8) -> Foo<Bar<u8>> { a < b; c >> d; |e| -> u8 { e } }\n#[test]\nfn next() {}\n",
        &["odd", "next"],
    );
}

// Properties.

/// Inside `proptest!` every function is a test, with `#[test]` or without.
#[test]
fn every_function_right_inside_proptest_is_a_test() {
    let text = "proptest! {\n    #![proptest_config(ProptestConfig {\n        cases: 64, // not \")] }\"\n        ..ProptestConfig::default()\n    })]\n\n    /// Says why.\n    #[test]\n    fn marked(a in 0..9u8) {}\n\n    fn unmarked(b in prop::collection::vec({ 0..10u32 }, 0..4)) {}\n}\nfn helper() {}\n";
    has(text, &["marked", "unmarked"]);
    for (open, close) in [("{", "}"), ("(", ");"), ("[", "];")] {
        println!("brackets: {open} {close}");
        has(
            &format!(
                "proptest! {open}\n    #![allow(unused)]\n    fn holds(a in 0..9u8) {{}}\n{close}\n"
            ),
            &["holds"],
        );
    }
    has(
        "proptest::proptest! {\n    fn holds(a in 0..9u8) {}\n}\n",
        &["holds"],
    );
    has(
        "r#proptest! {\n    fn holds(a in 0..9u8) {}\n}\n",
        &["holds"],
    );
}

#[test]
fn a_function_inside_a_property_is_no_test_of_its_own() {
    has(
        "proptest! {\n    #[test]\n    fn holds(f in any::<fn(u8) -> u8>()) {\n        fn helper() {}\n        helper();\n    }\n}\n",
        &["holds"],
    );
}

/// This form has no functions of its own. It belongs to the test around it.
#[test]
fn proptest_with_a_closure_is_part_of_its_test() {
    has(
        "#[test]\nfn closes() {\n    proptest!(|(a in 0..9u8)| {\n        prop_assert!(a < 9);\n    });\n}\n",
        &["closes"],
    );
}

#[test]
fn functions_in_other_macros_are_tests_only_if_they_say_so() {
    has("other! {\n    fn adds() {}\n}\n", &[]);
    has("mod proptest {\n    fn adds() {}\n}\n", &[]);
    has(
        "other! {\n    (1)\n    #[test]\n    fn adds() {}\n}\n",
        &["adds"],
    );
}

/// Without `#` it's no attribute, only a word in brackets.
#[test]
fn a_word_in_brackets_makes_no_test() {
    let call = "made! { [test] fn more() {} }\n";
    has(call, &[]);
    has(&format!("{call}#[test]\nfn adds() {{}}\n"), &["adds"]);
}

// Macros that make tests.

/// Before the macro is used nobody knows the names.
#[test]
fn a_test_whose_name_a_macro_makes_is_left_out() {
    for head in [
        "#[test]\n        fn $name()",
        "#[test]\n        $v fn $name()",
        "#[test]\n        $(#[$m])*\n        fn $name()",
        "#[test]\n        fn [<$name _works>]()",
        "#[test]\n        fn [< adds_ $name >]()",
        "#[tokio::test]\n        async fn $name()",
    ] {
        println!("{head}");
        let text = format!(
            "macro_rules! make {{\n    ($name:ident) => {{\n        {head} {{}}\n    }};\n}}\nmake!(made);\n#[test]\nfn plain() {{}}\n"
        );
        has(&text, &["plain"]);
        ran(&text, &["plain", "made", "made_works", "adds_made"]).ok();
    }
    has("proptest! {\n    fn $name(a in 0..9u8) {}\n}\n", &[]);
}

/// It has a name, but it runs once for each call, and in the module that the macro makes.
#[test]
fn a_test_inside_macro_rules_is_left_out() {
    let text = "macro_rules! suite {\n    ($name:ident, $t:ty) => {\n        mod $name {\n            #[test]\n            fn begins_at_zero() {\n                assert_eq!(<$t>::MIN, 0);\n            }\n        }\n    };\n}\nsuite!(small, u8);\nsuite!(big, u64);\n#[test]\nfn plain() {}\n";
    has(text, &["plain"]);
    ran(
        text,
        &["plain", "small::begins_at_zero", "big::begins_at_zero"],
    )
    .ok();
    for (open, close) in [("{", "}"), ("(", ");"), ("[", "];")] {
        for made in [
            "() => { #[test] fn adds() {} };",
            "() => { mod a { #[tokio::test] async fn adds() {} } }",
            "() => {}; (a) => { proptest! { fn adds(a in 0..9u8) {} } };",
        ] {
            has(
                &format!("macro_rules! m {open} {made} {close}\nm!();\n"),
                &[],
            );
        }
    }
    // Only the macro itself, and not what comes after it or what it's called with.
    has(
        "macro_rules! m { ($i:item) => { $i } }\nm! { #[test] fn adds() {} }\n",
        &["adds"],
    );
}

/// The first line of this macro says what it takes. That's a pattern and no function.
#[test]
fn the_pattern_of_a_macro_is_no_test() {
    for pattern in [
        "(#[test] fn adds() {})",
        "(#[test] fn $name:ident)",
        "($(#[test] fn $name:ident() $body:block)*)",
        "($($(#[$meta:meta])* #[test] fn adds() {})*)",
        "{ $([ #[test] fn adds() {} ]),+ }",
        "[ first $(#[test] fn adds() {})? ]",
    ] {
        println!("{pattern}");
        for (open, close) in [("{", "}"), ("(", ");"), ("[", "];")] {
            has(
                &format!("macro_rules! m {open}\n    {pattern} => {{ 10 }};\n{close}\n"),
                &[],
            );
        }
        // It doesn't have to be the first one.
        has(
            &format!("macro_rules! m {{\n    () => {{}};\n    {pattern} => {{ 10 }};\n}}\n"),
            &[],
        );
    }
}

/// Only `macro_rules!` has patterns that aren't code. Everywhere else the test counts.
#[test]
fn brackets_before_an_arrow_hide_no_test_outside_of_a_macro() {
    for text in [
        "other! {\n    (#[test] fn adds() {}) => {}\n}\n",
        "other! { name {\n    { #[test] fn adds() {} } => {}\n} }\n",
        "macro_rules! m { () => {}; }\nother! { x y { (#[test] fn adds() {}) => {} } }\n",
    ] {
        println!("{text}");
        has(text, &["adds"]);
    }
}

// What only looks like code.

/// Pieces of code with a brace that isn't one. Each is one or more whole statements.
const TRICKS: [(&str, &str); 28] = [
    ("string", r#"let s = "X";"#),
    ("escaped_quote", r#"let s = "\"X";"#),
    ("escaped_backslash", r#"let s = "\\"; let t = "X\\";"#),
    ("string_over_lines", "let s = \"one\n    X \\\n    three\";"),
    (
        "comment_mark_in_string",
        r#"let s = "/* // "; let t = "X";"#,
    ),
    ("raw_string", r#"let s = r"\"; let t = r"X\";"#),
    ("raw_string_with_quotes", r##"let s = r#"a " X " b"#;"##),
    (
        "raw_string_with_more_marks",
        r###"let s = r##"a "# X "##;"###,
    ),
    ("byte_string", r#"let s = b"\"X";"#),
    ("raw_byte_string", r##"let s = br#"" X"#;"##),
    ("c_string", r#"let s = c"X";"#),
    ("char", "let c = 'X';"),
    ("byte_char", "let c = b'X';"),
    ("char_after_a_quote", r#"let c = ['"', 'X', '"'];"#),
    (
        "char_after_an_escaped_quote",
        r"let c = ['\'', 'X', '\\', 'X'];",
    ),
    ("line_comment", "// it's X \" and more\n    let a = 1;"),
    ("block_comment", "/* it's X \" */ let a = 1;"),
    ("nested_block_comment", "/* a /* b */ X */ let a = 1;"),
    (
        "lifetime",
        "fn f<'a>(x: &'a str) -> &'a str { x } let c = 'X'; let d = 'x';",
    ),
    ("raw_c_string", r#"let s = cr"\"; let t = cr"X\";"#),
    ("raw_c_string_with_quotes", r##"let s = cr#"a " X"#;"##),
    ("comment_that_starts_with_its_end", "/*/ X */ let a = 1;"),
    ("char_by_number", r"let c = '\u{41}'; let d = 'X';"),
    ("label", "'a: loop { break 'a; } let c = 'X';"),
    ("raw_name", "let r#fn = 1; let c = 'X';"),
    ("raw_lifetime", "fn f<'r#a>(x: &'r#a str) {} let c = 'X';"),
    ("letters_and_marks", "let größe = 'é'; let c = 'X';"),
    ("test_in_a_string", "let s = \"#[test] fn no() X\";"),
];

/// A brace taken for a real one would make the next test part of the module, or end the module too
/// early, and then its place would be another one.
#[test]
fn a_brace_that_is_only_text_moves_no_test() {
    let repo = Repo::ran(&[], &[]);
    for brace in ["{", "}"] {
        let mut programs = Vec::new();
        for (what, trick) in TRICKS {
            let trick = trick.replace('X', brace);
            let text = format!(
                "mod a {{\n    #[test]\n    fn tricky() {{\n    {trick}\n    }}\n    #[test]\n    fn inside() {{}}\n}}\n#[test]\nfn after() {{}}\n"
            );
            repo.write(&format!("tests/{what}.rs"), &text);
            programs.push(format!("tests/{what}.rs"));
        }
        let run = |names: &[&str]| {
            let programs: Vec<_> = programs.iter().map(|name| (name.as_str(), names)).collect();
            repo.write("ran.txt", &common::output(&programs));
            repo.tests(&[])
        };
        run(&["a::tricky", "a::inside", "after"]).ok();
        // And with each of them missing, every file is reported.
        for left in [
            ["a::inside", "after"],
            ["a::tricky", "after"],
            ["a::tricky", "a::inside"],
        ] {
            let ran = run(&left);
            assert_eq!(
                (ran.code, ran.lines().len()),
                (1, TRICKS.len()),
                "{}",
                ran.text
            );
        }
    }
}

/// Quotes, and letters that can begin a string, where they do nothing of the kind. Taken for the
/// begin of a string or a character, they would leave something open to the end of the file.
#[test]
fn a_quote_or_a_letter_that_opens_nothing_is_no_error() {
    let test = "#[test]\nfn adds() {}\n";
    for text in [
        r#"const A: char = '\"';"#,
        r#"const A: [char; 2] = ['\n','"'];"#,
        // A lifetime, and right after it a string with a quote in it.
        r#"made!('r"\"");"#,
        "fn a(c: char) -> char { if c=='a'{'b'}else{'c'} }",
        "fn a(r: u8) -> u8 { b(r) }",
        "fn a(b: u8, c: u8, br: u8, cr: u8) -> [u8; 4] { [f(b), f(c), f(br), f(cr)] }",
    ] {
        println!("{text}");
        has(&format!("{text}\n{test}"), &["adds"]);
        let files = [("src/lib.rs", text), ("tests/x.rs", test)];
        Repo::ran(&files, &[("tests/x.rs", &["adds"])])
            .tests(&[])
            .ok();
    }
}

/// The same characters are still in the file, but nothing runs them.
#[test]
fn a_test_inside_a_comment_or_a_string_is_no_test() {
    let test = "#[test]\nfn adds() {}\n";
    let lines: String = test.lines().map(|line| format!("// {line}\n")).collect();
    for text in [
        format!("/*\n{test}*/\n"),
        format!("/* /* */\n{test}*/\n"),
        format!("const OLD: &str = r#\"\n{test}\"#;\n"),
        format!("const OLD: &str = \"\n{test}\";\n"),
        lines,
    ] {
        println!("{text}");
        has(&text, &[]);
    }
}
