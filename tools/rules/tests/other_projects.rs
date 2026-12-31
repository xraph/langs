//! `outside <folder>` in `rules.conf`: a folder at the top that belongs to another project. A commit
//! may touch it if it touches nothing else, and nothing in it is looked at.

mod common;

use common::{Ran, Repo, SAME, TESTS, manifest, mentions, output};
use std::os::unix::fs::PermissionsExt;

const CONF: &str = "protected **/Cargo.toml\ncritical **/core/**\noutside studio\noutside site\n";
const TEST: &str = "#[test]\nfn lost() {}\n";

/// A crate with a test that ran, two folders of other projects, and its first commit.
fn start() -> (Repo, String) {
    let repo = Repo::git_with(&[
        ("rules.conf", &format!("{TESTS}{CONF}")),
        ("Cargo.toml", &manifest("small")),
        ("docs/plain.txt", "a text of its own\n"),
        ("tests/x.rs", "#[test]\nfn adds() {}\n"),
        ("ran.txt", &output(&[("tests/x.rs", &["adds"])])),
        ("studio/a.txt", "one\n"),
        ("studio/b.txt", "two\n"),
        ("studio/Cargo.toml", &manifest("studio")),
        ("studio/tests/old.rs", TEST),
        ("site/a.txt", "another text\n"),
    ]);
    let commit = repo.commit();
    (repo, commit)
}

/// Exactly one line for each of these commits and folders says that the commit stayed in there,
/// and there's no other one like it. The line is no error, so the code can be any.
#[track_caller]
fn stays(ran: &Ran, expected: &[(&str, &str)]) {
    says(ran, "touches only outside folder ", "", expected);
}

/// Code 1, and exactly one line for each of these commits and folders says that the commit has
/// something else in it. With `--allow-outside` it can be something else in the range.
#[track_caller]
fn mixes(ran: &Ran, expected: &[(&str, &str)]) {
    says(ran, "mixes outside folder ", " with engine files", expected);
    if ran.code != 1 {
        ran.fail("a commit is mixed, so the code should be 1");
    }
}

/// The id can be shortened, and the order is free.
#[track_caller]
fn says(ran: &Ran, what: &str, end: &str, expected: &[(&str, &str)]) {
    let read = |line: &str| {
        let line = line.strip_prefix("change: commit ")?.strip_suffix(end)?;
        let (id, name) = line.split_once(&format!(" {what}"))?;
        Some((id.to_string(), name.to_string()))
    };
    let found: Vec<_> = ran.text.lines().filter_map(read).collect();
    let is_there = |(commit, folder): &(&str, &str)| {
        found
            .iter()
            .any(|(id, name)| id.len() >= 7 && commit.starts_with(id) && name == folder)
    };
    if found.len() != expected.len() || !expected.iter().all(is_there) {
        ran.fail(&format!(
            "a line `change: commit <id> {what}<name>{end}` should be there for {expected:?} and no other"
        ));
    }
}

// Commits.

#[test]
fn a_commit_that_stays_in_a_folder_of_another_project_is_fine() {
    let changes: [fn(&Repo); 7] = [
        |repo| repo.write("studio/a.txt", "changed\n"),
        |repo| repo.write("studio/new.txt", "x\n"),
        |repo| repo.write("studio/deep/er/new.txt", "x\n"),
        |repo| repo.remove("studio/a.txt"),
        |repo| repo.link("b.txt", "studio/a.txt"),
        |repo| {
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(repo.dir().join("studio/a.txt"), mode).unwrap();
        },
        |repo| repo.rename("studio/a.txt", "studio/deep/a.txt"),
    ];
    for (number, change) in changes.iter().enumerate() {
        println!("change {number}");
        let (repo, base) = start();
        change(&repo);
        let commit = repo.commit();
        let ran = repo.change(&base);
        ran.ok();
        stays(&ran, &[(&commit, "studio")]);
    }
}

/// Git calls it a rename and shows only the new name first, and a file of ours is gone or new.
#[test]
fn a_file_that_moves_between_the_projects_is_mixed_in() {
    for (from, to) in [
        ("studio/a.txt", "docs/a.txt"),
        ("docs/plain.txt", "studio/plain.txt"),
    ] {
        println!("{from} to {to}");
        let (repo, base) = start();
        repo.rename(from, to);
        let commit = repo.commit();
        let ran = repo.change(&base);
        mixes(&ran, &[(&commit, "studio")]);
        stays(&ran, &[]);
        assert_eq!(ran.lines().len(), 1, "{}", ran.text);
    }
    // Between two of theirs, nothing of ours is in it.
    let (repo, base) = start();
    repo.rename("studio/a.txt", "site/b.txt");
    let commit = repo.commit();
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[(&commit, "studio"), (&commit, "site")]);
}

/// The names fit our `tests`, `protected` and `critical` lines, and in there they mean nothing.
#[test]
fn what_changes_there_needs_no_approval_no_subject_and_no_level() {
    for path in [
        "studio/a.txt",
        "studio/tests/new.rs",
        "studio/tests/old.rs",
        "studio/Cargo.toml",
        "studio/core/heart.txt",
    ] {
        for subject in ["the code", "tests: more"] {
            println!("{path}: {subject}");
            let (repo, base) = start();
            repo.write(path, "// changed\n");
            let commit = repo.commit_as(subject);
            // A subject for tests is told whoever wrote it.
            let mut told = vec![(&*commit, " touches only outside folder studio")];
            if subject == "tests: more" {
                told.push((&commit, ": tests: more"));
            }
            for level in ["A", "B", "C"] {
                let ran = repo.run(&["change", "--base", &base, "--level", level]);
                ran.ok();
                ran.tells(&told);
            }
            let ran = repo.run(&["change", "--base", &base]);
            fine_at_any_level(&ran);
            ran.tells(&told);
        }
    }
    let (repo, base) = start();
    repo.remove("studio/tests/old.rs");
    repo.remove("studio/Cargo.toml");
    let commit = repo.commit();
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[(&commit, "studio")]);
}

#[test]
fn every_commit_and_every_folder_is_named() {
    let (repo, before) = start();
    repo.write("studio/a.txt", "before the base\n");
    let base = repo.commit();
    repo.write("studio/a.txt", "changed\n");
    repo.write("studio/b.txt", "changed\n");
    let first = repo.commit();
    repo.write("docs/plain.txt", "changed\n");
    repo.commit();
    // Putting it back is one more change.
    repo.write("studio/a.txt", "before the base\n");
    repo.write("studio/b.txt", "two\n");
    let second = repo.commit();
    repo.write("studio/c.txt", "new\n");
    repo.write("site/a.txt", "changed\n");
    let third = repo.commit();
    let expected = [
        (first.as_str(), "studio"),
        (&second, "studio"),
        (&third, "studio"),
        (&third, "site"),
    ];
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &expected);
    stays(&repo.change(&second), &expected[2..]);
    assert_eq!(
        repo.change(&before)
            .text
            .matches(" outside folder ")
            .count(),
        5
    );
    // What came before the base is over, and one that touches nothing has no line.
    repo.commit();
    for base in ["HEAD", "HEAD~1"] {
        let ran = repo.change(base);
        ran.ok();
        stays(&ran, &[]);
    }
}

/// Other people commit to the same `main`. Their commit changes nothing about ours, before them,
/// between them or after them.
#[test]
fn our_commits_beside_one_from_there_are_judged_as_ever() {
    for (path, message, right) in [
        ("docs/plain.txt", "the code", true),
        ("tests/new.rs", "tests: one more", true),
        ("tests/x.rs", "tests: other\n\nApprove: tests/x.rs", true),
        (
            "deep/Cargo.toml",
            "agreed\n\nApprove: deep/Cargo.toml",
            true,
        ),
        ("tests/new.rs", "the code", false),
        ("tests/x.rs", "tests: other", false),
        ("tests/x.rs", "the code", false),
        ("deep/Cargo.toml", "the code", false),
    ] {
        for place in 0..3 {
            println!("{path}: {message:?}, theirs in place {place}");
            let (repo, base) = start();
            let mut theirs = String::new();
            for step in 0..3 {
                if step == place {
                    repo.write("studio/tests/new.rs", TEST);
                    repo.write("studio/Cargo.toml", "# changed\n");
                    theirs = repo.commit();
                }
                if step == 0 {
                    repo.write("docs/other.txt", "new\n");
                    repo.commit();
                } else if step == 1 {
                    repo.write(path, "// changed\n");
                    repo.commit_as(message);
                }
            }
            let ran = repo.change(&base);
            stays(&ran, &[(&theirs, "studio")]);
            if right {
                ran.ok();
            } else {
                ran.broken(&[path]);
            }
        }
    }
}

