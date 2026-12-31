//! `rules layers`

mod common;

use common::{Ran, Repo, mentions};

const TWO: &str = "layer 1 low\nlayer 2 high\n";

/// Crates `low` (1) and `high` (2), where `low` has these lines in its `Cargo.toml`.
fn low_has(toml: &str) -> Repo {
    let repo = Repo::workspace(TWO);
    repo.member("low", toml);
    repo.member("high", "");
    repo.lock();
    repo
}

#[track_caller]
fn low_uses_high(repo: &Repo) {
    let ran = repo.run(&["layers"]);
    if ran.code != 1 || ran.lines() != ["layers: low (1) uses high (2)"] {
        ran.fail("it should print only `layers: low (1) uses high (2)`, with code 1");
    }
}

#[test]
fn a_crate_may_use_its_own_layer_and_lower_ones() {
    let repo = Repo::workspace("layer 1 low low-too\nlayer 2 middle\nlayer 3 high\n");
    repo.member("low", "[dependencies]\nlow-too = { path = \"../low-too\" }");
    repo.member("low-too", "");
    repo.member(
        "middle",
        "[build-dependencies]\nlow = { path = \"../low\" }",
    );
    repo.member(
        "high",
        "[dependencies]\nlow = { path = \"../low\" }\n[dev-dependencies]\nmiddle = { path = \"../middle\" }",
    );
    repo.lock();
    repo.run(&["layers"]).ok();
}

#[test]
fn a_crate_may_not_use_a_higher_layer() {
    low_uses_high(&low_has("[dependencies]\nhigh = { path = \"../high\" }"));
}

#[test]
fn a_test_dependency_counts() {
    low_uses_high(&low_has(
        "[dev-dependencies]\nhigh = { path = \"../high\" }",
    ));
}

#[test]
fn a_build_dependency_counts() {
    low_uses_high(&low_has(
        "[build-dependencies]\nhigh = { path = \"../high\" }",
    ));
}

#[test]
fn a_dependency_for_another_system_counts() {
    for system in [
        "cfg(windows)",
        "cfg(target_os = \"linux\")",
        "wasm32-unknown-unknown",
    ] {
        println!("system: {system}");
        low_uses_high(&low_has(&format!(
            "[target.'{system}'.dependencies]\nhigh = {{ path = \"../high\" }}"
        )));
    }
}

#[test]
fn an_optional_dependency_counts() {
    low_uses_high(&low_has(
        "[dependencies]\nhigh = { path = \"../high\", optional = true }",
    ));
}

#[test]
fn a_dependency_under_another_name_counts() {
    low_uses_high(&low_has(
        "[dependencies]\nharmless = { path = \"../high\", package = \"high\" }",
    ));
}

/// `middle` breaks the rule. `low` only uses `middle`, which is allowed.
#[test]
fn only_the_crate_that_uses_it_directly_is_reported() {
    let repo = Repo::workspace("layer 1 low middle\nlayer 2 high\n");
    repo.member("low", "[dependencies]\nmiddle = { path = \"../middle\" }");
    repo.member("middle", "[dependencies]\nhigh = { path = \"../high\" }");
    repo.member("high", "");
    repo.lock();
    let ran = repo.run(&["layers"]);
    if ran.code != 1 || ran.lines() != ["layers: middle (1) uses high (2)"] {
        ran.fail("it should print only `layers: middle (1) uses high (2)`, with code 1");
    }
}

/// The next layer isn't the only one that's too high.
#[test]
fn a_crate_may_not_use_one_several_layers_up() {
    let repo = Repo::workspace("layer 1 low\nlayer 5 high\n");
    repo.member("low", "[dependencies]\nhigh = { path = \"../high\" }");
    repo.member("high", "");
    repo.lock();
    let ran = repo.run(&["layers"]);
    if ran.code != 1 || ran.lines() != ["layers: low (1) uses high (5)"] {
        ran.fail("it should print only `layers: low (1) uses high (5)`, with code 1");
    }
}

