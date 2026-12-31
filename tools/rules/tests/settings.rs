//! `rules.conf`: which lines are allowed, and what a pattern matches.

mod common;

use common::{Ran, Repo, mentions};

/// A workspace with one crate, `alone`, in layer 1 and these lines after that.
fn with_lines(lines: &str) -> Repo {
    let repo = Repo::workspace(&format!("layer 1 alone\n{lines}\n"));
    repo.member("alone", "");
    repo.lock();
    repo
}

#[test]
fn every_kind_of_line_is_accepted() {
    let repo = with_lines(
        "licence MIT\n\
         licence Apache-2.0 WITH LLVM-exception\n\
         critical crates/dtl-lang/src/**\n\
         protected .github/**\n\
         tests **/tests/**\n\
         elsewhere tests/power.rs::cuts\n\
         ignored tests/slow.rs::a::sorts\n\
         outside studio",
    );
    repo.run(&["layers"]).ok();
    repo.run(&["dependencies"]).ok();
}

#[test]
fn comments_empty_lines_and_extra_spaces_are_fine() {
    with_lines("\n# a comment\n   # another, layer 0\n\n  licence   MIT  # why it's fine\n#\n")
        .run(&["layers"])
        .ok();
}

#[test]
fn a_line_that_is_commented_out_does_not_count() {
    let repo = Repo::workspace("# layer 1 alone\n");
    repo.member("alone", "");
    repo.lock();
    repo.run(&["layers"]).broken(&["alone"]);
}

#[test]
fn an_unknown_line_is_an_error() {
    for line in [
        "colour blue",
        "license MIT",
        "Licence MIT",
        "MIT",
        "layers 1 x",
    ] {
        println!("line: {line}");
        with_lines(line).run(&["layers"]).wrong();
    }
}

#[test]
fn an_incomplete_line_is_an_error() {
    for line in [
        "layer",
        "layer 1",
        "layer 1 # alone",
        "layer alone",
        "licence",
        "dependency",
        "dependency serde",
        "path_dependency",
        "path_dependency lsm-tree",
        "path_dependency lsm-tree vendor/lsm-tree",
        "critical",
        "protected",
        "tests",
        "elsewhere",
        "elsewhere # tests/a.rs::b",
        "ignored",
        "ignored # tests/a.rs::b",
    ] {
        println!("line: {line}");
        with_lines(line).run(&["layers"]).wrong();
    }
}

#[test]
fn a_layer_number_goes_from_1_up() {
    for number in ["0", "-1", "one", "1.5", "1st", "99999999999"] {
        println!("number: {number}");
        let repo = Repo::workspace(&format!("layer {number} alone\n"));
        repo.member("alone", "");
        repo.lock();
        repo.run(&["layers"]).wrong();
    }
}

/// Reading only the first word would leave the second one unprotected without a sound.
#[test]
fn a_second_pattern_or_licence_on_a_line_is_an_error() {
    for line in [
        "critical src/** docs/**",
        "protected src/** docs/**",
        "tests src/** docs/**",
        "licence MIT Apache-2.0",
        "elsewhere tests/a.rs::b tests/a.rs::c",
        "ignored tests/a.rs::b tests/a.rs::c",
    ] {
        println!("line: {line}");
        with_lines(line).run(&["layers"]).wrong();
    }
}

/// These look right and match nothing, or not what they seem to.
#[test]
fn a_pattern_that_can_not_work_is_an_error() {
    for pattern in [
        "src/**.rs",
        "src/",
        "/src",
        "./src",
        "a**b",
        "**a/b",
        "***",
        "a//b",
        "a/../b",
        "src/.",
        "/",
    ] {
        for kind in ["critical", "protected", "tests"] {
            println!("line: {kind} {pattern}");
            with_lines(&format!("{kind} {pattern}"))
                .run(&["layers"])
                .wrong();
        }
    }
}

#[test]
fn a_path_dependency_needs_a_clean_relative_folder() {
    for bad in [
        "/vendor/a",
        "vendor/a/",
        "./vendor/a",
        "vendor/./a",
        "vendor/../a",
        "..",
        "../..",
        "../a/..",
        "vendor/*",
        "vendor/**/a",
    ] {
        println!("path: {bad}");
        with_lines(&format!("path_dependency a {bad} MIT"))
            .run(&["layers"])
            .wrong();
    }
    for good in [
        "vendor/a",
        "vendor/deep/a",
        "../xraph-lang/crates/a",
        "../../../outside/a",
    ] {
        println!("path: {good}");
        with_lines(&format!("path_dependency a {good} MIT"))
            .run(&["layers"])
            .ok();
    }
}

#[test]
fn a_licence_line_names_one_licence() {
    for name in [
        "MIT OR Apache-2.0",
        "MIT/Apache-2.0",
        "(MIT)",
        "OR",
        "MIT WITH",
        "MIT WITH OR",
        "MIT WITH a b",
    ] {
        println!("licence: {name}");
        with_lines(&format!("licence {name}"))
            .run(&["layers"])
            .wrong();
    }
}