/// It's somebody else's message, so what it says about files means nothing here, and nobody is told
/// about it.
#[test]
fn approvals_in_a_commit_from_there_are_not_looked_at() {
    let paths = [
        "studio/a.txt",
        "studio/Cargo.toml",
        "studio/gone.txt",
        "deep/Cargo.toml",
        "docs/plain.txt",
        "tests/x.rs",
        "gone.txt",
    ];
    let one_each = paths.iter().map(|path| format!("Approve: {path}"));
    let together = paths.map(|path| format!("Approve: {path}")).join("\n");
    for lines in one_each.chain([together]) {
        println!("{lines}");
        let (repo, base) = start();
        repo.write("studio/a.txt", "changed\n");
        repo.write("studio/Cargo.toml", "# changed\n");
        let commit = repo.commit_as(&format!("theirs\n\n{lines}"));
        let ran = repo.change(&base);
        ran.ok();
        ran.tells(&[(&commit, " touches only outside folder studio")]);
    }
}

/// An approval is for its own commit, so nobody can put one for our file into theirs.
#[test]
fn an_approval_in_a_commit_from_there_is_not_for_ours() {
    // One line about our commit, and none about the approval.
    let only = |ran: &Ran, path: &str, ours: &str| {
        ran.broken(&[path]);
        if ran.lines().len() != 1 || !ran.lines()[0].contains(&ours[..7]) {
            ran.fail(&format!("only {path} in {ours} is wrong"));
        }
        if ran.text.contains(&format!(" approves {path}")) {
            ran.fail("an approval in a commit from there isn't told");
        }
    };
    for first in [true, false] {
        println!("theirs is first: {first}");
        let (repo, base) = start();
        let theirs = || {
            repo.write("studio/a.txt", "changed\n");
            repo.commit_as("theirs\n\nApprove: deep/Cargo.toml");
        };
        if first {
            theirs();
        }
        repo.write("deep/Cargo.toml", "# new\n");
        let ours = repo.commit();
        if !first {
            theirs();
        }
        only(&repo.change(&base), "deep/Cargo.toml", &ours);
    }
    // The very same file, while its folder was ours before and after. A line for it comes and goes.
    let (without, with) = (
        format!("{TESTS}{CONF}protected rules.conf\n"),
        format!("{TESTS}{CONF}protected rules.conf\noutside vendor\n"),
    );
    let set = |repo: &Repo, conf: &str| {
        repo.write("rules.conf", conf);
        repo.commit_as("the settings\n\nApprove: rules.conf");
    };
    let theirs = |repo: &Repo| {
        repo.write("vendor/Cargo.toml", "# theirs\n");
        repo.commit_as("theirs\n\nApprove: vendor/Cargo.toml");
    };
    let ours = |repo: &Repo| {
        repo.write("vendor/Cargo.toml", "# ours\n");
        repo.commit()
    };
    let (repo, base) = start();
    let commit = ours(&repo);
    set(&repo, &with);
    theirs(&repo);
    only(&repo.change(&base), "vendor/Cargo.toml", &commit);
    let (repo, base) = start();
    set(&repo, &with);
    theirs(&repo);
    set(&repo, &without);
    let commit = ours(&repo);
    only(&repo.change(&base), "vendor/Cargo.toml", &commit);
}

/// Only a commit that touches nothing but such folders may say what it likes.
#[test]
fn an_approval_in_any_other_commit_has_to_be_needed() {
    let later = format!("{TESTS}{CONF}outside vendor\n");
    // What the commit touches, and what it approves without need.
    for (touched, approved) in [
        (&["docs/plain.txt"][..], "docs/plain.txt"),
        (&["docs/plain.txt"], "gone.txt"),
        (&["docs/plain.txt"], "studio/a.txt"),
        (&["studio/a.txt", "docs/plain.txt"], "gone.txt"),
        // The line for `vendor` comes with the next commit.
        (&["vendor/a.txt"], "vendor/a.txt"),
        (&["studio/a.txt", "vendor/a.txt"], "studio/a.txt"),
    ] {
        println!("{touched:?} approves {approved}");
        let (repo, base) = start();
        for path in touched {
            repo.write(path, "changed\n");
        }
        repo.commit_as(&format!("ours\n\nApprove: {approved}"));
        repo.write("rules.conf", &later);
        repo.commit();
        let ran = repo.change(&base);
        if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, approved)) {
            ran.fail(&format!("nobody needed the approval of {approved}"));
        }
        // It touches something else as well, or a folder that isn't theirs yet.
        stays(&ran, &[]);
    }
    // The one folder is theirs and the other isn't yet, so a guarded file in there needs approval.
    for (message, fine) in [
        ("ours", false),
        ("ours\n\nApprove: vendor/Cargo.toml", true),
    ] {
        let (repo, base) = start();
        repo.write("studio/a.txt", "changed\n");
        repo.write("vendor/Cargo.toml", "# new\n");
        repo.commit_as(message);
        repo.write("rules.conf", &later);
        repo.commit();
        let ran = repo.change(&base);
        if fine {
            ran.ok();
        } else {
            ran.broken(&["vendor/Cargo.toml"]);
        }
        if ran.text.contains(" approves vendor/Cargo.toml") != fine {
            ran.fail("an approval in a commit of ours is told, and no other");
        }
        stays(&ran, &[]);
    }
}

/// Whatever kind of file ours is, and whatever the commit says.
#[test]
fn a_commit_with_a_file_of_ours_is_mixed_without_the_flag_too() {
    for path in [
        "docs/plain.txt",
        "docs/new.txt",
        "tests/x.rs",
        "tests/new.rs",
        "Cargo.toml",
        "core/heart.txt",
        "studio2/a.txt",
        "crates/studio/a.txt",
        "a.txt",
        "rules.conf",
    ] {
        for message in ["the code".into(), format!("tests: more\n\nApprove: {path}")] {
            println!("{path}: {message}");
            let (repo, base) = start();
            let conf = format!("{TESTS}{CONF}# changed\n");
            repo.write("studio/a.txt", "changed\n");
            repo.write(
                path,
                if path == "rules.conf" {
                    &conf
                } else {
                    "// changed\n"
                },
            );
            let commit = repo.commit_as(&message);
            let ran = repo.change(&base);
            mixes(&ran, &[(&commit, "studio")]);
            stays(&ran, &[]);
        }
    }
}

/// Only the mixed commit is broken, wherever it is, and every folder in it is named.
#[test]
fn a_mixed_commit_is_named_and_the_ones_around_it_are_fine() {
    for place in 0..4 {
        println!("place {place}");
        let (repo, base) = start();
        let mut fine = Vec::new();
        let mut mixed = String::new();
        for step in 0..4 {
            if step == place {
                repo.write("studio/b.txt", "changed\n");
                repo.write("site/tests/new.rs", TEST);
                repo.write("docs/plain.txt", "changed\n");
                mixed = repo.commit();
            } else if step % 2 == 0 {
                repo.write("docs/other.txt", &format!("{step}\n"));
                repo.commit();
            } else {
                repo.write("studio/a.txt", &format!("{step}\n"));
                fine.push(repo.commit());
            }
        }
        let ran = repo.change(&base);
        mixes(&ran, &[(&mixed, "studio"), (&mixed, "site")]);
        let fine: Vec<(&str, &str)> = fine.iter().map(|id| (id.as_str(), "studio")).collect();
        stays(&ran, &fine);
        assert_eq!(ran.lines().len(), 2, "{}", ran.text);
        assert!(ran.lines().is_sorted(), "{}", ran.text);
    }
}

/// Only our own critical file asks for level A.
#[test]
fn a_level_is_about_our_commits_only() {
    let (repo, base) = start();
    repo.write("studio/core/heart.txt", "new\n");
    let theirs = repo.commit();
    repo.write("docs/plain.txt", "changed\n");
    repo.commit();
    let at = |level: &str| repo.run(&["change", "--base", &base, "--level", level]);
    for level in ["A", "B", "C"] {
        at(level).ok();
    }
    fine_at_any_level(&repo.run(&["change", "--base", &base]));
    repo.write("core/heart.txt", "new\n");
    repo.commit();
    at("A").ok();
    for level in ["B", "C"] {
        let ran = at(level);
        ran.broken(&["core/heart.txt"]);
        stays(&ran, &[(&theirs, "studio")]);
        assert_eq!(ran.lines().len(), 1, "{}", ran.text);
    }
    let ran = repo.run(&["change", "--base", &base]);
    if ran.code != 0 || !ran.text.contains("level A") {
        ran.fail("our own file needs level A, and without `--level` nothing is broken");
    }
}