/// As text, "10" comes before "9".
#[test]
fn layers_are_compared_as_numbers() {
    let conf = "layer 9 nine\nlayer 10 ten\n";
    let right = Repo::workspace(conf);
    right.member("nine", "");
    right.member("ten", "[dependencies]\nnine = { path = \"../nine\" }");
    right.lock();
    right.run(&["layers"]).ok();

    let wrong = Repo::workspace(conf);
    wrong.member("nine", "[dependencies]\nten = { path = \"../ten\" }");
    wrong.member("ten", "");
    wrong.lock();
    let ran = wrong.run(&["layers"]);
    if ran.code != 1 || ran.lines() != ["layers: nine (9) uses ten (10)"] {
        ran.fail("it should print only `layers: nine (9) uses ten (10)`, with code 1");
    }
}

#[test]
fn a_crate_without_a_layer_is_reported() {
    let repo = Repo::workspace("layer 1 low\n");
    repo.member("low", "");
    repo.member("forgotten", "");
    repo.lock();
    repo.run(&["layers"]).broken(&["forgotten"]);
}

#[test]
fn a_crate_in_two_layers_is_reported() {
    let repo = Repo::workspace("layer 1 low twice\nlayer 2 high twice\n");
    repo.member("low", "");
    repo.member("high", "");
    repo.member("twice", "");
    repo.lock();
    repo.run(&["layers"]).broken(&["twice"]);
}

/// Each of these is put right in another way: with a new line, or with one less.
#[test]
fn it_says_whether_a_crate_is_in_no_layer_or_in_too_many() {
    let repo = Repo::workspace("layer 1 low twice\nlayer 2 twice long-gone\n");
    for name in ["low", "twice", "forgotten"] {
        repo.member(name, "");
    }
    repo.lock();
    let ran = repo.run(&["layers"]);
    ran.broken(&["forgotten", "twice", "long-gone"]);
    for (words, name) in [
        ("in no layer", "forgotten"),
        ("more than one layer", "twice"),
    ] {
        let mut about = ran.lines();
        about.retain(|line| line.contains(words));
        if about.len() != 1 || !mentions(about[0], name) {
            ran.fail(&format!(
                "`{words}` should be said about {name} and nothing else"
            ));
        }
    }
}

/// Nobody can say if that's allowed, and the crate is reported already.
#[test]
fn a_crate_without_a_layer_that_uses_another_is_reported_once() {
    let repo = Repo::workspace("layer 1 low\n");
    repo.member(
        "low",
        "[dependencies]\nforgotten = { path = \"../forgotten\" }",
    );
    repo.member(
        "forgotten",
        "[dev-dependencies]\nlow = { path = \"../low\" }",
    );
    repo.lock();
    repo.run(&["layers"]).broken(&["forgotten"]);
}

#[test]
fn a_name_that_is_no_crate_is_reported() {
    let repo = Repo::workspace("layer 1 low long-gone\n");
    repo.member("low", "");
    repo.lock();
    repo.run(&["layers"]).broken(&["long-gone"]);
}

#[test]
fn an_outside_crate_needs_no_layer_and_can_not_have_one() {
    let repo = Repo::workspace("layer 1 low\n");
    repo.member(
        "low",
        "[dependencies]\nstranger = { path = \"../../../outside/stranger\" }",
    );
    repo.outside("stranger", "license = \"MIT\"", "");
    repo.lock();
    repo.run(&["layers"]).ok();
    repo.write("rules.conf", "layer 1 low stranger\n");
    repo.run(&["layers"]).broken(&["stranger"]);
}

/// `low` may not use the workspace's `high`, but this `high` is somebody else's.
#[test]
fn an_outside_crate_with_the_name_of_a_higher_one_is_no_higher_one() {
    let repo = Repo::workspace(TWO);
    repo.member(
        "low",
        "[dependencies]\nhigh = { path = \"../../../outside/high-2\" }",
    );
    repo.member("high", "");
    repo.package("../outside/high-2", "high", "2.0.0", "", "");
    repo.lock();
    repo.run(&["layers"]).ok();
}

#[test]
fn the_crate_at_the_top_of_a_workspace_needs_a_layer_too() {
    let repo = Repo::git_with(&[("rules.conf", "layer 1 low\n")]);
    repo.package(
        ".",
        "at-the-top",
        "0.1.0",
        "",
        "[workspace]\nmembers = [\"low\"]",
    );
    repo.package("low", "low", "0.1.0", "", "");
    repo.lock();
    repo.run(&["layers"]).broken(&["at-the-top"]);
    repo.write("rules.conf", "layer 1 low at-the-top\n");
    repo.run(&["layers"]).ok();
}