#[test]
fn a_bad_line_stops_every_command_that_reads_the_settings() {
    let repo = with_lines("colour blue");
    repo.git(&["init", "-q", "-b", "main"]);
    repo.write("ran.txt", &common::output(&[("tests/a.rs", &["adds"])]));
    let commit = repo.commit();
    repo.tests(&[]).wrong();
    repo.run(&["layers"]).wrong();
    repo.run(&["dependencies"]).wrong();
    repo.change(&commit).wrong();
}

#[test]
fn missing_settings_are_an_error() {
    let repo = with_lines("");
    repo.remove("rules.conf");
    repo.git(&["init", "-q", "-b", "main"]);
    let commit = repo.commit();
    repo.run(&["layers"]).wrong();
    repo.run(&["dependencies"]).wrong();
    repo.change(&commit).wrong();
}

/// Some editors put a mark at the start of a file. It's no text.
#[test]
fn the_mark_at_the_start_of_the_settings_is_no_text() {
    let repo = Repo::workspace("\u{feff}layer 1 alone\n");
    repo.member("alone", "");
    repo.lock();
    repo.run(&["layers"]).ok();
}

/// Adds `yes` and `no` to a repository where `pattern` is protected. Every file in `yes` has to
/// be reported, and none in `no`.
#[track_caller]
fn pattern(pattern: &str, yes: &[&str], no: &[&str]) {
    let repo = Repo::git_with(&[("rules.conf", "# nothing yet\n")]);
    let commit = repo.commit();
    repo.write("rules.conf", &format!("protected {pattern}\n"));
    for path in yes.iter().chain(no) {
        repo.write(path, "// text\n");
    }
    let ran: Ran = repo.change(&commit);
    for (paths, expected) in [(yes, true), (no, false)] {
        for path in paths {
            if ran.lines().iter().any(|line| mentions(line, path)) != expected {
                let verb = if expected { "should" } else { "shouldn't" };
                ran.fail(&format!("`{pattern}` {verb} match `{path}`"));
            }
        }
    }
    if yes.is_empty() {
        ran.ok();
    }
}

#[test]
fn a_plain_path_matches_only_that_file() {
    pattern(
        "docs/a.md",
        &["docs/a.md"],
        &[
            "docs/a.md.old",
            "docs/xa.md",
            "x/docs/a.md",
            "a.md",
            "docs/b.md",
        ],
    );
}

#[test]
fn a_dot_is_only_a_dot() {
    pattern("docs/a.md", &["docs/a.md"], &["docs/aXmd", "docs/a/md"]);
}

#[test]
fn one_star_stays_inside_a_folder() {
    pattern(
        "src/*.rs",
        &["src/a.rs", "src/b.c.rs"],
        &["src/x/a.rs", "a.rs", "src/a.rsx"],
    );
    pattern("*.rs", &["a.rs"], &["src/a.rs"]);
    pattern("src/*/a.rs", &["src/x/a.rs"], &["src/a.rs", "src/x/y/a.rs"]);
}

#[test]
fn one_star_can_stand_for_nothing_and_for_a_leading_dot() {
    pattern("src/a*.rs", &["src/a.rs", "src/ab.rs"], &["src/b.rs"]);
    pattern("src/*", &["src/.hidden", "src/a"], &["src/x/a"]);
}

#[test]
fn several_stars_in_a_name_try_every_place() {
    pattern(
        "*ab*.rs",
        &["ab.rs", "aab.rs", "xabyab.rs", "aabz.rs"],
        &["a.b.rs", "ab.rsx", "ba.rs"],
    );
}

#[test]
fn two_stars_at_the_front_match_any_folders_and_none() {
    pattern(
        "**/build.rs",
        &["build.rs", "a/build.rs", "a/b/c/build.rs"],
        &["rebuild.rs", "a/rebuild.rs", "build.rs.old"],
    );
}

#[test]
fn two_stars_in_the_middle_match_any_folders_and_none() {
    pattern(
        "a/**/z.rs",
        &["a/z.rs", "a/b/z.rs", "a/b/c/z.rs"],
        &["az.rs", "a/xz.rs", "b/a/z.rs", "z.rs"],
    );
}

#[test]
fn two_stars_at_the_end_match_everything_below() {
    pattern(
        ".github/**",
        &[".github/a.yml", ".github/workflows/b.yml", ".github/x/y/z"],
        &["xgithub/a.yml", "x/.github/a.yml", ".githubs/a.yml"],
    );
}

#[test]
fn two_stars_on_both_sides_find_a_folder_anywhere() {
    pattern(
        "**/tests/**",
        &[
            "tests/a.rs",
            "x/tests/a.rs",
            "x/y/tests/z/w/a.rs",
            "tests/tests/a.rs",
        ],
        &["mytests/a.rs", "tests.rs", "x/testsuite/a.rs", "x/tests.rs"],
    );
}

#[test]
fn nothing_else_in_a_pattern_is_special() {
    pattern("a?.txt", &["a?.txt"], &["ab.txt", "a.txt"]);
    pattern("[ab].txt", &["[ab].txt"], &["a.txt", "b.txt"]);
    pattern("{a,b}.txt", &["{a,b}.txt"], &["a.txt", "b.txt"]);
    pattern("a+(b)$.txt", &["a+(b)$.txt"], &["aab.txt", "ab.txt"]);
    pattern("!a.txt", &["!a.txt"], &["b.txt"]);
}