/// Otherwise somebody could take the line out and then mix.
#[test]
fn a_commit_is_mixed_whenever_the_line_was_there() {
    let with = format!("{TESTS}outside studio\n");
    // What the settings are in the base, in two commits and in the folder. The mixed commit comes
    // after the two.
    for settings in [
        [&with, TESTS, TESTS, TESTS],
        [TESTS, &with, TESTS, TESTS],
        [TESTS, TESTS, &with, TESTS],
        [TESTS, TESTS, TESTS, &with],
    ] {
        println!("{settings:?}");
        let (repo, base) = with_settings(&settings[..3]);
        repo.write("studio/a.txt", "changed\n");
        repo.write("docs/plain.txt", "changed\n");
        let mixed = repo.commit();
        repo.write("rules.conf", settings[3]);
        let ran = repo.change(&base);
        mixes(&ran, &[(&mixed, "studio")]);
        stays(&ran, &[]);
        // A line that's committed later counts just as much.
        repo.commit();
        mixes(&repo.change(&base), &[(&mixed, "studio")]);
    }
}

/// One commit for each of these settings. The first one is the base.
fn with_settings(settings: &[&str]) -> (Repo, String) {
    let (repo, _) = start();
    let commits: Vec<String> = settings
        .iter()
        .map(|conf| {
            repo.write("rules.conf", conf);
            repo.commit()
        })
        .collect();
    (repo, commits[0].clone())
}

// What a line excuses.

/// A line excuses only the commits right after it. One that's added later, one that was taken out
/// and one that nobody has committed excuse nothing.
#[test]
fn only_the_settings_right_before_a_commit_excuse_its_files() {
    let with = format!("{TESTS}outside studio\n");
    // What the settings are in the base, in two commits and in the folder, and whether a commit
    // after the two may have a test in there.
    for (settings, excused) in [
        ([TESTS, TESTS, &with, TESTS], true),
        ([&with, TESTS, &with, TESTS], true),
        ([&with, TESTS, TESTS, TESTS], false),
        ([TESTS, &with, TESTS, TESTS], false),
        ([&with, &with, TESTS, &with], false),
        // It's only there in the folder.
        ([TESTS, TESTS, TESTS, &with], false),
    ] {
        println!("{settings:?}");
        let (repo, base) = with_settings(&settings[..3]);
        repo.write("studio/tests/new.rs", TEST);
        let commit = repo.commit();
        repo.write("rules.conf", settings[3]);
        // It can also be the first commit after the base.
        for base in [base.as_str(), "HEAD~1"] {
            let ran = repo.change(base);
            if excused {
                ran.ok();
                stays(&ran, &[(&commit, "studio")]);
            } else {
                ran.broken(&["studio/tests/new.rs"]);
                stays(&ran, &[]);
            }
        }
    }
}

/// Lines that guard files, whatever folder they're in.
const GUARDED: &str = "protected rules.conf\nprotected **/Cargo.toml\ncritical **/core/**\n";

/// `rules change` with a level at which this file is wrong in a commit without a word about it. For
/// a critical one that's B, and for the others any.
fn guarded_change(repo: &Repo, base: &str, path: &str) -> Ran {
    let level = if path.contains("/core/") { "B" } else { "A" };
    repo.run(&["change", "--base", base, "--level", level])
}

const GUARDED_FILES: [&str; 3] = [
    "vendor/a/Cargo.toml",
    "vendor/a/tests/new.rs",
    "vendor/a/core/heart.txt",
];

/// Otherwise nobody would see that the owner's approval of the line lets an older change through.
#[test]
fn a_line_that_is_added_later_does_not_excuse_what_came_before() {
    for path in GUARDED_FILES {
        println!("{path}");
        let repo = Repo::git_with(&[("rules.conf", &format!("{TESTS}{GUARDED}"))]);
        let base = repo.commit();
        repo.write(path, "// ours\n");
        repo.commit();
        guarded_change(&repo, &base, path).broken(&[path]);
        let conf = format!("{TESTS}{GUARDED}outside vendor\n");
        repo.write("rules.conf", &conf);
        repo.commit_as("a new neighbour\n\nApprove: rules.conf");
        let ran = guarded_change(&repo, &base, path);
        ran.broken(&[path]);
        stays(&ran, &[]);
        // From here on it's theirs, and the first one is still wrong.
        repo.write(path, "// theirs\n");
        let theirs = repo.commit();
        let ran = guarded_change(&repo, &base, path);
        ran.broken(&[path]);
        stays(&ran, &[(&theirs, "vendor")]);
        assert_eq!(ran.lines().len(), 1, "{}", ran.text);
        for base in ["HEAD~1", "HEAD~2"] {
            let ran = guarded_change(&repo, base, path);
            ran.ok();
            stays(&ran, &[(&theirs, "vendor")]);
        }
    }
}

/// From then on it's a folder of ours, and it needs what every other folder needs.
#[test]
fn a_line_that_was_taken_out_does_not_excuse_what_comes_after() {
    let repo = Repo::git_with(&[
        ("rules.conf", &format!("{TESTS}{GUARDED}outside bench\n")),
        ("bench/x", "one\n"),
    ]);
    let base = repo.commit();
    // It's still theirs, even if a later line guards it.
    repo.write("bench/x", "two\n");
    let theirs = repo.commit();
    let conf = format!("{TESTS}{GUARDED}protected bench/**\n");
    repo.write("rules.conf", &conf);
    let line = repo.commit_as("now it's ours\n\nApprove: rules.conf");
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[(&theirs, "bench")]);
    repo.write("bench/x", "three\n");
    let ours = repo.commit();
    let ran = repo.change(&base);
    ran.broken(&["bench/x"]);
    stays(&ran, &[(&theirs, "bench")]);
    if ran.lines().len() != 1 || !ran.lines()[0].contains(&ours[..7]) {
        ran.fail(&format!("only {ours} is wrong"));
    }
    repo.change(&line).broken(&["bench/x"]);
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    repo.commit_as("change it\n\nApprove: bench/x");
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[(&theirs, "bench")]);
}

/// The line isn't there yet when the commit begins.
#[test]
fn the_commit_that_adds_a_line_is_not_excused_by_it() {
    for path in GUARDED_FILES {
        println!("{path}");
        let repo = Repo::git_with(&[("rules.conf", &format!("{TESTS}{GUARDED}"))]);
        let base = repo.commit();
        let conf = format!("{TESTS}{GUARDED}outside vendor\n");
        repo.write("rules.conf", &conf);
        repo.write(path, "// ours\n");
        let commit = repo.commit_as("a new neighbour\n\nApprove: rules.conf");
        let ran = guarded_change(&repo, &base, path);
        mixes(&ran, &[(&commit, "vendor")]);
        stays(&ran, &[]);
        if !ran.lines().iter().any(|line| mentions(line, path)) {
            ran.fail(&format!("{path} is judged like every other file"));
        }
    }
}

/// Then there's no line right before the first commits, whatever comes later.
#[test]
fn without_settings_in_the_base_nothing_is_excused() {
    let conf = format!("{TESTS}{GUARDED}outside vendor\n");
    for path in GUARDED_FILES.into_iter().chain(["vendor/a/plain.txt"]) {
        for committed in [true, false] {
            println!("{path}, committed: {committed}");
            let repo = Repo::git_with(&[("docs/plain.txt", "one\n")]);
            let base = repo.commit();
            repo.write(path, "// ours\n");
            repo.commit();
            repo.write("rules.conf", &conf);
            if committed {
                repo.commit_as("the settings\n\nApprove: rules.conf");
            }
            let ran = guarded_change(&repo, &base, path);
            stays(&ran, &[]);
            // A guarded file that isn't committed is wrong by itself.
            let mut names = vec![path; usize::from(!path.ends_with("plain.txt"))];
            if !committed {
                names.push("rules.conf");
            }
            if names.is_empty() {
                ran.ok();
            } else {
                ran.broken(&names);
            }
        }
    }
}