#[test]
fn everything_wrong_is_reported_at_once_and_sorted() {
    let repo = Repo::workspace("layer 2 high\nlayer 1 zebra ant long-gone\n");
    let uses_high = "[dependencies]\nhigh = { path = \"../high\" }";
    repo.member("zebra", uses_high);
    repo.member("ant", uses_high);
    repo.member("high", "");
    repo.member("forgotten", "");
    repo.lock();
    let ran = repo.run(&["layers"]);
    ran.broken(&["zebra", "ant", "long-gone", "forgotten"]);
    if ran.lines().len() != 4 {
        ran.fail("four things are wrong, so it should print four lines");
    }
}

#[test]
fn a_folder_that_cargo_can_not_read_is_an_error() {
    let empty = Repo::git_with(&[("rules.conf", "layer 1 low\n")]);
    empty.run(&["layers"]).wrong();

    let damaged = Repo::workspace("layer 1 low\n");
    damaged.member("low", "[dependencies\n");
    damaged.run(&["layers"]).wrong();

    let missing = Repo::workspace("layer 1 low\n");
    missing.member("low", "[dependencies]\nnowhere = { path = \"../nowhere\" }");
    missing.run(&["layers"]).wrong();
}

/// `rules` only looks. Bringing the lock file up to date is a change, and somebody has to make it.
#[test]
fn an_old_or_missing_lock_file_is_an_error_and_stays_as_it_is() {
    let repo = low_has("");
    let lock = repo.dir().join("Cargo.lock");
    let before = std::fs::read(&lock).unwrap();
    repo.member("low", "[dependencies]\nhigh = { path = \"../high\" }");
    for command in ["layers", "dependencies"] {
        repo.run(&[command]).wrong();
        assert_eq!(
            std::fs::read(&lock).unwrap(),
            before,
            "`{command}` rewrote it"
        );
    }
    repo.remove("Cargo.lock");
    for command in ["layers", "dependencies"] {
        repo.run(&[command]).wrong();
        assert!(!lock.exists(), "`{command}` made one");
    }
}

#[test]
fn extra_words_are_an_error() {
    low_has("").run(&["layers", "please"]).wrong();
    low_has("").run(&["layers", "--fast"]).wrong();
}

/// It asks git which files there are.
#[test]
fn it_needs_a_git_repository() {
    let repo = low_has("");
    repo.run(&["layers"]).ok();
    std::fs::remove_dir_all(repo.dir().join(".git")).unwrap();
    repo.run(&["layers"]).wrong();
    // The other one doesn't.
    repo.run(&["dependencies"]).ok();
}

// Where a crate begins.

/// A part of a `Cargo.toml` for a target of this kind that begins with this file: what goes into
/// the `[package]` part, and what goes after it.
fn target(kind: &str, path: &str) -> (String, String) {
    let own = |kind: &str, more: &str| {
        (
            String::new(),
            format!("[[{kind}]]\nname = \"made\"\npath = \"{path}\"\n{more}"),
        )
    };
    match kind {
        "build" => (format!("build = \"{path}\""), String::new()),
        "lib" => (String::new(), format!("[lib]\npath = \"{path}\"")),
        "proc-macro" => (
            String::new(),
            format!("[lib]\npath = \"{path}\"\nproc-macro = true"),
        ),
        "library as an example" => own("example", "crate-type = [\"staticlib\"]"),
        "bin" | "test" | "example" | "bench" => own(kind, ""),
        types => (
            String::new(),
            format!("[lib]\npath = \"{path}\"\ncrate-type = [{types}]"),
        ),
    }
}

/// These begin in `src`.
const LIBRARIES_AND_PROGRAMS: [&str; 7] = [
    "lib",
    "proc-macro",
    "bin",
    "\"rlib\"",
    "\"dylib\"",
    "\"cdylib\", \"rlib\"",
    "\"staticlib\"",
];

/// These begin anywhere in the folder of the crate.
const TESTS_AND_EXAMPLES: [&str; 4] = ["test", "example", "library as an example", "bench"];

