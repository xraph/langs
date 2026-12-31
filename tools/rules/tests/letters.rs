//! `rules change`: a guarded name stays guarded in other letters, because a Mac opens the same file.
//! Whatever allows something is exact.

mod common;

use common::{Ran, Repo, SAME, TESTS, mentions};

/// A place for the two names, each in a folder of its own, so no two of them can be one file on
/// any disk.
type Place = fn(usize, &str) -> String;

/// A file, a folder at the top, one in the middle, and one far down.
const PLACES: [Place; 4] = [
    |number, name| format!("a{number}/{name}.toml"),
    |number, name| format!("{name}-{number}/a.txt"),
    |number, name| format!("b/{number}/{name}/lib.rs"),
    |number, name| format!("c{number}/x/{name}/deep/er/{name}.x"),
];

/// The patterns for these places.
const PATTERNS: [Place; 4] = [
    |number, name| format!("a{number}/{name}.toml"),
    |number, name| format!("{name}-{number}/**"),
    |number, name| format!("b/{number}/{name}/*.rs"),
    |number, name| format!("c{number}/**/{name}.x"),
];

/// Lines with this word, and the files that they guard. In the lines stands one name, and in the
/// path the other one.
fn guarded(word: &str) -> (String, Vec<String>) {
    let (mut lines, mut paths) = (String::new(), Vec::new());
    for (at, (one, other)) in SAME.iter().enumerate() {
        for (turned, (line, path)) in [(one, other), (other, one)].into_iter().enumerate() {
            let number = at * 2 + turned;
            for (place, pattern) in PLACES.iter().zip(PATTERNS) {
                lines += &format!("{word} {}\n", pattern(number, line));
                paths.push(place(number, path));
            }
        }
    }
    (lines, paths)
}

fn names(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).collect()
}

/// A repository with only these settings, and its first commit.
fn with(lines: &str) -> (Repo, String) {
    let repo = Repo::git_with(&[("rules.conf", lines)]);
    let base = repo.commit();
    (repo, base)
}

fn write_all(repo: &Repo, paths: &[String], text: &str) {
    for path in paths {
        repo.write(path, text);
    }
}

fn approving(subject: &str, paths: &[String]) -> String {
    let lines = paths.iter().map(|path| format!("Approve: {path}\n"));
    format!("{subject}\n\n{}", lines.collect::<String>())
}

/// Every one of them is wrong in this commit, and not only in the folder.
#[track_caller]
fn wrong_in_the_commit(ran: &Ran, commit: &str, paths: &[&str]) {
    for path in paths {
        let is_it = |line: &&str| line.contains(&commit[..7]) && mentions(line, path);
        if ran.code != 1 || !ran.lines().iter().any(is_it) {
            ran.fail(&format!("{path} should be reported for commit {commit}"));
        }
    }
}

// What is guarded.

#[test]
fn a_critical_file_is_critical_in_any_letters() {
    let (lines, paths) = guarded("critical");
    let (repo, base) = with(&lines);
    write_all(&repo, &paths, "one\n");
    let check = || {
        repo.run(&["change", "--base", &base, "--level", "C"])
            .broken(&names(&paths));
        repo.change(&base).ok();
        let ran = repo.run(&["change", "--base", &base]);
        if ran.code != 0 || !ran.text.contains("level A") {
            ran.fail("the level has to be A");
        }
    };
    check();
    repo.commit();
    check();
}

#[test]
fn a_protected_file_is_protected_in_any_letters() {
    let (lines, paths) = guarded("protected");
    let (repo, base) = with(&lines);
    write_all(&repo, &paths, "one\n");
    repo.change(&base).broken(&names(&paths));
    let commit = repo.commit();
    let ran = repo.change(&base);
    ran.broken(&names(&paths));
    wrong_in_the_commit(&ran, &commit, &names(&paths));
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    repo.commit_as(&approving("agree to them", &paths));
    repo.change(&base).ok();
}