/// `rules.conf` is a file of ours like any other. Whoever adds a folder to it needs the approval,
/// and what's in the folder comes in another commit.
#[test]
fn the_commit_that_adds_the_line_is_one_of_ours() {
    let before = format!("{TESTS}protected rules.conf\n");
    let after = format!("{before}outside studio\n");
    let start = || {
        let repo = Repo::git_with(&[("rules.conf", &before), ("docs/plain.txt", "one\n")]);
        let base = repo.commit();
        repo.write("rules.conf", &after);
        (repo, base)
    };
    let agreed = "a new neighbour\n\nApprove: rules.conf";

    let (repo, base) = start();
    let line = repo.commit_as(agreed);
    let ran = repo.change(&base);
    ran.ok();
    ran.tells(&[(&line, " approves rules.conf")]);
    repo.write("studio/tests/new.rs", TEST);
    let theirs = repo.commit();
    let ran = repo.change(&base);
    ran.ok();
    ran.tells(&[
        (&line, " approves rules.conf"),
        (&theirs, " touches only outside folder studio"),
    ]);

    let (repo, base) = start();
    repo.commit();
    let ran = repo.change(&base);
    ran.broken(&["rules.conf"]);
    stays(&ran, &[]);

    let (repo, base) = start();
    repo.write("studio/a.txt", "one\n");
    let both = repo.commit_as(agreed);
    let ran = repo.change(&base);
    mixes(&ran, &[(&both, "studio")]);
    stays(&ran, &[]);
}

// Files that aren't committed.

#[test]
fn what_is_not_committed_there_is_left_out_of_a_change() {
    let (repo, _) = start();
    repo.write("docs/plain.txt", "changed\n");
    let base = repo.commit();
    repo.write("studio/a.txt", "changed\n");
    repo.write("studio/tests/old.rs", "// changed\n");
    repo.write("studio/tests/staged.rs", TEST);
    repo.write("studio/Cargo.toml", "changed\n");
    repo.git(&["add", "-A"]);
    repo.write("studio/tests/new.rs", TEST);
    repo.write("studio/deep/Cargo.toml", "new\n");
    repo.write("studio/core/heart.txt", "new\n");
    repo.write_bytes("studio/tests/bytes.rs", b"\xff\xfe");
    repo.link("../docs", "studio/linked");
    repo.link("a.txt", "studio/linked.rs");
    repo.remove("site/a.txt");
    for base in [base.as_str(), "HEAD~1"] {
        repo.change(base).ok();
        // Nothing critical was touched either.
        let ran = repo.run(&["change", "--base", base]);
        if ran.code != 0 || ran.text.contains("level A") {
            ran.fail("any level is fine here");
        }
    }
    // Everywhere else it still counts.
    repo.write("tests/new.rs", TEST);
    repo.write("deep/Cargo.toml", "new\n");
    repo.change(&base)
        .broken(&["tests/new.rs", "deep/Cargo.toml"]);
}

/// A file of ours that waits is no part of their commit, and a file of theirs is no part of ours.
#[test]
fn what_is_not_committed_is_never_mixed_in() {
    let waits: [fn(&Repo); 5] = [
        |repo| repo.write("docs/plain.txt", "changed\n"),
        |repo| repo.write("docs/new.txt", "new\n"),
        |repo| {
            repo.write("docs/new.txt", "new\n");
            repo.git(&["add", "-A"]);
        },
        |repo| repo.remove("docs/plain.txt"),
        |repo| repo.write("core/heart.txt", "new\n"),
    ];
    for (number, wait) in waits.iter().enumerate() {
        println!("wait {number}");
        let (repo, base) = start();
        repo.write("studio/a.txt", "changed\n");
        let commit = repo.commit();
        wait(&repo);
        let ran = repo.change(&base);
        ran.ok();
        stays(&ran, &[(&commit, "studio")]);
        // Ours is still judged as ever.
        repo.write("tests/new.rs", TEST);
        let ran = repo.change(&base);
        ran.broken(&["tests/new.rs"]);
        stays(&ran, &[(&commit, "studio")]);
    }
    let (repo, base) = start();
    repo.write("docs/plain.txt", "changed\n");
    repo.commit();
    repo.write("studio/a.txt", "changed\n");
    repo.write("site/tests/new.rs", TEST);
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[]);
}

#[test]
fn the_tests_of_another_project_do_not_have_to_run() {
    let (repo, _) = start();
    repo.tests(&[]).ok();
    repo.write("studio/tests/new.rs", TEST);
    repo.write("studio/src/tests.rs", TEST);
    repo.write("studio/src/a.rs", TEST);
    repo.write("studio/src/b.rs", "#[path = \"c.rs\"]\nmod c;\n");
    repo.write("studio/src/open.rs", "fn a( {\n");
    repo.write_bytes("studio/src/bytes.rs", b"\xff\xfe");
    repo.link("a.rs", "studio/src/linked.rs");
    repo.link("../docs", "studio/linked");
    repo.tests(&[]).ok();
    repo.git(&["add", "-A"]);
    repo.tests(&[]).ok();
    repo.commit();
    repo.tests(&[]).ok();
    // No line can name a test there.
    let conf = format!("{TESTS}{CONF}ignored studio/tests/old.rs::lost\n");
    repo.write("rules.conf", &conf);
    repo.tests(&[]).broken(&["studio/tests/old.rs::lost"]);
}

/// Their tests don't count, whether a test covers a case or names one that doesn't exist.
#[test]
fn the_tests_of_another_project_cover_no_case() {
    let repo = Repo::new();
    let covers = |case: &str| format!("// covers: {case}\n{TEST}");
    repo.write("rules.conf", "outside studio\n");
    repo.write("plan.md", "| Piece | Needs |\n|---|---|\n| 1.1 One | |\n");
    repo.write("cases.md", "| Case | Piece |\n|---|---|\n| One | 1.1 |\n");
    repo.write("finished", "1.1\n");
    repo.write("suite/a.rs", &covers("One"));
    repo.write("studio/deep/a.rs", "// nothing\n");
    let run = |folders: &[&str]| {
        let words = "cases --pieces plan.md --table cases.md --finished finished --covers";
        let words: Vec<&str> = words.split(' ').chain(folders.iter().copied()).collect();
        repo.run(&words)
    };
    run(&["suite", "studio"]).ok();
    repo.write("studio/deep/b.rs", &covers("Long gone"));
    repo.write("studio/open.rs", "fn a( {\n");
    repo.link("deep/a.rs", "studio/linked.rs");
    run(&["suite", "studio"]).ok();
    run(&["studio/deep", "suite"]).ok();
    // What's in there isn't looked at, so nobody knows whether it's there.
    run(&["suite", "studio/gone"]).ok();
    run(&["studio/deep/er/gone", "suite"]).ok();
    run(&["suite", "gone"]).wrong();
    // This one is ours, on a way that isn't its name.
    run(&["studio/../suite"]).wrong();
    run(&["suite", "studio/gone/../../suite"]).wrong();
    repo.write("suite/a.rs", "// nothing\n");
    repo.write("studio/deep/a.rs", &covers("One"));
    run(&["suite", "studio"]).broken(&["One"]);
    run(&["suite", "studio/deep"]).broken(&["One"]);
    repo.write("rules.conf", "outside studio site\n");
    run(&["suite"]).wrong();
    repo.while_unreadable("", || run(&["suite"]).wrong());
}

// Which folder it is.

#[test]
fn a_folder_with_a_name_like_it_is_not_that_folder() {
    // `Studio` has to be alone, because a Mac would open it as `studio`.
    let names = [
        "studio2",
        "my-studio",
        "studio.old",
        "crates/studio",
        "Studio",
    ];
    let files: Vec<String> = names
        .iter()
        .map(|name| format!("{name}/tests/lost.rs"))
        .collect();
    let repo = Repo::ran(
        &[("tests/x.rs", "#[test]\nfn adds() {}\n")],
        &[("tests/x.rs", &["adds"])],
    );
    repo.write("rules.conf", &format!("{TESTS}outside studio\n"));
    let base = repo.commit();
    for file in &files {
        repo.write(file, TEST);
    }
    let tests: Vec<String> = files.iter().map(|file| format!("{file}::lost")).collect();
    let tests: Vec<&str> = tests.iter().map(String::as_str).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    repo.tests(&[]).broken(&tests);
    repo.change(&base).broken(&files);
    repo.commit_as("tests: new ones");
    repo.change(&base).ok();
    repo.tests(&[]).broken(&tests);
}

/// Every command that reads the settings, on a repository with this line, a table of cases and a
/// workspace.
fn all_with(repo: &Repo, line: &str) -> [Ran; 5] {
    println!("{line}");
    repo.write("rules.conf", &format!("{TESTS}layer 1 small\n{line}\n"));
    repo.write(
        "../plan.md",
        "| Piece | Needs |\n|---|---|\n| 1.1 One | |\n",
    );
    repo.write(
        "../cases.md",
        "| Case | Piece |\n|---|---|\n| One | 1.1 |\n",
    );
    repo.write("../finished", "");
    repo.lock();
    let base = repo.commit();
    let words = "cases --pieces ../plan.md --table ../cases.md --finished ../finished --covers";
    let words: Vec<&str> = words.split(' ').chain(["tests"]).collect();
    [
        repo.run(&["layers"]),
        repo.run(&["dependencies"]),
        repo.tests(&[]),
        repo.change(&base),
        repo.run(&words),
    ]
}