fn every_kind() -> Vec<&'static str> {
    [&LIBRARIES_AND_PROGRAMS[..], &TESTS_AND_EXAMPLES, &["build"]].concat()
}

/// The crates `low` and `high`, and `low` has a target of this kind that begins with this file.
/// The file isn't there yet, and nothing is in `src` but `lib.rs`.
fn low_with(kind: &str, path: &str) -> Repo {
    println!("{kind}: {path}");
    let repo = Repo::workspace(&format!("{TWO}outside studio\n"));
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/low\", \"crates/high\"]\n",
    );
    let (more, toml) = target(kind, path);
    repo.package("crates/low", "low", "0.1.0", &more, &toml);
    repo.member("high", "");
    repo
}

/// `rules layers` on that, with the file.
fn begins_with(kind: &str, path: &str) -> Ran {
    let repo = low_with(kind, path);
    repo.write(&format!("crates/low/{path}"), "");
    repo.lock();
    repo.run(&["layers"])
}

/// One line about `low` names this file and says nothing about a folder, because the folder is
/// right.
#[track_caller]
fn names_the_file(ran: &Ran, file: &str) {
    ran.broken(&["low"]);
    let lines = ran.lines();
    if lines.len() != 1 || !lines[0].contains(file) {
        ran.fail(&format!("one line should name {file}"));
    }
    if lines[0].contains("folder") {
        ran.fail("the folder isn't what's wrong");
    }
}

/// The first file could be in a folder that nobody looks at.
#[test]
fn a_target_that_begins_outside_the_folder_of_its_crate_is_reported() {
    for path in [
        "../../studio/other.rs",
        "../high/src/lib.rs",
        // It only begins with the same letters.
        "../low2/other.rs",
        "../low2/src/other.rs",
        "../other.rs",
        "../../../other.rs",
        "src/../../../studio/other.rs",
    ] {
        for kind in every_kind() {
            begins_with(kind, path).broken(&["low"]);
        }
    }
}

#[test]
fn a_library_and_a_program_begin_in_src() {
    for kind in LIBRARIES_AND_PROGRAMS {
        for fine in ["src/other.rs", "src/deep/er/other.rs", "src/\u{e9} a.rs"] {
            begins_with(kind, fine).ok();
        }
        for wrong in [
            "other.rs",
            "source/other.rs",
            "src2/other.rs",
            "deep/src/other.rs",
            "tests/other.rs",
            "src/../other.rs",
            // `rules tests` and the search for words read only files that end in `.rs`.
            "src/other.txt",
            "src/other.RS",
            "src/other.Rs",
            "src/other.r\u{17f}",
            "src/other.rs.txt",
            "src/other",
            "src/rs",
        ] {
            begins_with(kind, wrong).broken(&["low"]);
        }
    }
}

#[test]
fn a_test_an_example_and_a_benchmark_begin_anywhere_in_the_folder_of_the_crate() {
    for kind in TESTS_AND_EXAMPLES {
        for fine in [
            "other.rs",
            "src/other.rs",
            "deep/er/other.rs",
            "tests/other.rs",
        ] {
            begins_with(kind, fine).ok();
        }
        for wrong in ["other.txt", "tests/other.RS", "tests/other"] {
            begins_with(kind, wrong).broken(&["low"]);
        }
    }
}

#[test]
fn the_program_that_runs_before_the_build_is_build_rs() {
    begins_with("build", "build.rs").ok();
    for wrong in [
        "Build.rs",
        "make.rs",
        "src/build.rs",
        "build/build.rs",
        // The folder has the right name.
        "build.rs/main.rs",
        "build.rs/build.rs",
        "build.txt",
        "build",
    ] {
        begins_with("build", wrong).broken(&["low"]);
    }
    // Where cargo looks by itself, everything is right.
    let repo = low_has("");
    for path in [
        "src/main.rs",
        "src/bin/a.rs",
        "src/bin/b/main.rs",
        "build.rs",
        "tests/a.rs",
        "examples/a.rs",
        "benches/a/main.rs",
    ] {
        repo.write(&format!("crates/low/{path}"), "fn main() {}\n");
    }
    repo.run(&["layers"]).ok();
}

