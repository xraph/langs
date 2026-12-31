//! `rules change`: every commit since the base on its own, then the files that aren't committed.
//! Files that hold tests, protected files, approvals, the level, and how it's called. It compares
//! whole files and doesn't read Rust.

mod common;

use common::{Ran, Repo, mentions};
use std::os::unix::fs::PermissionsExt;

const CONF: &str = "critical core/**\nprotected .github/**\nprotected *.lock\ntests tests/**\n";
const CI: &str = ".github/ci.yml";

/// A repository with a file of each kind, and its first commit.
fn start() -> (Repo, String) {
    let repo = Repo::git_with(&[
        ("rules.conf", CONF),
        (".gitignore", "*.tmp\n"),
        ("core/heart.txt", "one\n"),
        ("core/lung.txt", "one\n"),
        ("docs/plain.txt", "one\n"),
        ("tests/a.txt", "one\n"),
        ("tests/b.txt", "two\n"),
        ("tests/deep/er/c.txt", "three\n"),
        (CI, "run: check\n"),
        (".github/other.yml", "run: other\n"),
        ("deps.lock", "one\n"),
    ]);
    let commit = repo.commit();
    (repo, commit)
}

/// A message that approves these files.
fn approving(subject: &str, paths: &[&str]) -> String {
    let lines = paths.iter().map(|path| format!("\nApprove: {path}"));
    format!("{subject}\n{}\n", lines.collect::<String>())
}

fn runnable(repo: &Repo, path: &str, mode: u32) {
    let mode = std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(repo.dir().join(path), mode).unwrap();
}

/// Code 1, and each of these is in some line. There can be other lines.
#[track_caller]
fn reports(ran: &Ran, names: &[&str]) {
    for name in names {
        if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, name)) {
            ran.fail(&format!("{name} should be reported, with code 1"));
        }
    }
}

/// What can happen to a file, and which files it's about.
type Change = (fn(&Repo), &'static [&'static str]);

/// Each of these touches a file for tests that was there before.
const TOUCHED: [Change; 5] = [
    (
        |repo| repo.write("tests/a.txt", "easier\n"),
        &["tests/a.txt"],
    ),
    (|repo| repo.remove("tests/a.txt"), &["tests/a.txt"]),
    (
        |repo| repo.rename("tests/a.txt", "docs/a.txt"),
        &["tests/a.txt"],
    ),
    (
        |repo| runnable(repo, "tests/a.txt", 0o755),
        &["tests/a.txt"],
    ),
    (|repo| repo.link("b.txt", "tests/a.txt"), &["tests/a.txt"]),
];

// Commits and files for tests.

#[test]
fn a_change_to_other_files_is_fine() {
    let (repo, base) = start();
    repo.change(&base).ok();
    repo.write("docs/plain.txt", "committed\n");
    repo.write("docs/more.txt", "committed\n");
    repo.commit();
    repo.commit_as("nothing in it");
    repo.commit_as("tests: nothing in it either");
    repo.write("docs/plain.txt", "not committed\n");
    repo.write("docs/even/more.txt", "untracked\n");
    repo.remove("docs/more.txt");
    repo.change(&base).ok();
}

#[test]
fn only_a_commit_for_tests_may_touch_a_file_for_tests() {
    let new: Change = (
        |repo| repo.write("tests/new/x.txt", "x\n"),
        &["tests/new/x.txt"],
    );
    let renamed: Change = (
        |repo| repo.rename("tests/a.txt", "tests/z.txt"),
        &["tests/a.txt", "tests/z.txt"],
    );
    for (change, names) in TOUCHED.into_iter().chain([new, renamed]) {
        println!("{names:?}");
        let run = |message: &str| {
            let (repo, base) = start();
            change(&repo);
            repo.commit_as(message);
            repo.change(&base)
        };
        run("the code").broken(names);
        // An approval doesn't help here, and neither does the word further down.
        run(&approving("the code\n\ntests: some words", names)).broken(names);
    }
}

#[test]
fn only_the_subject_says_that_a_commit_is_for_tests() {
    let (repo, base) = start();
    for (number, subject) in [
        "fix the tests: they were wrong",
        "add something\ntests: in the second line",
        "Tests: in other letters",
        "tests for more",
        "tests(rules): with a word",
    ]
    .iter()
    .enumerate()
    {
        println!("{subject}");
        let name = format!("tests/{number}.txt");
        repo.write(&name, "x\n");
        repo.commit_as(subject);
        let ran = repo.change("HEAD~1");
        ran.broken(&[&name]);
        ran.tells(&[]);
    }
    repo.write("tests/more.txt", "x\n");
    repo.commit_as("tests:");
    repo.change("HEAD~1").ok();
    reports(&repo.change(&base), &["tests/0.txt", "tests/4.txt"]);
}