/// A crate at the top with a target, which cargo needs to read it.
fn crate_at_the_top() -> Repo {
    let repo = Repo::ran(
        &[("tests/x.rs", "#[test]\nfn adds() {}\n")],
        &[("tests/x.rs", &["adds"])],
    );
    repo.write("src/lib.rs", "");
    repo
}

/// The line is for one folder at the top, written as the disk has it.
#[test]
fn a_line_that_names_no_folder_at_the_top_is_an_error() {
    let repo = crate_at_the_top();
    repo.write("studio/a.txt", "one\n");
    repo.write("crates/studio/a.txt", "one\n");
    for name in [
        "crates/studio",
        "stud*",
        "*",
        "**",
        ".",
        "studio/",
        "studio/**",
        "/studio",
        "./studio",
        "..",
        "../studio",
    ] {
        for ran in all_with(&repo, &format!("outside {name}")) {
            ran.wrong();
        }
    }
}

#[test]
fn a_folder_that_is_not_there_and_two_lines_for_one_are_fine() {
    let repo = crate_at_the_top();
    for ran in all_with(&repo, "outside studio\noutside site") {
        ran.ok();
    }
    repo.write("studio/tests/new.rs", TEST);
    for ran in all_with(&repo, "outside studio\noutside site\noutside studio") {
        ran.ok();
    }
}

/// Such a thing could lead to our own files, or be one of them.
#[test]
fn a_link_or_a_file_with_the_name_of_the_folder_is_refused() {
    let puts: [fn(&Repo); 4] = [
        |repo| repo.write("studio", "one\n"),
        |repo| repo.link("docs", "studio"),
        |repo| repo.link("../elsewhere", "studio"),
        |repo| repo.link("gone", "studio"),
    ];
    for (number, put) in puts.iter().enumerate() {
        println!("put {number}");
        // It was always there, and nothing changed.
        let repo = crate_at_the_top();
        repo.write("docs/a.txt", "one\n");
        repo.write("../elsewhere/a.txt", "one\n");
        put(&repo);
        let [layers, dependencies, tests, change, cases] = all_with(&repo, "outside studio");
        layers.ok();
        dependencies.ok();
        tests.wrong();
        change.broken(&["studio"]);
        cases.wrong();
        // It takes the place of a folder that was there.
        for committed in [false, true] {
            println!("committed: {committed}");
            let (repo, base) = start();
            std::fs::remove_dir_all(repo.dir().join("studio")).unwrap();
            put(&repo);
            if committed {
                repo.commit();
            }
            repo.change(&base).broken(&["studio"]);
            let ran = allowed(&repo, &base);
            if ran.code != 1 || !ran.text.contains("studio") {
                ran.fail("`studio` isn't a folder any more");
            }
            repo.tests(&[]).wrong();
        }
    }
}

/// Git says nothing about it then, and it could still lead anywhere.
#[test]
fn such_a_link_or_file_is_refused_even_if_git_ignores_it() {
    let puts: [fn(&Repo); 3] = [
        |repo| repo.link("docs", "studio"),
        |repo| repo.link("gone", "studio"),
        |repo| repo.write("studio", "one\n"),
    ];
    for (number, put) in puts.iter().enumerate() {
        println!("put {number}");
        let repo = crate_at_the_top();
        repo.write("docs/a.txt", "one\n");
        repo.write(".gitignore", "/studio\n");
        put(&repo);
        let [_, _, tests, change, cases] = all_with(&repo, "outside studio");
        assert_eq!(repo.git(&["status", "--porcelain"]), "");
        assert_eq!(repo.git(&["ls-files", "studio"]), "");
        tests.wrong();
        change.broken(&["studio"]);
        cases.wrong();
        let ran = allowed(&repo, "HEAD");
        if ran.code != 1 || !ran.text.contains("studio") {
            ran.fail("`studio` isn't a folder");
        }
    }
}

/// The crates of the repository would be built from files whose changes nobody checks here.
#[test]
fn a_crate_from_a_folder_can_not_be_in_it() {
    let repo = crate_at_the_top();
    for folder in ["studio", "studio/app", "studio/deep/er/app"] {
        repo.package(folder, "app", "0.1.0", "license = \"MIT\"", "");
        let line = format!("path_dependency app {folder} MIT");
        for lines in [
            format!("outside site\noutside studio\n{line}"),
            format!("{line}\noutside site\noutside studio"),
        ] {
            for ran in all_with(&repo, &lines) {
                ran.wrong();
            }
        }
    }
    // These are other folders.
    for folder in [
        "studio2/app",
        "vendor/studio",
        "vendor/studio/app",
        "../studio/app",
    ] {
        let line = format!("path_dependency app {folder} MIT\noutside studio");
        let [layers, dependencies, ..] = all_with(&repo, &line);
        layers.ok();
        // Nobody uses it, and that's all that's wrong.
        dependencies.broken(&["app"]);
    }
}

// What's inside.

/// A crate with this line, and another repository in the folder with a test in it that never ran.
/// Its path and its last commit come too.
fn with_another_repository() -> (Repo, String, String) {
    let repo = crate_at_the_top();
    for ran in all_with(&repo, "outside studio") {
        ran.ok();
    }
    repo.write("studio/inner/tests/new.rs", TEST);
    let inner = repo.dir().join("studio/inner");
    let inner = inner.to_str().unwrap();
    repo.git(&["-C", inner, "init", "-q", "-b", "main"]);
    not_looked_at(&repo);
    repo.git(&["-C", inner, "add", "-A"]);
    repo.git(&["-C", inner, "commit", "-q", "-m", "inside"]);
    let last = repo.git(&["-C", inner, "rev-parse", "HEAD"]);
    (repo, inner.into(), last)
}

/// Whatever is in the folder and isn't committed, nobody says anything about it.
#[track_caller]
fn not_looked_at(repo: &Repo) {
    repo.change("HEAD").ok();
    repo.tests(&[]).ok();
}

/// It's committed as it is in git's index, and that commit stays in the folder like any other.
#[track_caller]
fn committing_it_stays_in_the_folder(repo: &Repo) {
    not_looked_at(repo);
    let base = repo.git(&["rev-parse", "HEAD"]);
    let commit = repo.commit_index();
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[(&commit, "studio")]);
    fine_at_any_level(&allowed(repo, &base));
    not_looked_at(repo);
}

/// In a folder of our own this is an error, because nobody can see what's in it.
#[test]
fn another_repository_in_it_is_not_looked_at() {
    let (repo, _, _) = with_another_repository();
    not_looked_at(&repo);
}

/// Git warns about such a folder, and elsewhere a warning is an error.
#[test]
fn a_folder_in_it_that_nobody_can_open_is_not_looked_at() {
    let repo = crate_at_the_top();
    repo.write("studio/known/tests/new.rs", TEST);
    let unknown = "studio/unknown/tests/new.rs";
    for ran in all_with(&repo, "outside studio") {
        ran.ok();
    }
    repo.write(unknown, TEST);
    let words = "cases --pieces ../plan.md --table ../cases.md --finished ../finished --covers tests studio studio/known studio/unknown/tests";
    let words: Vec<&str> = words.split(' ').collect();
    for closed in ["studio/known", "studio/known/tests", "studio/unknown"] {
        println!("{closed}");
        let all = || {
            [
                repo.change("HEAD"),
                allowed(&repo, "HEAD"),
                repo.tests(&[]),
                repo.run(&words),
            ]
        };
        let [change, flagged, tests, cases] = repo.while_unreadable(closed, all);
        change.ok();
        fine_at_any_level(&flagged);
        tests.ok();
        cases.ok();
    }
}

/// It can have changes and commits of its own, and it doesn't have to be on the disk.
#[test]
fn a_submodule_in_it_is_not_looked_at() {
    let (repo, inner, last) = with_another_repository();
    repo.index_entry("160000", &last, b"studio/inner");
    committing_it_stays_in_the_folder(&repo);
    repo.write("studio/inner/tests/new.rs", "// changed\n");
    not_looked_at(&repo);
    repo.git(&["-C", &inner, "commit", "-q", "-a", "-m", "more"]);
    not_looked_at(&repo);
    repo.index_entry("160000", &last, b"studio/gone");
    committing_it_stays_in_the_folder(&repo);
}