// What cargo builds from is what git has.

/// The first file of each kind of target, where it's allowed.
fn first_files() -> Vec<(&'static str, &'static str)> {
    let mut all = Vec::new();
    for kind in every_kind() {
        let path = match kind {
            "build" => "build.rs",
            "test" => "tests/other.rs",
            "example" | "library as an example" => "examples/other.rs",
            "bench" => "benches/other.rs",
            _ => "src/other.rs",
        };
        all.push((kind, path));
    }
    all
}

/// It's new, it's committed, or git has it although it's ignored.
#[test]
fn a_file_that_git_has_is_fine() {
    for (kind, path) in first_files() {
        let repo = low_with(kind, path);
        let file = format!("crates/low/{path}");
        repo.write(&file, "");
        repo.lock();
        repo.run(&["layers"]).ok();
        repo.commit();
        repo.run(&["layers"]).ok();
        repo.write(".gitignore", &format!("/{file}\n"));
        repo.run(&["layers"]).ok();
        // Now only the folder has it.
        repo.git(&["rm", "-q", "--cached", &file]);
        names_the_file(&repo.run(&["layers"]), path);
        repo.commit();
        names_the_file(&repo.run(&["layers"]), path);
    }
}

#[test]
fn a_first_file_that_is_not_there_is_reported() {
    for (kind, path) in first_files() {
        let repo = low_with(kind, path);
        repo.lock();
        names_the_file(&repo.run(&["layers"]), path);
        // Git has it, and somebody took it away.
        let file = format!("crates/low/{path}");
        repo.write(&file, "");
        repo.commit();
        repo.run(&["layers"]).ok();
        repo.remove(&file);
        names_the_file(&repo.run(&["layers"]), path);
        // There's a folder in its place, and the message may say so.
        repo.write(&format!("{file}/a.txt"), "");
        let ran = repo.run(&["layers"]);
        ran.broken(&["low"]);
        if !ran.text.contains(path) {
            ran.fail(&format!("it should name {path}"));
        }
    }
}

#[test]
fn a_first_file_behind_a_link_is_reported() {
    for (kind, path) in first_files() {
        for target in ["real.rs", "../../../studio/real.rs"] {
            let repo = low_with(kind, path);
            let file = format!("crates/low/{path}");
            let folder = file.rsplit_once('/').unwrap().0;
            // In the folder of the crate itself, one `..` less leads to the same place.
            let target = if kind == "build" {
                target
                    .trim_start_matches("../../")
                    .trim_start_matches("../")
            } else {
                target
            };
            repo.write(&format!("{folder}/real.rs"), "");
            repo.write("studio/real.rs", "");
            repo.link(target, &file);
            repo.lock();
            names_the_file(&repo.run(&["layers"]), path);
            repo.commit();
            names_the_file(&repo.run(&["layers"]), path);
        }
    }
}

/// Git has the link and nothing behind it.
#[test]
fn a_link_in_the_place_of_a_folder_is_reported() {
    for (link, target, file) in [
        ("crates/low/src", "../high/src", "low/src/lib.rs"),
        ("crates/low/src", "../../studio", "low/src/lib.rs"),
        ("crates/low", "../kept/low", "low/Cargo.toml"),
        ("crates/low", "../../beside/low", "low/Cargo.toml"),
        ("crates", "kept", "low/Cargo.toml"),
    ] {
        println!("{link} leads to {target}");
        let repo = low_has("");
        repo.write("studio/lib.rs", "");
        for (folder, name) in [("kept", "low"), ("kept", "high"), ("../beside", "low")] {
            repo.package(&format!("{folder}/{name}"), name, "0.1.0", "", "");
        }
        repo.lock();
        repo.run(&["layers"]).ok();
        std::fs::remove_dir_all(repo.dir().join(link)).unwrap();
        repo.link(target, link);
        for _ in 0..2 {
            let ran = repo.run(&["layers"]);
            if ran.code != 1 || !ran.lines().iter().any(|line| line.contains(file)) {
                ran.fail(&format!("{file} is behind a link, so it should be named"));
            }
            repo.commit();
        }
    }
}