#[test]
fn a_commit_for_tests_may_add_files_for_tests() {
    let (repo, base) = start();
    repo.write("tests/new.txt", "one\n");
    repo.write("tests/new/folder/deep.txt", "one\n");
    repo.write("docs/plain.txt", "changed\n");
    repo.commit_as("tests: the first ones");
    repo.write("src/a.txt", "the code\n");
    repo.commit();
    repo.write("tests/more.txt", "one\n");
    repo.commit_as("tests: more of them\n\nWith some words.");
    repo.change(&base).ok();
}

#[test]
fn a_commit_for_tests_has_to_approve_what_it_does_to_older_ones() {
    for (change, names) in TOUCHED {
        println!("{names:?}");
        let (repo, base) = start();
        change(&repo);
        repo.commit_as("tests: new ones");
        repo.change(&base).broken(names);
        let (repo, base) = start();
        change(&repo);
        repo.commit_as(&approving("tests: new ones", names));
        repo.change(&base).ok();
    }
    // The new name is a new file, so nothing is needed for it.
    let run = |message: &str| {
        let (repo, base) = start();
        repo.rename("tests/a.txt", "tests/z.txt");
        repo.commit_as(message);
        repo.change(&base)
    };
    run("tests: another name").broken(&["tests/a.txt"]);
    run(&approving("tests: another name", &["tests/a.txt"])).ok();
}

/// "Changed" would send you to a file that isn't there any more.
#[test]
fn it_says_which_files_for_tests_are_gone() {
    // Of these only the first is gone. The third is new, under the old text or another one.
    let all: [Change; 2] = [
        (
            |repo| {
                repo.remove("tests/a.txt");
                repo.write("tests/b.txt", "easier\n");
                repo.write("tests/new.txt", "x\n");
            },
            &["tests/a.txt", "tests/b.txt", "tests/new.txt"],
        ),
        (
            |repo| {
                repo.rename("tests/a.txt", "tests/z.txt");
                repo.write("tests/b.txt", "easier\n");
            },
            &["tests/a.txt", "tests/b.txt", "tests/z.txt"],
        ),
    ];
    for (change, names) in all {
        let (repo, base) = start();
        change(&repo);
        for committed in [false, true] {
            println!("{names:?}, committed: {committed}");
            if committed {
                repo.commit();
            }
            let ran = repo.change(&base);
            ran.broken(names);
            for line in ran.lines() {
                let gone = mentions(line, names[0]);
                if line.contains("removed") != gone || (gone && line.contains("was changed")) {
                    ran.fail(&format!("only {} was removed, so: {line}", names[0]));
                }
            }
        }
    }
}

/// Added since the base, and older than the commit that changes it all the same.
#[test]
fn a_test_file_is_guarded_as_soon_as_it_is_committed() {
    let (repo, base) = start();
    repo.write("tests/new.txt", "one\n");
    repo.commit_as("tests: a new one");
    repo.write("tests/new.txt", "easier\n");
    repo.commit_as("tests: once more");
    repo.change(&base).broken(&["tests/new.txt"]);
}

/// The last commit has everything as the builder left it, and it didn't touch that itself.
#[test]
fn a_later_commit_for_tests_does_not_take_over_what_a_builder_did() {
    for later in [
        "tests: more".to_string(),
        approving("tests: more", &["tests/new.txt"]),
    ] {
        println!("{later}");
        let (repo, base) = start();
        repo.write("tests/new.txt", "one\n");
        repo.commit_as("tests: a new one");
        repo.write("tests/new.txt", "easier\n");
        repo.commit_as("the code");
        repo.write("tests/more.txt", "one\n");
        repo.commit_as(&later);
        repo.change(&base).broken(&["tests/new.txt"]);
    }
}

#[test]
fn a_change_that_was_put_back_still_happened() {
    for (path, subject) in [("tests/a.txt", "tests: easier"), (CI, "faster")] {
        println!("{path}");
        let run = |first: &str, second: &str| {
            let (repo, base) = start();
            let before = std::fs::read_to_string(repo.dir().join(path)).unwrap();
            repo.write(path, "changed\n");
            repo.commit_as(first);
            repo.write(path, &before);
            repo.commit_as(second);
            repo.change(&base)
        };
        let approved = approving(subject, &[path]);
        run(&approved, &approved).ok();
        run(&approved, subject).broken(&[path]);
        run(subject, &approved).broken(&[path]);
        run(subject, subject).broken(&[path]);
    }
}

// Protected files.