/// The folder has no line before the commit, so the repository in it is in a folder of ours.
#[test]
fn a_submodule_in_a_folder_that_is_not_excused_is_an_error() {
    let with = format!("{TESTS}outside vendor\n");
    // What the settings are before the commit, in the next one and in the folder.
    for settings in [
        [TESTS, &with, &with],
        [TESTS, TESTS, &with],
        [TESTS, &with, TESTS],
    ] {
        println!("{settings:?}");
        let (repo, base) = with_settings(&[&with, settings[0]]);
        repo.index_entry("160000", &base, b"vendor/inner");
        repo.commit_index();
        repo.write("rules.conf", settings[1]);
        repo.git(&["add", "rules.conf"]);
        repo.commit_index();
        repo.write("rules.conf", settings[2]);
        repo.change(&base).wrong();
        repo.change("HEAD~2").wrong();
    }
}

/// Git has one entry for all of it then, with the name of the folder.
#[test]
fn a_folder_that_is_a_submodule_counts_like_any_other() {
    let repo = crate_at_the_top();
    for ran in all_with(&repo, "outside studio") {
        ran.ok();
    }
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.index_entry("160000", &base, b"studio");
    committing_it_stays_in_the_folder(&repo);
    repo.index_entry("160000", &base, b"studio");
    repo.write("docs/plain.txt", "one\n");
    repo.git(&["add", "docs"]);
    let base = repo.git(&["rev-parse", "HEAD~1"]);
    let commit = repo.commit_index();
    let ran = repo.change("HEAD~1");
    ran.ok();
    stays(&ran, &[]);
    // Both in one commit.
    repo.git(&["reset", "-q", "--soft", &base]);
    let both = repo.commit_index();
    assert_ne!(commit, both);
    mixes(&repo.change(&base), &[(&both, "studio")]);
}

/// Git's warning names the folder, and with some of these names it nearly says `'studio/`.
#[test]
fn a_folder_of_ours_that_nobody_can_open_is_an_error_whatever_its_name() {
    let repo = crate_at_the_top();
    for ran in all_with(&repo, "outside studio") {
        ran.ok();
    }
    for folder in [
        "studio2",
        "studi",
        "my-studio",
        "studio ",
        "studio'",
        "'studio",
        "'studio'",
        "\"studio\"",
        "studio\n",
        "\nstudio",
        "a\nstudio",
        "a 'studio",
        "deep/studio",
        "studio'/studio",
        // As if a second warning began here, about a folder of the other project.
        "a': Permission denied\nwarning: could not open directory 'studio/known",
    ] {
        println!("{folder:?}");
        repo.write(&format!("{folder}/a.txt"), "one\n");
        let all = || [repo.change("HEAD"), allowed(&repo, "HEAD"), repo.tests(&[])];
        for ran in repo.while_unreadable(folder, all) {
            ran.wrong();
        }
        let top = folder.split('/').next().unwrap();
        std::fs::remove_dir_all(repo.dir().join(top)).unwrap();
    }
}

/// A Mac can't have such a name on its disk, and git can.
#[test]
fn a_name_in_it_that_is_not_text_is_not_looked_at() {
    let repo = crate_at_the_top();
    for ran in all_with(&repo, "outside studio") {
        ran.ok();
    }
    let blob = repo.git(&["hash-object", "-w", "tests/x.rs"]);
    repo.index_entry("100644", &blob, b"studio/tests/\xff.rs");
    committing_it_stays_in_the_folder(&repo);
    // One more, beside the one that's there.
    repo.index_entry("100644", &blob, b"studio/\xfe/a.rs");
    committing_it_stays_in_the_folder(&repo);
}

// Which lines count.

/// For what isn't committed, only the settings in today's commit do. A line that nobody has
/// committed takes nothing out, and neither does one that was there once.
#[test]
fn only_the_line_of_the_last_commit_leaves_files_out_of_a_change() {
    let with = format!("{TESTS}outside studio\n");
    // The settings in the base, in today's commit and in the folder, and whether the line counts.
    for (settings, counts) in [
        ([TESTS, TESTS, &with], false),
        ([&with, TESTS, TESTS], false),
        ([&with, TESTS, &with], false),
        ([TESTS, &with, TESTS], true),
        ([&with, &with, TESTS], true),
    ] {
        println!("{settings:?}");
        let (repo, _) = start();
        repo.write("rules.conf", settings[0]);
        let base = repo.commit();
        repo.write("rules.conf", settings[1]);
        repo.commit();
        repo.write("rules.conf", settings[2]);
        repo.write("studio/tests/new.rs", TEST);
        let ran = repo.change(&base);
        if counts {
            ran.ok();
        } else {
            ran.broken(&["studio/tests/new.rs"]);
        }
    }
}

/// None of these signs means anything in the line. Each name has a second folder beside it that
/// it could mean if one did.
#[test]
fn a_name_with_special_signs_is_that_folder_and_no_other() {
    for (name, other) in [
        ("[s]", "s"),
        ("q?", "qa"),
        ("!x", "x"),
        ("^x", "x"),
        (":x", "x"),
        (":!x", "a"),
        ("-x", "x"),
        ("a\\b", "ab"),
        ("{a,b}", "a"),
        ("it's", "its"),
        ("\"x\"", "x"),
        ("$x", "x"),
        ("a.b", "axb"),
    ] {
        println!("{name} and {other}");
        let repo = crate_at_the_top();
        for ran in all_with(&repo, &format!("outside {name}")) {
            ran.ok();
        }
        let base = repo.git(&["rev-parse", "HEAD"]);
        let theirs = format!("{name}/tests/new.rs");
        let ours = format!("{other}/tests/new.rs");
        // Not committed.
        repo.write(&theirs, TEST);
        not_looked_at(&repo);
        repo.while_unreadable(name, || not_looked_at(&repo));
        repo.write(&ours, TEST);
        repo.change("HEAD").broken(&[&ours]);
        repo.tests(&[]).broken(&[&format!("{ours}::lost")]);
        for ran in repo.while_unreadable(other, || [repo.change("HEAD"), repo.tests(&[])]) {
            ran.wrong();
        }
        // Each in a commit of its own, and then both in one.
        repo.git(&["--literal-pathspecs", "add", "--", name]);
        let commit = repo.commit_index();
        repo.commit_as("tests: ours");
        let ran = repo.change(&base);
        ran.ok();
        stays(&ran, &[(&commit, name)]);
        repo.write(&theirs, "// changed\n");
        repo.write(&format!("{other}/a.txt"), "one\n");
        let both = repo.commit();
        mixes(&repo.change(&base), &[(&both, name)]);
    }
}

#[test]
fn a_line_has_exactly_one_folder() {
    let repo = Repo::workspace("");
    repo.member("low", "");
    repo.lock();
    let run = |line: &str| {
        repo.write("rules.conf", &format!("layer 1 low\n{line}\n"));
        [repo.run(&["layers"]), repo.run(&["dependencies"])]
    };
    for ran in run("outside studio # Go code\noutside site") {
        ran.ok();
    }
    for line in ["outside", "outside # studio", "outside studio site"] {
        println!("{line}");
        for ran in run(line) {
            ran.wrong();
        }
    }
}

// What it can't be.

/// Nobody would look at the files that the other line is there for.
#[test]
fn a_folder_with_files_that_another_line_names_is_an_error() {
    let repo = crate_at_the_top();
    for kind in ["critical", "protected", "tests"] {
        for path in ["studio/**", "studio/deep/a.txt", "studio/*/b", "studio"] {
            for ran in all_with(&repo, &format!("outside studio\n{kind} {path}")) {
                ran.wrong();
            }
        }
        // The order means nothing, and neither do the other lines.
        let lines = format!("{kind} studio/**\noutside site\n{kind} docs/**\noutside studio");
        for ran in all_with(&repo, &lines) {
            ran.wrong();
        }
    }
}

/// On a Mac it's the same folder, whichever letters the two lines have.
#[test]
fn other_letters_make_no_other_folder_for_that() {
    let repo = crate_at_the_top();
    for (folder, first) in SAME {
        for (outside, pattern) in [(folder, first), (first, folder)] {
            let line = format!("outside {outside}\ncritical {pattern}/*/src/**");
            for ran in all_with(&repo, &line) {
                ran.wrong();
            }
        }
    }
    for kind in ["critical", "protected", "tests"] {
        for ran in all_with(&repo, &format!("{kind} crates/*/src/**\noutside Crates")) {
            ran.wrong();
        }
    }
    // These are other names on every disk.
    let line = "outside Crate\noutside CRATES2\noutside \u{133}\n\
                critical crates/**\nprotected ij/**\ntests **/crate/**";
    for ran in all_with(&repo, line) {
        ran.ok();
    }
    // An older version of the file has both.
    let both = format!("{TESTS}critical crates/**\noutside CRATES\n");
    let (repo, base) = with_settings(&[TESTS, &both, TESTS]);
    let bad = repo.git(&["rev-parse", "HEAD~1"]);
    repo.change(&base).wrong_in(Some(&bad));
}