#[test]
fn a_cargo_toml_that_git_does_not_have_is_reported() {
    let file = "crates/low/Cargo.toml";
    let ignored = low_has("");
    ignored.write(".gitignore", &format!("/{file}\n"));
    names_the_file(&ignored.run(&["layers"]), file);
    let linked = low_has("");
    linked.rename(file, "crates/low/real.toml");
    linked.link("real.toml", file);
    names_the_file(&linked.run(&["layers"]), file);
    // The whole crate is ignored.
    let repo = low_has("");
    repo.write(".gitignore", "/crates/low/\n");
    let ran = repo.run(&["layers"]);
    ran.broken(&["low"]);
    if !ran.text.contains(file) {
        ran.fail("it should name the `Cargo.toml`");
    }
    // Git had it before that.
    let repo = low_has("");
    repo.commit();
    repo.write(".gitignore", "/crates/low/\n");
    repo.run(&["layers"]).ok();
}

/// `rules layers` with what cargo said before `then` happened. A Mac still finds everything after
/// it, and cargo would say the same there.
fn after(repo: &Repo, then: impl FnOnce(&Repo)) -> Ran {
    repo.lock();
    repo.false_cargo(&repo.metadata(), 0);
    repo.with_false_programs(&["layers"]).ok();
    then(repo);
    repo.with_false_programs(&["layers"])
}

#[test]
fn a_name_in_other_letters_than_cargo_gives_is_reported() {
    for (from, to, file) in [
        ("crates/low/src", "crates/low/Src", "src/lib.rs"),
        (
            "crates/low/src/lib.rs",
            "crates/low/src/Lib.rs",
            "src/lib.rs",
        ),
        (
            "crates/low/src/lib.rs",
            "crates/low/src/lib.RS",
            "src/lib.rs",
        ),
        (
            "crates/low/src/bin/kit.rs",
            "crates/low/src/bin/\u{212a}it.rs",
            "src/bin/kit.rs",
        ),
        ("crates/low/build.rs", "crates/low/Build.rs", "build.rs"),
        ("crates/low/tests", "crates/low/te\u{fb05}s", "tests/a.rs"),
        (
            "crates/low/Cargo.toml",
            "crates/low/cargo.toml",
            "Cargo.toml",
        ),
        ("crates/low", "crates/Low", "crates/low/Cargo.toml"),
        ("crates", "Crates", "crates/low/Cargo.toml"),
    ] {
        println!("{from} becomes {to}");
        let repo = low_has("");
        for path in ["src/bin/kit.rs", "build.rs", "tests/a.rs"] {
            repo.write(&format!("crates/low/{path}"), "fn main() {}\n");
        }
        let ran = after(&repo, |repo| repo.rename(from, to));
        if ran.code != 1 || !ran.lines().iter().any(|line| line.contains(file)) {
            ran.fail(&format!("git has {to}, and cargo names {file}"));
        }
        repo.commit();
        let ran = repo.with_false_programs(&["layers"]);
        if ran.code != 1 || !ran.lines().iter().any(|line| line.contains(file)) {
            ran.fail(&format!("it's the same once {to} is committed"));
        }
    }
    // The other way round: the `Cargo.toml` says it in other letters.
    for (kind, path, real) in [
        ("lib", "src/Other.rs", "src/other.rs"),
        ("bin", "src/Deep/other.rs", "src/deep/other.rs"),
        ("test", "tests/Other.rs", "tests/other.rs"),
    ] {
        let repo = low_with(kind, path);
        repo.write(&format!("crates/low/{real}"), "");
        repo.lock();
        names_the_file(&repo.run(&["layers"]), path);
    }
}

/// Nobody would see a change in it.
#[test]
fn a_crate_next_to_the_repository_is_reported() {
    // One of them only begins with the same letters as the folder `repo`.
    for folder in ["../low", "../repo2/low", "../deep/crates/low"] {
        println!("{folder}");
        let repo = Repo::workspace("layer 1 low high\n");
        repo.write(
            "Cargo.toml",
            &format!("[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\", \"{folder}\"]\n"),
        );
        let up = "../".repeat(folder.matches('/').count());
        let workspace = format!("workspace = \"{up}repo\"");
        repo.package(folder, "low", "0.1.0", &workspace, "");
        repo.member("high", "");
        repo.lock();
        let ran = repo.run(&["layers"]);
        ran.broken(&["low"]);
        if !ran.text.contains("low/Cargo.toml") {
            ran.fail("it should name the file");
        }
    }
}