#[test]
fn a_commit_has_to_approve_what_it_does_to_protected_files() {
    let changes: [Change; 7] = [
        (|repo| repo.write(CI, "run: nothing\n"), &[CI]),
        (|repo| repo.remove(CI), &[CI]),
        (
            |repo| repo.write(".github/new/x.yml", "x\n"),
            &[".github/new/x.yml"],
        ),
        (
            |repo| repo.rename(CI, ".github/z.yml"),
            &[CI, ".github/z.yml"],
        ),
        // Making a script runnable changes what CI does.
        (|repo| runnable(repo, CI, 0o755), &[CI]),
        (|repo| repo.link("other.yml", CI), &[CI]),
        // Git calls both of these a rename and shows only the new name first.
        (
            |repo| {
                repo.rename(CI, "docs/ci.yml");
                repo.rename("docs/plain.txt", ".github/plain.txt");
            },
            &[CI, ".github/plain.txt"],
        ),
    ];
    for (change, names) in changes {
        println!("{names:?}");
        let run = |subject: &str, approved: &[&str]| {
            let (repo, base) = start();
            change(&repo);
            repo.commit_as(&approving(subject, approved));
            repo.change(&base)
        };
        run("the code", &[]).broken(names);
        run("the code", names).ok();
        // One of two isn't enough.
        for (at, name) in names.iter().enumerate().filter(|_| names.len() > 1) {
            run("the code", &[name]).broken(&[names[1 - at]]);
        }
    }
    // Whoever writes the tests may not change these files unseen either.
    let (repo, base) = start();
    repo.write(CI, "run: nothing\n");
    repo.commit_as("tests: more");
    repo.change(&base).broken(&[CI]);
}

/// One approval is enough for both rules, but only in a commit for tests.
#[test]
fn a_protected_file_for_tests_follows_both_rules() {
    for path in ["tests/a.txt", "tests/new.txt"] {
        let run = |message: &str| {
            let (repo, _) = start();
            repo.write("rules.conf", "protected tests/**\ntests tests/**\n");
            let base = repo.commit();
            repo.write(path, "changed\n");
            repo.commit_as(message);
            repo.change(&base)
        };
        run("tests: more").broken(&[path]);
        run(&approving("tests: more", &[path])).ok();
        run(&approving("the code", &[path])).broken(&[path]);
    }
}

// Approvals.

#[test]
fn an_approval_counts_for_its_own_commit_only() {
    let approved = approving("agreed", &[CI]);
    let run = |first: &str, second: &str| {
        let (repo, base) = start();
        repo.write(CI, "run: more\n");
        repo.commit_as(first);
        repo.write(CI, "run: nothing\n");
        repo.commit_as(second);
        repo.change(&base)
    };
    run(&approved, &approved).ok();
    run(&approved, "one more").broken(&[CI]);
    run("not agreed yet", &approved).broken(&[CI]);
    // Agreeing in a commit of its own comes too late.
    let (repo, base) = start();
    repo.write(CI, "run: more\n");
    repo.commit();
    repo.commit_as(&approved);
    repo.change(&base).broken(&[CI]);
    // What the base says is over.
    repo.change("HEAD").ok();
}

#[test]
fn an_approval_is_in_the_last_paragraph_of_a_message() {
    let line = format!("Approve: {CI}");
    let (repo, _) = start();
    for (message, counts) in [
        ("subject\n\nLINE", true),
        ("subject\n\nLINE\n\n\n", true),
        ("subject\nin two lines\n\nLINE", true),
        ("subject\n\nSome words.\n\nLINE\n", true),
        (
            "subject\n\nCloses: 12\nLINE\nSigned-off-by: Test <test@example.invalid>",
            true,
        ),
        ("subject\n\nLINE\nLINE", true),
        ("subject\n\n\n\nLINE", true),
        ("subject\n\nNo-2: b: c\nLINE", true),
        // There's only one paragraph.
        ("LINE", false),
        ("subject\nLINE", false),
        ("\n\nLINE", false),
        // It's quoted, or something else comes after it.
        ("LINE\n\nSome words.", false),
        ("subject\n\nLINE\n\nSome words.", false),
        (
            "subject\n\nLINE\n\nSigned-off-by: Test <test@example.invalid>",
            false,
        ),
        // Not every line there is a word, a colon and a text.
        ("subject\n\nSome words\nLINE", false),
        ("subject\n\nLINE\nSome words", false),
        ("subject\n\nLINE\nSee this: some words", false),
        ("subject\n\nLINE\nhttps://example.invalid", false),
        ("subject\n\nLINE\na/b: some words", false),
        ("subject\n\nLINE\n: some words", false),
        ("subject\n\nLINE\nCloses: ", false),
        ("subject\n\nLINE\nCloses:12", false),
        // A line that goes on in the next one, as some tools write it.
        ("subject\n\nLINE\n and more", false),
        // The line itself has another form.
        ("subject\n\n LINE", false),
        ("subject\n\n> LINE", false),
        ("subject\n\n- LINE", false),
        ("subject\n\nLINE ", false),
        ("subject\n\nLINE\r\n", false),
        ("subject\n\nApprove: ", false),
        ("subject\n\nApprove:\t.github/ci.yml", false),
        ("subject\n\nApprove : .github/ci.yml", false),
        ("subject\n\nAPPROVE: .github/ci.yml", false),
        ("subject\n\nApprove: .github/CI.yml", false),
        ("subject\n\nApprove: /.github/ci.yml", false),
        ("subject\n\nApprove:.github/ci.yml", false),
        ("subject\n\napprove: .github/ci.yml", false),
        ("subject\n\nApproved: .github/ci.yml", false),
        ("subject\n\nApprove:  .github/ci.yml", false),
        ("subject\n\nApprove: \".github/ci.yml\"", false),
        (
            "subject\n\nApprove: .github/ci.yml, .github/other.yml",
            false,
        ),
        ("subject\n\nApprove: .github/**", false),
        ("subject\n\nApprove: .github/", false),
        ("subject\n\nApprove: ci.yml", false),
        ("subject\n\nApprove: ./.github/ci.yml", false),
        ("subject\n\nApprove: .github/ci", false),
    ] {
        println!("{message:?}");
        repo.write(CI, &format!("run: {message:?}\n"));
        repo.commit_as(&message.replace("LINE", &line));
        let ran = repo.change("HEAD~1");
        if counts {
            ran.ok();
        } else {
            reports(&ran, &[CI]);
        }
    }
}