#[test]
fn a_file_for_tests_is_one_in_any_letters() {
    let (lines, paths) = guarded("tests");
    let (repo, base) = with(&lines);
    write_all(&repo, &paths, "one\n");
    repo.change(&base).broken(&names(&paths));
    let commit = repo.commit();
    let ran = repo.change(&base);
    ran.broken(&names(&paths));
    wrong_in_the_commit(&ran, &commit, &names(&paths));
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    let first = repo.commit_as("tests: new ones");
    repo.change(&base).ok();
    // They're older ones now, so what happens to them has to be approved too.
    write_all(&repo, &paths, "easier\n");
    let commit = repo.commit_as("tests: easier ones");
    wrong_in_the_commit(&repo.change(&first), &commit, &names(&paths));
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    repo.commit_as(&approving("tests: easier ones", &paths));
    repo.change(&first).ok();
}

/// Every file in such a folder is critical, and cargo finds it in other letters.
#[test]
fn the_folder_of_a_crate_from_elsewhere_is_critical_in_any_letters() {
    let (mut lines, mut paths) = (String::new(), Vec::new());
    for (at, (one, other)) in SAME.iter().enumerate() {
        for (turned, (line, path)) in [(one, other), (other, one)].into_iter().enumerate() {
            let number = at * 2 + turned;
            lines += &format!("path_dependency near vendor/{number}/{line} MIT\n");
            lines += &format!("path_dependency near {line}-{number}/near MIT\n");
            paths.push(format!("vendor/{number}/{path}/src/lib.rs"));
            paths.push(format!("{path}-{number}/Near/README.md"));
        }
    }
    let (repo, base) = with(&lines);
    write_all(&repo, &paths, "one\n");
    // These are other folders.
    repo.write("vendor/0/Buil/a.txt", "one\n");
    repo.write("vendor/0/Builds/a.txt", "one\n");
    for _ in 0..2 {
        repo.run(&["change", "--base", &base, "--level", "C"])
            .broken(&names(&paths));
        repo.change(&base).ok();
        repo.commit();
    }
}

/// These are other names on every disk.
#[test]
fn a_name_that_only_looks_like_it_is_free() {
    let mut lines = String::new();
    for word in ["critical", "protected", "tests"] {
        for path in [
            "**/build.rs",
            "crates/*/src/**",
            "ij/**",
            "gla\u{df}/**",
            "te\u{fb06}/*",
        ] {
            lines += &format!("{word} {path}\n");
        }
    }
    let (repo, base) = with(&lines);
    for path in [
        "Builds.rs",
        "build.r",
        "a-build.rs",
        "bui1d.rs",
        "Crates/a/Source/lib.rs",
        "Crates/a/b/Src/lib.rs",
        "\u{133}/a.txt",
        "glas/a.txt",
        "gla\u{df}s/a.txt",
        "tes/a.txt",
        "tes/t/a.txt",
        "TEST/deep/a.txt",
    ] {
        repo.write(path, "one\n");
    }
    for _ in 0..2 {
        repo.run(&["change", "--base", &base, "--level", "C"]).ok();
        repo.commit();
    }
}

/// After `git mv src Src` cargo still builds the crate there.
#[test]
fn what_was_moved_to_other_letters_stays_guarded() {
    let lines = "critical crates/*/src/**\nprotected **/Cargo.toml\n";
    let (repo, _) = with(lines);
    repo.write("crates/a/Src/lib.rs", "one\n");
    repo.write("crates/a/cargo.toml", "one\n");
    let base = repo.commit();
    repo.write("crates/a/Src/lib.rs", "two\n");
    repo.commit();
    repo.run(&["change", "--base", &base, "--level", "C"])
        .broken(&["crates/a/Src/lib.rs"]);
    repo.remove("crates/a/cargo.toml");
    let commit = repo.commit();
    let ran = repo.change(&base);
    ran.broken(&["crates/a/cargo.toml"]);
    wrong_in_the_commit(&ran, &commit, &["crates/a/cargo.toml"]);
}