/// The folder of such a crate is the repository, so its path is empty.
#[test]
fn a_crate_at_the_top_begins_in_the_repository_and_in_src() {
    let with = |kind: &str, path: &str, conf: &str| {
        println!("{kind}: {path}, {conf}");
        let repo = Repo::git_with(&[("rules.conf", &format!("layer 1 low\n{conf}"))]);
        let (more, toml) = target(kind, path);
        repo.package(".", "low", "0.1.0", &more, &toml);
        repo.write(path, "");
        repo.lock();
        repo.run(&["layers"])
    };
    for kind in LIBRARIES_AND_PROGRAMS {
        with(kind, "src/other.rs", "").ok();
        for wrong in [
            "other.rs",
            "../other.rs",
            "../src/other.rs",
            "../repo2/src/other.rs",
            "srcs/other.rs",
        ] {
            with(kind, wrong, "").broken(&["low"]);
        }
    }
    with("build", "build.rs", "").ok();
    with("build", "../build.rs", "").broken(&["low"]);
    for kind in TESTS_AND_EXAMPLES {
        for fine in ["other.rs", "tests/other.rs", "studio/other.rs"] {
            with(kind, fine, "").ok();
        }
        with(kind, "../other.rs", "").broken(&["low"]);
        // It's in the folder of the crate, and nobody looks at a change in it.
        with(kind, "studio/other.rs", "outside studio\n").broken(&["low"]);
        with(kind, "studio/deep/other.rs", "outside studio\n").broken(&["low"]);
        with(kind, "studio2/other.rs", "outside studio\n").ok();
    }
}

#[test]
fn a_crate_in_the_wrong_place_is_reported_beside_the_other_mistakes() {
    let repo =
        low_has("[lib]\npath = \"../other.rs\"\n[dependencies]\nhigh = { path = \"../high\" }");
    repo.write("crates/other.rs", "");
    repo.member("another", "");
    repo.lock();
    let ran = repo.run(&["layers"]);
    ran.broken(&["low", "another"]);
    if ran.lines().len() != 3 || !ran.lines().contains(&"layers: low (1) uses high (2)") {
        ran.fail("`low` has two mistakes and `another` has one");
    }
}

/// Every wrong first file of a crate is named, and not only one of them.
#[test]
fn each_wrong_target_is_named() {
    let repo = low_has(
        "[lib]\npath = \"lib.rs\"\n\
         [[bin]]\nname = \"one\"\npath = \"src/one.txt\"\n\
         [[test]]\nname = \"two\"\npath = \"tests/two.rs\"\n\
         [[test]]\nname = \"fine\"\npath = \"tests/fine.rs\"",
    );
    for path in ["lib.rs", "src/one.txt", "tests/fine.rs"] {
        repo.write(&format!("crates/low/{path}"), "");
    }
    let ran = repo.run(&["layers"]);
    ran.broken(&["low"]);
    for path in ["low/lib.rs", "src/one.txt", "tests/two.rs"] {
        if !ran.text.contains(path) {
            ran.fail(&format!("{path} is wrong too"));
        }
    }
    if ran.text.contains("tests/fine.rs") {
        ran.fail("`tests/fine.rs` is right");
    }
}

// Where a crate from elsewhere begins.

/// What `rules layers` says if `low` uses `near` from this folder, which has a target of this kind
/// that begins with this file. Without `made` the file isn't there.
fn near_with(folder: &str, kind: &str, path: &str, line: bool, made: bool) -> (Repo, Ran) {
    println!("{folder}, {kind}: {path}, with its line: {line}");
    let line = if line {
        format!("path_dependency near {folder} MIT\n")
    } else {
        String::new()
    };
    let repo = Repo::workspace(&format!("layer 1 low\noutside studio\n{line}"));
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor\"]\n",
    );
    repo.member(
        "low",
        &format!("[dependencies]\nnear = {{ path = \"../../{folder}\" }}"),
    );
    let (more, toml) = target(kind, path);
    repo.package(
        folder,
        "near",
        "0.1.0",
        &format!("license = \"MIT\"\n{more}"),
        &toml,
    );
    if made {
        repo.write(&format!("{folder}/{path}"), "");
    }
    repo.lock();
    let ran = repo.run(&["layers"]);
    (repo, ran)
}