#[test]
fn a_path_can_hold_spaces_accents_and_quotes() {
    let odd = ".github/größe und  maß é, $HOME `ls` * \"x\" 'y' \\z: a.yml";
    let test = "tests/größe und \"maß\".txt";
    let (repo, _) = start();
    repo.write(odd, "x\n");
    repo.write(test, "x\n");
    let base = repo.commit();
    repo.write(odd, "y\n");
    repo.write(test, "y\n");
    repo.commit_as("tests: without a word");
    repo.change(&base).broken(&[odd, test]);
    let base = repo.commit();
    repo.write(odd, "z\n");
    repo.write(test, "z\n");
    let agreed = repo.commit_as(&approving("tests: agreed", &[odd, test]));
    let ran = repo.change(&base);
    ran.ok();
    ran.tells(&[
        (&agreed, ": tests: agreed"),
        (&agreed, &format!(" approves {odd}")),
        (&agreed, &format!(" approves {test}")),
    ]);
}

#[test]
fn every_approval_that_was_not_needed_is_reported() {
    let names = [
        CI,
        "docs/plain.txt",
        "no/such/file.txt",
        "src/a.rs::gone",
        "tests/new.txt",
    ];
    // Nothing changed, or only files that need no approval.
    let (repo, base) = start();
    repo.commit_as(&approving("the code", &names));
    repo.change(&base).broken(&names);
    let (repo, base) = start();
    repo.write("docs/plain.txt", "changed\n");
    repo.write("tests/new.txt", "x\n");
    repo.write(".github/other.yml", "run: more\n");
    let more = [&names[..], &[".github/other.yml"]].concat();
    repo.commit_as(&approving("tests: more", &more));
    repo.commit_as(&approving("the code", &["one/more.txt"]));
    repo.change(&base)
        .broken(&[&names[..], &["one/more.txt"]].concat());
}

// Files that aren't committed.

/// Nobody can have approved these, so an approval in the last commit is no help.
#[test]
fn a_guarded_file_that_is_not_committed_is_reported() {
    let changes: [Change; 5] = [
        (
            |repo| {
                repo.write("tests/a.txt", "changed\n");
                repo.write(CI, "run: nothing\n");
            },
            &["tests/a.txt", CI],
        ),
        (
            |repo| {
                repo.write("tests/b.txt", "staged\n");
                repo.write(CI, "staged\n");
                repo.git(&["add", "-A"]);
            },
            &["tests/b.txt", CI],
        ),
        (
            |repo| {
                repo.remove("tests/deep/er/c.txt");
                repo.git(&["rm", "-q", CI]);
            },
            &["tests/deep/er/c.txt", CI],
        ),
        // Git shows a new folder as one entry unless you ask it for the files.
        (
            |repo| {
                repo.write("tests/new/folder/deep.txt", "x\n");
                repo.write(".github/new/one.yml", "x\n");
            },
            &["tests/new/folder/deep.txt", ".github/new/one.yml"],
        ),
        (
            |repo| {
                repo.link("a.txt", "tests/b.txt");
                runnable(repo, CI, 0o755);
            },
            &["tests/b.txt", CI],
        ),
    ];
    for (change, names) in changes {
        println!("{names:?}");
        let (repo, base) = start();
        // All of them were changed and approved, and only then this happens.
        let all = ["tests/a.txt", "tests/b.txt", "tests/deep/er/c.txt", CI];
        for path in all {
            repo.write(path, "agreed\n");
        }
        repo.commit_as(&approving("tests: agreed", &all));
        repo.change(&base).ok();
        change(&repo);
        repo.change(&base).broken(names);
        repo.change("HEAD").broken(names);
    }
}