/// Git can have both names, even where the disk has only one file for them.
#[test]
fn both_names_beside_each_other_are_two_files() {
    let (repo, _) = with("protected **/build.rs\nprotected **/check.sh\ntests tests/**\n");
    let old = ["a/build.rs", "a/check.sh", "tests/a.rs"];
    for path in old {
        repo.write(path, "one\n");
    }
    let base = repo.commit();
    let id = repo.git(&["hash-object", "-w", "a/build.rs"]);
    let new = ["a/Build.rs", "a/chec\u{212a}.sh", "te\u{fb06}s/a.rs"];
    let add = || {
        for path in new {
            repo.index_entry("100644", &id, path.as_bytes());
        }
    };
    let about = |ran: &Ran, commit: &str| {
        let lines = ran.lines().into_iter();
        let lines: Vec<String> = lines
            .filter(|line| line.contains(&commit[..7]))
            .map(String::from)
            .collect();
        lines
    };
    add();
    let commit = repo.commit_index();
    let ran = repo.change(&base);
    wrong_in_the_commit(&ran, &commit, &new);
    // The approval is for the other file, and nothing happened to that one.
    let approve = |paths: &[&str]| {
        repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
        let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
        repo.git(&["commit", "-q", "-m", &approving("tests: more", &paths)]);
        repo.git(&["rev-parse", "HEAD"])
    };
    let commit = approve(&old[..2]);
    let ran = repo.change(&base);
    wrong_in_the_commit(&ran, &commit, &new[..2]);
    wrong_in_the_commit(&ran, &commit, &old[..2]);
    let commit = approve(&new[..2]);
    let ran = repo.change(&base);
    let left = about(&ran, &commit);
    assert!(left.is_empty(), "the commit is right, and it says {left:?}");
}

// What is exact.

/// The path in an approval is the one that git has.
#[test]
fn an_approval_in_other_letters_approves_nothing() {
    let (repo, base) = with("protected **/build.rs\nprotected docs/**\n");
    for (at, (path, other)) in [
        ("a/build.rs", "a/Build.rs"),
        ("b/Build.rs", "b/build.rs"),
        ("Docs/a.txt", "docs/a.txt"),
        ("c/build.r\u{17f}", "c/build.rs"),
    ]
    .into_iter()
    .enumerate()
    {
        println!("{path}, approved as {other}");
        let base = if at == 0 {
            base.clone()
        } else {
            repo.git(&["rev-parse", "HEAD"])
        };
        repo.write(path, "one\n");
        let commit = repo.commit_as(&approving("a word", &[other.into()]));
        let ran = repo.change(&base);
        // One has no approval, and the other approval wasn't needed.
        ran.broken(&[path, other]);
        wrong_in_the_commit(&ran, &commit, &[path, other]);
        repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
        let commit = repo.commit_as(&approving("a word", &[path.into()]));
        let ran = repo.change(&base);
        ran.ok();
        ran.tells(&[(&commit, &format!(" approves {path}"))]);
    }
}

/// `rules tests` doesn't take these for files with tests, so a test in one is out of place.
#[test]
fn a_test_in_other_letters_is_out_of_place() {
    let test = "#[test]\nfn lost() {}\n";
    let repo = Repo::ran(
        &[("tests/x.rs", "#[test]\nfn adds() {}\n")],
        &[("tests/x.rs", &["adds"])],
    );
    let paths = [
        "a/Tests/a.rs",
        "b/te\u{fb06}s/a.rs",
        "c/src/Tests.rs",
        "d/src/test\u{17f}.rs",
        "e/TESTS/deep/a.rs",
    ];
    for path in paths {
        repo.write(path, test);
    }
    repo.tests(&[]).broken(&paths);
    // In exactly these letters they'd be read as such, and then they have to run.
    repo.write("f/tests/a.rs", test);
    for path in paths {
        repo.remove(path);
    }
    repo.tests(&[]).broken(&["f/tests/a.rs::lost"]);
}

/// The folder in the line is left out, and none that a Mac takes for the same.
#[test]
fn a_crate_from_elsewhere_in_other_letters_is_read() {
    let test = "#[test]\nfn lost() {}\n";
    let repo = Repo::ran(
        &[("tests/x.rs", "#[test]\nfn adds() {}\n")],
        &[("tests/x.rs", &["adds"])],
    );
    let paths = [
        "a/Near/src/lib.rs",
        "b/near/src/lib.rs",
        "c/\u{17f}ky/src/lib.rs",
    ];
    for path in paths {
        repo.write(path, test);
    }
    let conf = |folders: [&str; 3]| {
        let lines = folders.map(|folder| format!("path_dependency near {folder} MIT\n"));
        repo.write("rules.conf", &format!("{TESTS}{}", lines.concat()));
    };
    conf(["a/Near", "b/near", "c/\u{17f}ky"]);
    repo.tests(&[]).ok();
    conf(["a/near", "b/NEAR", "c/sky"]);
    repo.tests(&[]).broken(&paths);
}