/// The line is for `studio`. Other letters are a folder of ours, and there more is checked.
#[test]
fn a_folder_in_other_letters_is_not_excused() {
    for folder in ["Studio", "\u{17f}tudio", "STUDIO", "\u{fb06}udio"] {
        println!("{folder}");
        let repo = Repo::git_with(&[("rules.conf", &format!("{TESTS}{CONF}"))]);
        let base = repo.commit();
        let file = format!("{folder}/Cargo.toml");
        repo.write(&file, &manifest("studio"));
        repo.change(&base).broken(&[&file]);
        repo.commit();
        let ran = repo.change(&base);
        ran.broken(&[&file]);
        stays(&ran, &[]);
        // With both in one commit it's mixed. The disk may not tell them apart, but git does.
        let id = repo.git(&["hash-object", "-w", &file]);
        repo.index_entry("100644", &id, b"studio/a.txt");
        repo.index_entry("100644", &id, format!("{folder}/a.txt").as_bytes());
        let mixed = repo.commit_index();
        mixes(&repo.change(&base), &[(&mixed, "studio")]);
    }
}

/// A pattern for any folder doesn't name this one, and one for another folder doesn't either.
#[test]
fn a_line_for_any_folder_or_for_another_one_is_fine_beside_it() {
    let repo = crate_at_the_top();
    repo.write("studio/a.txt", "one\n");
    let mut lines = String::from("outside studio");
    for kind in ["critical", "protected", "tests"] {
        for path in [
            "**/Cargo.lock",
            "**/studio/**",
            "*/a.txt",
            "*/studio/**",
            "studio2/**",
            "studio2",
            "stud/**",
            "my-studio/**",
            "docs/studio/**",
            "studio.txt",
        ] {
            lines += &format!("\n{kind} {path}");
        }
    }
    for ran in all_with(&repo, &lines) {
        ran.ok();
    }
}

/// Today's file can be fine, and one from before has both.
#[test]
fn both_in_one_older_version_is_an_error_too() {
    let both = format!("{TESTS}critical studio/**\noutside studio\n");
    // The settings in the base, in two commits and in the folder.
    for (settings, commit) in [
        ([&both, TESTS, TESTS, TESTS], Some("HEAD~2")),
        ([TESTS, &both, TESTS, TESTS], Some("HEAD~1")),
        ([TESTS, TESTS, TESTS, &both], None),
    ] {
        println!("{settings:?}");
        let (repo, base) = with_settings(&settings[..3]);
        repo.write("rules.conf", settings[3]);
        let commit = commit.map(|name| repo.git(&["rev-parse", name]));
        repo.change(&base).wrong_in(commit.as_deref());
    }
}

/// A folder can become theirs, or ours. Each version of the file is fine on its own.
#[test]
fn one_line_in_one_version_and_one_in_another_is_fine() {
    let theirs = format!("{TESTS}outside studio\n");
    for kind in ["critical", "protected", "tests"] {
        let ours = format!("{TESTS}{kind} studio/**\n");
        for settings in [[&ours, &theirs], [&theirs, &ours]] {
            println!("{settings:?}");
            let (repo, base) = with_settings(&[settings[0]]);
            repo.write("rules.conf", settings[1]);
            repo.change(&base).ok();
            repo.commit();
            repo.change(&base).ok();
        }
    }
}

// Crates in it.

/// `change` says nothing about its files, so the other commands have to.
#[test]
fn a_crate_of_another_project_can_not_join_unnoticed() {
    let uses = "[dependencies]\napp = { path = \"../../studio/app\" }";
    let start = |more: &str, low: &str| {
        let repo = Repo::workspace("layer 1 low\noutside studio\n");
        repo.write(
            "Cargo.toml",
            &format!("[workspace]\nresolver = \"3\"\n{more}\n"),
        );
        repo.member("low", low);
        repo.package("studio/app", "app", "0.1.0", "license = \"MIT\"", "");
        repo.lock();
        repo
    };
    start("members = [\"crates/*\"]\nexclude = [\"studio\"]", "")
        .run(&["layers"])
        .ok();
    // It's a member by its name, or because another one uses it.
    for (members, low) in [
        ("members = [\"crates/*\", \"studio/app\"]", ""),
        ("members = [\"crates/*\"]", uses),
    ] {
        println!("{members}");
        start(members, low).run(&["layers"]).broken(&["app"]);
    }
    // It has a layer now. The place is still wrong, however deep it is.
    for folder in ["studio/low", "studio/crates/low"] {
        let repo = Repo::workspace("layer 1 low\noutside studio\n");
        repo.write(
            "Cargo.toml",
            &format!("[workspace]\nresolver = \"3\"\nmembers = [\"{folder}\"]\n"),
        );
        repo.package(folder, "low", "0.1.0", "", "");
        repo.lock();
        repo.run(&["layers"]).broken(&["low"]);
        // In a folder of ours it's fine, even if the name begins the same.
        repo.write(
            "rules.conf",
            "layer 1 low\noutside stud\noutside low\noutside crates\n",
        );
        repo.run(&["layers"]).ok();
    }
    // It's no member, and still a part of what gets built.
    start("members = [\"crates/*\"]\nexclude = [\"studio\"]", uses)
        .run(&["dependencies"])
        .broken(&["app"]);
}

#[test]
fn allow_outside_passes_only_when_every_change_stays_in_outside_folders() {
    let (repo, base) = start();
    repo.write("studio/a.txt", "changed\n");
    repo.write("studio/tests/old.rs", "// changed\n");
    repo.write("studio/Cargo.toml", "[package]\nname = \"s\"\n");
    let first = repo.commit();
    repo.write("site/a.txt", "changed too\n");
    let second = repo.commit();

    // Without the flag, both commits are fine too, each by itself.
    let ran = repo.change(&base);
    ran.ok();
    stays(&ran, &[(&first, "studio"), (&second, "site")]);

    // With `--allow-outside`, a pure sibling branch passes.
    let ran = repo.run(&["change", "--base", &base, "--allow-outside"]);
    assert_eq!(
        (ran.code, ran.lines()),
        (0, vec!["change: any level is fine", "change: ok"])
    );
    ran.tells(&[]);
    let ran = repo.run(&["change", "--base", &base, "--level", "C", "--allow-outside"]);
    ran.ok();
    ran.tells(&[]);

    // Bad invocations of the flag give 2.
    repo.run(&["change", "--base", &base, "--allow-outside", "yes"])
        .wrong();
    repo.run(&[
        "change",
        "--base",
        &base,
        "--allow-outside",
        "--allow-outside",
    ])
    .wrong();

    // Mixing an uncommitted engine file makes the range fail.
    repo.write("docs/plain.txt", "mixed\n");
    let ran = repo.run(&["change", "--base", &base, "--allow-outside"]);
    assert_eq!(ran.code, 1, "{}", ran.text);
    assert!(
        ran.text
            .contains("mixes outside folder studio with engine files"),
        "{}",
        ran.text
    );
    assert!(
        ran.text
            .contains("mixes outside folder site with engine files"),
        "{}",
        ran.text
    );

    // Mixing a committed engine file makes the range fail too.
    let third = repo.commit();
    let ran = repo.run(&["change", "--base", &base, "--allow-outside"]);
    assert_eq!(ran.code, 1, "{}", ran.text);
    assert!(ran.text.contains(&first[..12]), "{}", ran.text);
    assert!(ran.text.contains(&second[..12]), "{}", ran.text);
    assert!(!ran.text.contains(&third[..12]), "{}", ran.text);
}

/// `rules change` with the flag. It never says which folders a commit stayed in, since nothing else
/// could pass.
#[track_caller]
fn allowed(repo: &Repo, base: &str) -> Ran {
    let ran = repo.run(&["change", "--base", base, "--allow-outside"]);
    stays(&ran, &[]);
    ran
}

/// Everything holds, and no level is too low for it.
#[track_caller]
fn fine_at_any_level(ran: &Ran) {
    if ran.code != 0 || ran.lines() != ["change: any level is fine", "change: ok"] {
        ran.fail("everything changed in folders of other projects, and that's allowed");
    }
}