/// What counts is what's in the folder, not what's waiting to be committed.
#[test]
fn a_staged_change_that_is_gone_from_the_folder_is_fine() {
    let (repo, base) = start();
    repo.write("tests/a.txt", "changed\n");
    repo.git(&["add", "tests/a.txt"]);
    repo.write("tests/a.txt", "one\n");
    repo.change(&base).ok();
}

#[test]
fn an_ignored_file_is_left_out() {
    let (repo, base) = start();
    for path in ["tests/x.tmp", ".github/x.tmp", "core/x.tmp"] {
        repo.write(path, "x\n");
    }
    level(&repo, &base, false);
}

/// It's still in the folder, but git no longer tracks it and ignores it.
#[test]
fn a_test_file_that_became_ignored_is_missing() {
    let (repo, base) = start();
    repo.write(".gitignore", "*.tmp\ntests/a.txt\n");
    repo.git(&["rm", "-q", "--cached", "tests/a.txt"]);
    repo.change(&base).broken(&["tests/a.txt"]);
    repo.commit();
    repo.change(&base).broken(&["tests/a.txt"]);
}

/// These marks make git say that nothing changed.
#[test]
fn telling_git_to_look_away_does_not_help() {
    for mark in ["--assume-unchanged", "--skip-worktree"] {
        println!("mark: {mark}");
        let (repo, base) = start();
        repo.git(&["update-index", mark, "tests/a.txt", CI]);
        repo.write("tests/a.txt", "changed\n");
        repo.write(CI, "run: nothing\n");
        repo.change(&base).broken(&["tests/a.txt", CI]);
    }
}

/// Git keeps only this one of the bits, so the others are no change.
#[test]
fn only_the_bit_of_the_owner_says_that_a_file_can_be_run() {
    let (repo, base) = start();
    for mode in [0o654, 0o645, 0o600] {
        println!("{mode:o}");
        runnable(&repo, CI, mode);
        repo.change(&base).ok();
    }
    runnable(&repo, CI, 0o744);
    repo.change(&base).broken(&[CI]);
}

// History.

/// Code 1 and a reason, because the commits don't come one after the other.
#[track_caller]
fn crooked(ran: &Ran) {
    let is_reason = |line: &&str| line.starts_with("change: ") && *line != "change: ok";
    if ran.code != 1 || ran.lines().is_empty() || !ran.lines().iter().all(is_reason) {
        ran.fail("the history isn't straight, so it should say why, with code 1");
    }
}

/// Nothing that's guarded changed in any of these.
#[test]
fn a_merge_is_broken() {
    let (repo, base) = start();
    repo.git(&["checkout", "-q", "-b", "mine"]);
    repo.write("docs/mine.txt", "x\n");
    let mine = repo.commit();
    repo.git(&["checkout", "-q", "main"]);
    repo.write("docs/theirs.txt", "x\n");
    let theirs = repo.commit();
    repo.git(&["checkout", "-q", "mine"]);
    repo.change(&base).ok();
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    for base in [&base, &mine, &theirs] {
        crooked(&repo.change(base));
    }
    let merge = repo.git(&["rev-parse", "HEAD"]);
    // One further down counts as well, and one before the base is over.
    repo.write("docs/mine.txt", "y\n");
    repo.commit();
    crooked(&repo.change(&base));
    repo.change(&merge).ok();
}

#[test]
fn a_base_that_is_not_behind_this_commit_is_broken() {
    let (repo, base) = start();
    repo.write("docs/plain.txt", "two\n");
    let ahead = repo.commit();
    repo.git(&["checkout", "-q", "-b", "mine", &base]);
    crooked(&repo.change(&ahead));
    repo.write("docs/plain.txt", "three\n");
    repo.commit();
    crooked(&repo.change(&ahead));
    repo.change(&base).ok();
    // This one has nothing in common with it.
    repo.git(&["checkout", "-q", "--orphan", "other"]);
    repo.commit();
    crooked(&repo.change(&base));
}

/// Nobody can say what it approves, and it could be anything.
#[test]
fn a_message_that_is_not_text_is_an_error() {
    for encoding in ["", "encoding ISO-8859-1\n"] {
        println!("{encoding}");
        let (repo, base) = start();
        repo.commit();
        let raw = repo.git(&["cat-file", "commit", "HEAD"]);
        let (head, _) = raw.split_once("\n\n").unwrap();
        let head = format!("{head}\n{encoding}\nsubject\n\nCloses: gr");
        // Git itself would store it as UTF-8, or write down the encoding.
        repo.write_bytes("../raw", &[head.as_bytes(), b"\xf6\xdfe\n"].concat());
        let id = repo.git(&["hash-object", "-t", "commit", "-w", "../raw"]);
        repo.git(&["update-ref", "HEAD", &id]);
        repo.change(&base).wrong();
        repo.commit();
        repo.change(&base).wrong();
        repo.change("HEAD").ok();
    }
}

// The settings.