/// The line approves the folder, so nothing may be built from another one.
#[test]
fn a_crate_with_a_line_begins_in_its_own_folder() {
    for folder in ["vendor/near", "../next/near"] {
        for kind in every_kind() {
            for wrong in ["../other.rs", "../near2/other.rs", "../../other.rs"] {
                near_with(folder, kind, wrong, true, true)
                    .1
                    .broken(&["near"]);
            }
        }
        for kind in ["lib", "build", "test"] {
            // It isn't ours, so its files may be anywhere in the folder and end as they like.
            for fine in ["src/other.rs", "other.rs", "other.txt", "deep/other"] {
                near_with(folder, kind, fine, true, true).1.ok();
            }
            // Without a line it isn't approved, and `rules dependencies` says so.
            near_with(folder, kind, "../other.rs", false, true).1.ok();
        }
    }
    near_with("vendor/near", "lib", "../../studio/other.rs", true, true)
        .1
        .broken(&["near"]);
}

/// In the repository every file there is critical, and that's only true for what git has.
#[test]
fn a_crate_with_a_line_begins_with_a_file_that_git_has() {
    for (kind, path) in [
        ("lib", "src/other.rs"),
        ("build", "make.rs"),
        ("test", "a.txt"),
    ] {
        let file = format!("vendor/near/{path}");
        let (repo, ran) = near_with("vendor/near", kind, path, true, true);
        ran.ok();
        let named = || {
            let ran = repo.run(&["layers"]);
            ran.broken(&["near"]);
            if !ran.text.contains(path) {
                ran.fail(&format!("it should name {path}"));
            }
        };
        repo.write(".gitignore", &format!("/{file}\n"));
        named();
        repo.remove(".gitignore");
        repo.run(&["layers"]).ok();
        repo.remove(&file);
        named();
        repo.write("vendor/near/real.rs", "");
        repo.link("real.rs", &file);
        named();
    }
    let (repo, ran) = near_with("vendor/near", "lib", "src/lib.rs", true, true);
    ran.ok();
    repo.write(".gitignore", "/vendor/near/Cargo.toml\n");
    repo.run(&["layers"]).broken(&["near"]);
    repo.remove(".gitignore");
    let ran = after(&repo, |repo| {
        repo.rename("vendor/near/src", "vendor/near/Src");
    });
    ran.broken(&["near"]);
    // Next to the repository there's no git to ask.
    let (repo, ran) = near_with("../next/near", "lib", "src/other.rs", true, true);
    ran.ok();
    repo.write("../next/near/real.rs", "");
    repo.link("../real.rs", "../next/near/src/other.rs");
    repo.run(&["layers"]).ok();
}

/// `rules tests` leaves such a folder out, so a crate of ours can't begin there.
#[test]
fn a_crate_of_ours_does_not_begin_in_the_folder_of_another_one() {
    for (kind, folder) in [("lib", "src/near"), ("test", "near"), ("bin", "src/near")] {
        let path = format!("{folder}/other.rs");
        let repo = low_with(kind, &path);
        repo.write(&format!("crates/low/{path}"), "");
        repo.lock();
        repo.run(&["layers"]).ok();
        repo.write(
            "rules.conf",
            &format!("{TWO}path_dependency near crates/low/{folder} MIT\n"),
        );
        let ran = repo.run(&["layers"]);
        ran.broken(&["low"]);
        if !ran.text.contains(&path) {
            ran.fail(&format!("it should name {path}"));
        }
    }
}

/// The folder is ours, and only `rules dependencies` has something to say about the line.
#[test]
fn a_crate_of_ours_with_such_a_line_is_not_called_outside() {
    let repo = low_has("");
    repo.write(
        "rules.conf",
        &format!("{TWO}path_dependency low crates/low MIT\n"),
    );
    let ran = repo.run(&["layers"]);
    if ran.code == 2 || ran.text.contains("outside") {
        ran.fail("the crate is in no `outside` folder");
    }
}