/// One commit with a file from there and one of ours, whatever kind of file ours is and whatever
/// the commit says.
#[test]
fn a_commit_with_both_kinds_of_files_is_mixed() {
    for path in [
        "docs/plain.txt",
        "docs/new.txt",
        "tests/x.rs",
        "tests/new.rs",
        "Cargo.toml",
        "core/heart.txt",
        "studio2/a.txt",
        "crates/studio/a.txt",
        "a.txt",
    ] {
        for message in ["the code".into(), format!("tests: more\n\nApprove: {path}")] {
            println!("{path}: {message}");
            let (repo, base) = start();
            repo.write("studio/a.txt", "changed\n");
            repo.write(path, "// changed\n");
            let commit = repo.commit_as(&message);
            mixes(&allowed(&repo, &base), &[(&commit, "studio")]);
        }
    }
    // Out of it and into it.
    for (from, to) in [
        ("studio/a.txt", "docs/a.txt"),
        ("docs/plain.txt", "studio/plain.txt"),
    ] {
        println!("{from} to {to}");
        let (repo, base) = start();
        repo.rename(from, to);
        let commit = repo.commit();
        mixes(&allowed(&repo, &base), &[(&commit, "studio")]);
    }
}

/// Our file is in a commit of its own, before or after the other one, and the commit is right by
/// itself: the test has its subject, and the guarded file its approval.
#[test]
fn a_commit_of_ours_beside_one_from_there_is_mixed() {
    for (path, message) in [
        ("docs/plain.txt", "the code"),
        ("tests/x.rs", "tests: one more\n\nApprove: tests/x.rs"),
        ("tests/new.rs", "tests: one more"),
        ("deep/Cargo.toml", "agreed\n\nApprove: deep/Cargo.toml"),
    ] {
        for first in [true, false] {
            println!("{path}, first: {first}");
            let (repo, base) = start();
            let ours = || {
                repo.write(path, "// changed\n");
                repo.commit_as(message);
            };
            if first {
                ours();
                let ran = allowed(&repo, &base);
                if ran.code != 0 {
                    ran.fail("only files of ours changed, and the commit is right");
                }
            }
            repo.write("studio/a.txt", "changed\n");
            let commit = repo.commit();
            if !first {
                fine_at_any_level(&allowed(&repo, &base));
                ours();
            }
            mixes(&allowed(&repo, &base), &[(&commit, "studio")]);
        }
    }
}

/// One line for each commit and folder, however far away the file of ours is. The names of the
/// files there fit `tests`, `protected` and `critical` lines, and nobody approved them.
#[test]
fn every_commit_from_there_is_named_as_mixed() {
    let (repo, base) = start();
    repo.write("studio/tests/new.rs", TEST);
    repo.write("studio/Cargo.toml", "# changed\n");
    let first = repo.commit();
    repo.remove("studio/tests/old.rs");
    repo.write("site/core/heart.txt", "new\n");
    let second = repo.commit();
    repo.write("site/deep/Cargo.toml", "# new\n");
    let third = repo.commit();
    fine_at_any_level(&allowed(&repo, &base));
    repo.run(&["change", "--base", &base, "--level", "C", "--allow-outside"])
        .ok();
    let mut expected = vec![
        (first.as_str(), "studio"),
        (&second, "studio"),
        (&second, "site"),
        (&third, "site"),
    ];
    // A fourth one with only a file of ours, and in its place one with both.
    repo.write("docs/plain.txt", "changed\n");
    repo.commit();
    let ran = allowed(&repo, &base);
    mixes(&ran, &expected);
    assert!(ran.lines().is_sorted(), "{}", ran.text);
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    repo.write("studio/a.txt", "changed\n");
    let fourth = repo.commit();
    expected.push((&fourth, "studio"));
    mixes(&allowed(&repo, &base), &expected);
}

/// The message is somebody else's with the flag too. Only a subject for tests is told.
#[test]
fn approvals_in_a_commit_from_there_are_not_looked_at_with_the_flag_either() {
    for path in [
        "studio/a.txt",
        "studio/Cargo.toml",
        "deep/Cargo.toml",
        "docs/plain.txt",
        "gone.txt",
    ] {
        for subject in ["theirs", "tests: theirs"] {
            println!("{path}: {subject}");
            let (repo, base) = start();
            repo.write("studio/a.txt", "changed\n");
            repo.write("studio/Cargo.toml", "# changed\n");
            let message = format!("{subject}\n\nApprove: {path}");
            let theirs = repo.commit_as(&message);
            let about_tests = format!(": {subject}");
            let told = |commit| {
                let is_for_tests = subject.starts_with("tests:");
                Vec::from_iter(is_for_tests.then_some((commit, about_tests.as_str())))
            };
            let ran = allowed(&repo, &base);
            fine_at_any_level(&ran);
            ran.tells(&told(theirs.as_str()));
            // A commit of ours breaks the range, and the approval still isn't what's wrong.
            repo.write("docs/other.txt", "ours\n");
            repo.commit();
            let ran = allowed(&repo, &base);
            mixes(&ran, &[(&theirs, "studio")]);
            ran.tells(&told(theirs.as_str()));
            if ran.lines().iter().any(|line| mentions(line, path)) {
                ran.fail(&format!("nobody looks at the approval of {path}"));
            }
            // Both in one commit. That one is ours, so its approval is told.
            repo.git(&["reset", "-q", "--soft", &base]);
            let both = repo.commit_as(&message);
            let ran = allowed(&repo, &base);
            mixes(&ran, &[(&both, "studio")]);
            let approves = format!(" approves {path}");
            let mut all = told(both.as_str());
            all.push((both.as_str(), approves.as_str()));
            ran.tells(&all);
        }
    }
}

/// The program goes through every commit, so a change that was taken back is still one.
#[test]
fn a_file_of_ours_that_was_put_back_is_still_mixed_in() {
    let (repo, base) = start();
    repo.write("docs/plain.txt", "changed\n");
    repo.commit();
    repo.write("docs/plain.txt", "a text of its own\n");
    repo.commit();
    repo.write("studio/a.txt", "changed\n");
    let commit = repo.commit();
    assert_eq!(repo.git(&["diff", "--name-only", &base]), "studio/a.txt");
    mixes(&allowed(&repo, &base), &[(&commit, "studio")]);
    // From there on it's only the other project.
    fine_at_any_level(&allowed(&repo, "HEAD~1"));
}

/// Otherwise anybody could call their own folder another project and change it.
#[test]
fn a_line_that_came_with_the_change_does_not_open_a_folder() {
    let opened = format!("{TESTS}{CONF}outside docs\n");
    for committed in [true, false] {
        println!("committed: {committed}");
        let (repo, base) = start();
        repo.write("docs/plain.txt", "changed\n");
        let commit = repo.commit();
        repo.write("rules.conf", &opened);
        if committed {
            repo.commit();
        }
        mixes(&allowed(&repo, &base), &[(&commit, "docs")]);
    }
}

/// Without a file from another project, the flag changes nothing.
#[test]
fn a_range_with_only_our_files_is_checked_as_ever() {
    let steps: [(&str, &str, i32); 6] = [
        ("docs/plain.txt", "the code", 0),
        ("tests/x.rs", "tests: one more\n\nApprove: tests/x.rs", 0),
        ("deep/Cargo.toml", "agreed\n\nApprove: deep/Cargo.toml", 0),
        ("core/heart.txt", "the code", 0),
        ("tests/x.rs", "the code", 1),
        ("deep/Cargo.toml", "the code", 1),
    ];
    for (path, message, code) in steps {
        println!("{path}: {message}");
        let (repo, base) = start();
        repo.write(path, "// changed\n");
        repo.commit_as(message);
        for level in ["A", "C"] {
            let words = ["change", "--base", &base, "--level", level];
            let plain = repo.run(&words);
            let flagged = repo.run(&[&words[..], &["--allow-outside"]].concat());
            assert_eq!((flagged.code, &flagged.text), (plain.code, &plain.text));
            if level == "A" && plain.code != code {
                plain.fail(&format!("this should give code {code}"));
            }
        }
        // Not committed.
        repo.write("tests/new.rs", TEST);
        repo.run(&[
            "change",
            "--base",
            "HEAD",
            "--level",
            "A",
            "--allow-outside",
        ])
        .broken(&["tests/new.rs"]);
    }
}

/// What isn't committed there doesn't stand in the way of what is.
#[test]
fn files_there_that_are_not_committed_are_fine_with_the_flag() {
    let (repo, base) = start();
    repo.write("studio/a.txt", "changed\n");
    repo.write("site/tests/new.rs", TEST);
    fine_at_any_level(&allowed(&repo, &base));
    repo.git(&["add", "studio"]);
    repo.commit_index();
    repo.write("studio/Cargo.toml", "changed\n");
    fine_at_any_level(&allowed(&repo, &base));
    // The flag can stand before the base too.
    fine_at_any_level(&repo.run(&["change", "--allow-outside", "--base", &base]));
}