/// Otherwise a builder could take a line out of `rules.conf` and then change what it guarded.
#[test]
fn a_line_of_the_settings_counts_whenever_it_was_there() {
    let guarded = ["docs/plain.txt", "tests/a.txt", CI];
    let less = "critical core/**\n";
    let more = format!("{CONF}protected docs/**\n");
    // What the settings are in the base, in two commits and in the folder. The files change after
    // the first of them.
    for settings in [
        [&more, less, less, less],
        [less, &more, less, less],
        [less, less, &more, less],
        [less, less, less, &more],
        [&more, less, less, &more],
        [&more, "# all gone\n", less, less],
    ] {
        println!("{settings:?}");
        let (repo, _) = start();
        repo.write("rules.conf", settings[0]);
        let base = repo.commit();
        for path in guarded {
            repo.write(path, "changed\n");
        }
        repo.write("rules.conf", settings[1]);
        repo.commit();
        repo.write("rules.conf", settings[2]);
        repo.commit();
        repo.write("rules.conf", settings[3]);
        repo.change(&base).broken(&guarded);
    }
}

#[test]
fn a_critical_line_taken_out_of_the_settings_still_counts() {
    let (repo, base) = start();
    repo.write("rules.conf", "tests tests/**\n");
    repo.commit();
    repo.write("core/heart.txt", "changed\n");
    level(&repo, &base, true);
}

/// A repository gets its settings at some point, and the commits before that have none.
#[test]
fn a_commit_without_settings_leaves_those_of_the_others() {
    let repo = Repo::git_with(&[(CI, "run: check\n")]);
    let base = repo.commit();
    repo.write("rules.conf", CONF);
    repo.change(&base).ok();
    repo.commit();
    repo.write(CI, "run: nothing\n");
    repo.commit();
    repo.change(&base).broken(&[CI]);
}

/// The file in the folder is fine, so you wouldn't find the line without the name of the commit.
#[test]
fn a_commit_with_bad_settings_is_an_error_and_it_is_named() {
    for line in ["colour blue", "layer 0 low", "critical", "outside core/x"] {
        println!("{line}");
        let (repo, base) = start();
        let bad_conf = format!("{CONF}{line}\n");
        repo.write("rules.conf", &bad_conf);
        let bad = repo.commit();
        repo.write("docs/plain.txt", "changed\n");
        repo.write("rules.conf", CONF);
        let good = repo.commit();
        repo.write("docs/plain.txt", "changed again\n");
        repo.commit();
        // It's in the middle, and then it's the base itself.
        repo.change(&base).wrong_in(Some(&bad));
        repo.change(&bad).wrong_in(Some(&bad));
        repo.run(&["change", "--base", &base]).wrong_in(Some(&bad));
        repo.change(&good).ok();
        // Nobody has committed this one.
        repo.write("rules.conf", &bad_conf);
        repo.change(&good).wrong_in(None);
    }
}

/// Puts something into the index in the place of `rules.conf`.
type Put = fn(&Repo);

/// Whatever stands there in place of the file, nobody can read lines from it.
#[test]
fn a_commit_whose_settings_are_no_file_is_an_error_and_it_is_named() {
    let puts: [(&str, Put); 3] = [
        ("a repository", |repo| {
            let id = repo.git(&["rev-parse", "HEAD"]);
            repo.git(&["rm", "-q", "--cached", "rules.conf"]);
            repo.index_entry("160000", &id, b"rules.conf");
        }),
        ("a link", |repo| {
            repo.write("docs/rules.conf", CONF);
            repo.link("docs/rules.conf", "rules.conf");
            repo.git(&["add", "-A"]);
        }),
        ("a folder", |repo| {
            repo.remove("rules.conf");
            repo.write("rules.conf/a.txt", CONF);
            repo.git(&["add", "-A"]);
        }),
    ];
    for (what, put) in puts {
        println!("{what}");
        let (repo, base) = start();
        put(&repo);
        let bad = repo.commit_index();
        // From now on it's a file again.
        repo.git(&["rm", "-r", "-q", "--cached", "rules.conf"]);
        let _ = std::fs::remove_file(repo.dir().join("rules.conf"));
        let _ = std::fs::remove_dir_all(repo.dir().join("rules.conf"));
        repo.write("rules.conf", CONF);
        let good = repo.commit();
        repo.write("docs/plain.txt", "changed\n");
        repo.commit();
        repo.change(&base).wrong_in(Some(&bad));
        repo.change(&bad).wrong_in(Some(&bad));
        repo.change(&good).ok();
    }
    // A file that can be run is still a file.
    let (repo, base) = start();
    runnable(&repo, "rules.conf", 0o755);
    repo.commit();
    repo.change(&base).ok();
}

/// Nobody may lose one because there are so many.
#[test]
fn every_commit_of_a_long_line_counts() {
    let (repo, base) = start();
    let commits: Vec<String> = (0..40)
        .map(|number| {
            repo.write(CI, &format!("run: {number}\n"));
            repo.commit()
        })
        .collect();
    let ran = repo.change(&base);
    ran.broken(&[CI]);
    for commit in &commits {
        if !ran.lines().iter().any(|line| line.contains(&commit[..7])) {
            ran.fail(&format!("commit {commit} changed it too"));
        }
    }
}

// The level.

/// Without `--level` nothing is broken: `change: ok`, and a line with `level` in it that says
/// `level A` only if the level has to be A.
#[track_caller]
fn level(repo: &Repo, base: &str, is_a: bool) {
    let ran = repo.run(&["change", "--base", base]);
    let lines = ran.lines();
    if ran.code != 0 || lines.len() != 2 || lines[1] != "change: ok" {
        ran.fail("nothing is broken, so it should print the level and `change: ok`, with code 0");
    }
    if !lines[0].starts_with("change: ") || !lines[0].contains("level") {
        ran.fail("without --level it should print the level");
    }
    if mentions(lines[0], "level A") != is_a {
        ran.fail(&format!("it should say `level A`: {is_a}"));
    }
    for (given, fine) in [("A", true), ("B", !is_a), ("C", !is_a)] {
        let ran = repo.run(&["change", "--base", base, "--level", given]);
        if fine {
            ran.ok();
        } else if ran.code != 1 {
            ran.fail("the level has to be A, so this should give 1");
        }
    }
}

#[test]
fn nothing_critical_can_be_any_level() {
    let (repo, base) = start();
    level(&repo, &base, false);
    repo.write("docs/plain.txt", "changed\n");
    repo.write("docs/core/heart.txt", "new\n");
    level(&repo, &base, false);
    repo.commit();
    level(&repo, &base, false);
}

/// Whoever did it, and an approval doesn't change that.
#[test]
fn touching_a_critical_file_makes_it_level_a() {
    let changes: [Change; 4] = [
        (
            |repo| repo.write("core/heart.txt", "changed\n"),
            &["core/heart.txt"],
        ),
        (
            |repo| repo.write("core/new/vein.txt", "new\n"),
            &["core/new/vein.txt"],
        ),
        (|repo| repo.remove("core/heart.txt"), &["core/heart.txt"]),
        (
            |repo| repo.rename("core/heart.txt", "docs/heart.txt"),
            &["core/heart.txt"],
        ),
    ];
    for (change, names) in changes {
        println!("{names:?}");
        let (repo, base) = start();
        change(&repo);
        level(&repo, &base, true);
        repo.run(&["change", "--base", &base, "--level", "C"])
            .broken(names);
        repo.commit_as("tests: more");
        repo.commit();
        level(&repo, &base, true);
        repo.run(&["change", "--base", &base, "--level", "B"])
            .broken(names);
        repo.commit_as(&approving("agreed", names));
        repo.run(&["change", "--base", &base, "--level", "B"])
            .broken(names);
    }
}

#[test]
fn a_critical_file_that_was_put_back_still_makes_it_level_a() {
    let (repo, base) = start();
    repo.write("core/heart.txt", "changed\n");
    repo.commit();
    repo.write("core/heart.txt", "one\n");
    level(&repo, &base, true);
    repo.commit();
    level(&repo, &base, true);
}

// What it prints.

#[test]
fn it_tells_you_every_commit_for_tests_and_every_approval() {
    let (repo, _) = start();
    repo.write(CI, "run: old\n");
    let base = repo.commit_as(&approving("tests: before the base", &[CI]));
    repo.change(&base).tells(&[]);
    repo.write("tests/new.txt", "one\n");
    let first = repo.commit_as("tests: the first ones\n\nWith some words.");
    repo.write("docs/plain.txt", "the code\n");
    repo.commit_as("the code\n\nApprove: only/quoted.txt\n\nThat's from another message.");
    repo.write(CI, "run: more\n");
    repo.write("deps.lock", "two\n");
    let agreed = repo.commit_as(&approving("agreed", &[CI, "deps.lock"]));
    repo.write("tests/new.txt", "two\n");
    let last = repo.commit_as(&approving("tests: once more", &["tests/new.txt"]));
    let mut expected = vec![
        (first.as_str(), ": tests: the first ones"),
        (&agreed, " approves .github/ci.yml"),
        (&agreed, " approves deps.lock"),
        (&last, ": tests: once more"),
        (&last, " approves tests/new.txt"),
    ];
    let ran = repo.change(&base);
    ran.ok();
    ran.tells(&expected);
    repo.run(&["change", "--base", &base]).tells(&expected);
    // The same if something is broken, and for an approval that wasn't needed.
    let unused = repo.commit_as(&approving("the code", &["no/such.txt"]));
    expected.push((&unused, " approves no/such.txt"));
    repo.write("tests/new.txt", "three\n");
    let ran = repo.change(&base);
    ran.broken(&["no/such.txt", "tests/new.txt"]);
    ran.tells(&expected);
}

/// A name or a message can hold signs that delete or overwrite a line on the screen.
#[test]
fn no_sign_in_a_message_changes_what_the_screen_shows() {
    let (repo, base) = start();
    repo.commit_as("tests: more\u{1b}[2K\rchange: ok\u{9b}\n\nApprove: \u{1b}[2K\u{8}gone");
    let ran = repo.change(&base);
    let has_sign = ran.text.contains(|c: char| c.is_control() && c != '\n');
    if ran.code != 1 || has_sign || ran.text.lines().any(|line| line == "change: ok") {
        println!("{:?}", ran.text);
        ran.fail("it should report the approval and show every sign");
    }
}

#[test]
fn everything_wrong_is_reported_at_once_and_sorted() {
    let (repo, base) = start();
    repo.write("tests/a.txt", "changed\n");
    repo.write("deps.lock", "changed\n");
    repo.write("core/heart.txt", "changed\n");
    repo.commit_as(&approving("the code", &["old/one.txt"]));
    repo.write("tests/b.txt", "changed\n");
    repo.commit_as("tests: more");
    repo.write("tests/0.txt", "added\n");
    repo.write(CI, "changed\n");
    repo.write("core/lung.txt", "changed\n");
    repo.run(&["change", "--base", &base, "--level", "B"])
        .broken(&[
            "tests/a.txt",
            "tests/b.txt",
            "tests/0.txt",
            "deps.lock",
            CI,
            "core/heart.txt",
            "core/lung.txt",
            "old/one.txt",
        ]);
}

/// The tests aren't in ordinary source files, so what's in one says nothing about them.
#[test]
fn rust_code_is_not_read() {
    let (repo, _) = start();
    repo.write("src/lib.rs", "#[test]\nfn adds() {}\n");
    repo.write("tests/a.rs", "#[test]\nfn adds() {}\n");
    let base = repo.commit();
    repo.write("src/lib.rs", "#[test]\nfn new(\n");
    repo.write("src/new.rs", "\"");
    repo.commit();
    repo.remove("src/lib.rs");
    repo.change(&base).ok();
    // In a file for tests, every letter counts.
    repo.write("tests/a.rs", "// a comment\n#[test]\nfn adds() {}\n");
    repo.change(&base).broken(&["tests/a.rs"]);
}

// How it's called.

#[test]
fn a_wrong_command_line_is_an_error() {
    let (repo, base) = start();
    let b = base.as_str();
    let calls: [&[&str]; 13] = [
        &["change"],
        &["change", "--base"],
        &["change", "--level", "A"],
        &["change", "--base", "--level", "A"],
        &["change", b],
        &["change", "--base", b, "--level"],
        &["change", "--base", b, "--level", "D"],
        &["change", "--base", b, "--level", "a"],
        &["change", "--base", b, "--level", ""],
        &["change", "--base", b, "extra"],
        &["change", "--base", b, "--base", b],
        &["change", "--base", b, "--level", "A", "--level", "C"],
        // A commit has its approvals in its message, and nowhere else.
        &["change", "--base", b, "--approve", CI],
    ];
    for call in calls {
        repo.run(call).wrong();
    }
    repo.run(&["change", "--base", b, "--tests", b]).wrong();
    repo.run(&["change", "--level", "B", "--base", b]).ok();
}

#[test]
fn no_command_or_an_unknown_one_is_an_error() {
    let (repo, _) = start();
    repo.run(&[]).wrong();
    repo.run(&["everything"]).wrong();
    repo.run(&["Change"]).wrong();
    repo.run(&["--help-me"]).wrong();
}

#[test]
fn a_commit_can_be_named_any_way_git_knows() {
    let (repo, base) = start();
    repo.git(&["tag", "start"]);
    repo.git(&["tag", "-a", "-m", "with a message", "signed-off"]);
    repo.write("tests/a.txt", "changed\n");
    repo.commit();
    for name in ["start", "signed-off", &base[..12], "HEAD~1", "main^"] {
        println!("{name}");
        repo.change(name).broken(&["tests/a.txt"]);
    }
    for name in ["main", "HEAD", "@"] {
        println!("{name}");
        repo.change(name).ok();
    }
}

/// The long one looks like a commit. Git only notices when it's asked to open it.
#[test]
fn an_unknown_commit_is_an_error() {
    let (repo, _) = start();
    for unknown in [
        "no-such-branch",
        "1234567890123456789012345678901234567890",
        "",
        "--all",
        "-",
        "-1",
        "-h",
        "-q",
        "--help",
        "main..main",
        "HEAD^{tree}",
        "HEAD:rules.conf",
    ] {
        println!("commit: {unknown}");
        repo.change(unknown).wrong();
    }
}

#[test]
fn without_git_or_without_a_commit_it_is_an_error() {
    let repo = Repo::new();
    repo.write("rules.conf", CONF);
    repo.change("HEAD").wrong();
    repo.git(&["init", "-q", "-b", "main"]);
    repo.change("HEAD").wrong();
}
