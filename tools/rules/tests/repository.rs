//! Things in a repository that `rules change` and `rules tests` can't see through. None of them
//! may pass without a sound.

mod common;

use common::{Ran, Repo, manifest, mentions, output};

const CONF: &str = "protected guarded/**\ntests tests/**\n";
const TEST: &str = "#[test]\nfn adds() {}\n";

/// A repository with a guarded file, a test file and a run of its test, and its first commit.
fn start() -> (Repo, String) {
    let repo = Repo::git_with(&[
        ("rules.conf", CONF),
        (".gitignore", "/target/\n"),
        ("guarded/a.txt", "one\n"),
        ("tests/a.rs", TEST),
        ("plain/a.txt", "one\n"),
        ("Cargo.toml", &manifest("small")),
        ("ran.txt", &output(&[("tests/a.rs", &["adds"])])),
    ]);
    let commit = repo.commit();
    (repo, commit)
}

fn tests(repo: &Repo) -> Ran {
    repo.tests(&[])
}

/// Both commands that look at the whole folder can't read something.
#[track_caller]
fn both_wrong(repo: &Repo, base: &str) {
    repo.change(base).wrong();
    tests(repo).wrong();
}

// Repositories inside the repository.

#[test]
fn a_submodule_is_an_error() {
    let (repo, base) = start();
    repo.index_entry("160000", &base, b"inner");
    both_wrong(&repo, &base);

    // In a commit it counts too, even if it's gone since.
    let with = repo.commit_index();
    // Also if it was there before the change begins.
    repo.change(&with).wrong();
    repo.git(&["rm", "-q", "--cached", "inner"]);
    let without = repo.commit_index();
    repo.change(&without).ok();
    repo.change(&with).wrong();
    repo.change(&base).wrong();
}

/// These settings tell git to pass over it, and the first is in a file that anybody can commit.
#[test]
fn a_submodule_that_git_should_pass_over_is_an_error() {
    let (repo, base) = start();
    let modules = "[submodule \"inner\"]\n\tpath = inner\n\turl = ../inner\n\tignore = all\n";
    repo.write(".gitmodules", modules);
    let named = repo.commit();
    repo.git(&["config", "diff.ignoreSubmodules", "all"]);
    repo.change(&base).ok();
    repo.index_entry("160000", &base, b"inner");
    both_wrong(&repo, &base);
    let with = repo.commit_index();
    let shown = repo.git(&["diff", "--name-only", &named, &with]);
    assert_eq!(shown, "", "git doesn't pass over it");
    both_wrong(&repo, &named);
    // It leads to another commit, and then it's gone. Only the commits in between had it.
    repo.index_entry("160000", &named, b"inner");
    let other = repo.commit_index();
    repo.git(&["rm", "-q", "--cached", "inner"]);
    let without = repo.commit_index();
    for base in [&base, &named, &with, &other] {
        repo.change(base).wrong();
    }
    repo.change(&without).ok();
}

#[test]
fn a_repository_inside_the_folder_is_an_error() {
    let (repo, base) = start();
    repo.write("inner/tests/b.rs", "#[test]\nfn lost() {}\n");
    repo.git(&["init", "-q", "inner"]);
    both_wrong(&repo, &base);
    repo.git(&["-C", "inner", "add", "-A"]);
    repo.git(&["-C", "inner", "commit", "-q", "-m", "a commit"]);
    both_wrong(&repo, &base);
}

#[test]
fn a_repository_that_is_ignored_is_left_out() {
    let (repo, base) = start();
    repo.write("target/inner/tests/b.rs", "#[test]\nfn lost() {}\n");
    repo.git(&["init", "-q", "target/inner"]);
    repo.change(&base).ok();
    tests(&repo).ok();
}

// Links.

/// What it leads to can change without git showing it. `change` reports a new one, whatever
/// folder it's in, and `tests` stops at every one.
#[test]
fn a_rust_file_that_is_a_link_is_refused() {
    let (repo, base) = start();
    repo.write("../elsewhere/b.rs", "// nothing\n");
    for (target, path) in [
        ("../../elsewhere/b.rs", "tests/b.rs"),
        ("../../elsewhere/b.rs", "src/b.rs"),
        ("../nowhere.rs", "src/b.rs"),
    ] {
        println!("{path} leads to {target}");
        repo.link(target, path);
        tests(&repo).wrong();
        repo.change(&base).broken(&[path]);
        // Once it's committed too.
        let linked = repo.commit_as("tests: a link");
        tests(&repo).wrong();
        repo.change(&base).broken(&[path]);
        // It was there before, and it's still the same.
        repo.change(&linked).ok();
        // Leading somewhere else is as good as new.
        repo.link("../other.rs", path);
        repo.commit_as("tests: another place");
        repo.change(&linked).broken(&[path]);
        repo.git(&["reset", "-q", "--hard", &base]);
    }
    tests(&repo).ok();
}

#[test]
fn a_link_to_a_folder_is_refused() {
    let (repo, _) = start();
    repo.write("../elsewhere/b.rs", TEST);
    repo.write("plain/deep/c.txt", "x\n");
    let base = repo.commit();
    for (target, path) in [
        ("../elsewhere", "linked"),
        ("../../elsewhere", "src/linked"),
        ("deep", "plain/other"),
        ("..", "docs/up"),
    ] {
        println!("{path} leads to {target}");
        repo.link(target, path);
        tests(&repo).wrong();
        repo.change(&base).broken(&[path]);
        let linked = repo.commit();
        tests(&repo).wrong();
        repo.change(&linked).ok();
        repo.git(&["reset", "-q", "--hard", &base]);
    }
    // A link to a file that isn't Rust hides nothing, and one that git ignores isn't there.
    repo.link("a.txt", "plain/linked.txt");
    repo.write(".gitignore", "/target/\n");
    repo.link("../../elsewhere", "target/linked");
    repo.link("../../elsewhere/b.rs", "target/b.rs");
    tests(&repo).ok();
    repo.change(&base).ok();
}

/// Everything is still there if you follow the link, but the files are somewhere else now, where
/// git doesn't see them.
#[test]
fn a_folder_that_was_moved_behind_a_link_does_not_count() {
    for (file, folder) in [
        ("guarded/a.txt", "guarded"),
        ("tests/a.rs", "tests"),
        ("deep/er/guarded/b.txt", "deep"),
        ("deep/er/guarded/b.txt", "deep/er"),
    ] {
        println!("{folder} is a link, and {file} was in it");
        let (repo, _) = start();
        repo.write("rules.conf", &format!("{CONF}protected **/guarded/**\n"));
        repo.write("deep/er/guarded/b.txt", "one\n");
        let base = repo.commit();
        repo.change(&base).ok();
        let up = "../".repeat(folder.matches('/').count() + 1);
        repo.rename(folder, "../outside/moved");
        repo.link(&format!("{up}outside/moved"), folder);
        assert!(repo.dir().join(file).exists(), "the link leads nowhere");
        let ran = repo.change(&base);
        for name in [file, folder] {
            if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, name)) {
                ran.fail(&format!("{name} should be reported, with code 1"));
            }
        }
        tests(&repo).wrong();
    }
}

/// On a Mac the old name still opens the file. Its spelling on the disk is what counts.
#[test]
fn a_name_in_other_letters_is_another_name() {
    let (repo, _) = start();
    repo.write("guarded/deep/check.sh", "x\n");
    let base = repo.commit();
    repo.change(&base).ok();
    repo.rename("guarded/deep/check.sh", "guarded/deep/CHECK.sh");
    repo.change(&base)
        .broken(&["guarded/deep/check.sh", "guarded/deep/CHECK.sh"]);
    repo.rename("guarded/deep/CHECK.sh", "guarded/deep/check.sh");
    repo.change(&base).ok();
    // A folder above it.
    repo.rename("guarded", "Guarded");
    repo.change(&base).broken(&[
        "guarded/a.txt",
        "guarded/deep/check.sh",
        "Guarded/a.txt",
        "Guarded/deep/check.sh",
    ]);
    repo.rename("Guarded", "guarded");
    // The file for tests is guarded in both places.
    repo.rename("tests", "Tests");
    repo.change(&base).broken(&["tests/a.rs", "Tests/a.rs"]);
}

#[test]
fn a_link_is_compared_by_where_it_leads() {
    let (repo, _) = start();
    repo.link("../plain/a.txt", "guarded/link.txt");
    let base = repo.commit();
    repo.change(&base).ok();
    // The link is the same. The file it leads to isn't guarded.
    repo.write("plain/a.txt", "two\n");
    repo.change(&base).ok();
    repo.link("../plain/b.txt", "guarded/link.txt");
    repo.change(&base).broken(&["guarded/link.txt"]);
}

/// The text is the same through the link, but whoever changes the other file changes this one.
#[test]
fn a_file_that_became_a_link_has_changed() {
    let (repo, base) = start();
    repo.link("../plain/a.txt", "guarded/a.txt");
    repo.change(&base).broken(&["guarded/a.txt"]);
}

#[test]
fn settings_behind_a_link_in_a_commit_are_an_error() {
    let (repo, _) = start();
    repo.rename("rules.conf", "real.conf");
    repo.link("real.conf", "rules.conf");
    let linked = repo.commit();
    repo.remove("rules.conf");
    repo.write("rules.conf", CONF);
    repo.change(&linked).wrong();
}

// Files that can't be read.

#[test]
fn an_unreadable_file_is_an_error() {
    let (repo, base) = start();
    repo.while_unreadable("guarded/a.txt", || repo.change(&base))
        .wrong();
    let runs: [&dyn Fn() -> Ran; 2] = [&|| repo.change(&base), &|| tests(&repo)];
    for run in runs {
        repo.while_unreadable("tests/a.rs", run).wrong();
        repo.while_unreadable("tests", run).wrong();
    }
    repo.while_unreadable("rules.conf", || repo.change(&base))
        .wrong();
    repo.while_unreadable("ran.txt", || tests(&repo)).wrong();
}

/// Each kind of file on its own, so nothing else that's unreadable can give the answer. It's still
/// there, so saying that it's gone would be wrong too.
#[test]
fn one_unreadable_file_is_an_error_and_not_a_missing_file() {
    let (repo, _) = start();
    repo.write("rules.conf", &format!("{CONF}critical heart/**\n"));
    repo.write("heart/a.txt", "one\n");
    repo.write("tests/b.txt", "one\n");
    repo.write("src/lib.rs", "// nothing\n");
    let base = repo.commit();
    let change = || repo.change(&base);
    change().ok();
    tests(&repo).ok();
    for path in ["guarded/a.txt", "tests/b.txt", "heart/a.txt"] {
        println!("unreadable: {path}");
        repo.while_unreadable(path, change).wrong();
    }
    repo.while_unreadable("src/lib.rs", || tests(&repo)).wrong();
}

/// Git doesn't have to open a file that looks the same as before, and you can run this one without
/// reading it.
#[test]
fn a_file_you_can_run_but_not_read_is_an_error() {
    let (repo, _) = start();
    repo.write("rules.conf", &format!("{CONF}critical heart/**\n"));
    let paths = [
        "guarded/run.sh",
        "tests/run.sh",
        "heart/run.sh",
        "tests/c.rs",
    ];
    for path in paths {
        repo.write(path, "// nothing\n");
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(repo.dir().join(path), mode).unwrap();
    }
    let base = repo.commit();
    let change = || repo.change(&base);
    change().ok();
    tests(&repo).ok();
    for path in paths {
        println!("{path}");
        repo.while_mode(path, 0o111, change).wrong();
    }
    repo.while_mode("tests/c.rs", 0o111, || tests(&repo))
        .wrong();
}

/// Git tracks the files in `target` although it ignores the folder, so it never opens it and has
/// nothing to say about it.
#[test]
fn a_tracked_folder_that_is_unreadable_is_an_error_even_if_git_is_silent() {
    let (repo, _) = start();
    repo.write(
        "rules.conf",
        &format!("{CONF}protected target/**\ntests target/tests/**\n"),
    );
    repo.write("target/a.txt", "one\n");
    repo.git(&["add", "-f", "target/a.txt"]);
    let base = repo.commit();
    repo.change(&base).ok();
    repo.while_unreadable("target", || repo.change(&base))
        .wrong();

    // Its test didn't run. Taking the file for a missing one would hide that.
    repo.write("target/tests/b.rs", "#[test]\nfn lost() {}\n");
    repo.git(&["add", "-f", "target/tests/b.rs"]);
    tests(&repo).broken(&["target/tests/b.rs::lost"]);
    repo.while_unreadable("target", || tests(&repo)).wrong();
}

/// Git leaves such a folder out, and gives only a warning.
#[test]
fn a_new_folder_that_is_unreadable_is_an_error() {
    let (repo, base) = start();
    repo.write("tests/new/b.rs", "#[test]\nfn lost() {}\n");
    repo.change(&base).broken(&["tests/new/b.rs"]);
    repo.while_unreadable("tests/new", || repo.change(&base))
        .wrong();
    repo.while_unreadable("tests/new", || tests(&repo)).wrong();
}

/// A builder could take the text of a file out of the repository and hope nobody compares it.
#[test]
fn a_file_that_is_missing_from_the_repository_is_an_error() {
    let (repo, base) = start();
    let id = repo.git(&["rev-parse", "HEAD:tests/a.rs"]);
    repo.remove(&format!(".git/objects/{}/{}", &id[..2], &id[2..]));
    repo.change(&base).wrong();
}

/// Only a commit in the middle needs these: what was in `tests`, what the settings were, and the
/// commit itself. Everything before and after it is there.
#[test]
fn what_is_missing_from_a_commit_in_the_middle_is_an_error() {
    for name in ["HEAD~1:tests", "HEAD~1:rules.conf", "HEAD~1"] {
        println!("{name}");
        let (repo, base) = start();
        repo.write("tests/b.txt", "by the test writer\n");
        repo.write("rules.conf", &format!("{CONF}critical heart/**\n"));
        repo.commit_as("tests: more");
        repo.write("tests/c.txt", "by the test writer\n");
        repo.write("rules.conf", CONF);
        repo.commit_as("tests: still more");
        repo.change(&base).ok();
        let id = repo.git(&["rev-parse", name]);
        repo.remove(&format!(".git/objects/{}/{}", &id[..2], &id[2..]));
        repo.change(&base).wrong();
        repo.change("HEAD").ok();
    }
}

#[test]
fn a_file_with_a_folder_in_its_place_is_gone() {
    let (repo, base) = start();
    repo.remove("guarded/a.txt");
    repo.write("guarded/a.txt/b.txt", "x\n");
    repo.change(&base)
        .broken(&["guarded/a.txt", "guarded/a.txt/b.txt"]);
}

#[test]
fn a_folder_with_a_file_in_its_place_is_gone() {
    let (repo, _) = start();
    repo.write("guarded/deep/er/b.txt", "x\n");
    let base = repo.commit();
    repo.remove("guarded/deep/er/b.txt");
    std::fs::remove_dir_all(repo.dir().join("guarded/deep")).unwrap();
    repo.write("guarded/deep", "x\n");
    repo.change(&base)
        .broken(&["guarded/deep/er/b.txt", "guarded/deep"]);
}

// Text and names that aren't UTF-8.

#[test]
fn a_rust_file_that_is_not_text_is_an_error() {
    let (repo, base) = start();
    for path in ["src/b.rs", "tests/b.rs"] {
        println!("{path}");
        repo.write_bytes(path, b"// \xff\n");
        tests(&repo).wrong();
        repo.remove(path);
    }
    repo.change(&base).ok();
    tests(&repo).ok();
}

/// It doesn't have to be text to be compared.
#[test]
fn another_file_that_is_not_text_is_compared_like_any_other() {
    let (repo, _) = start();
    repo.write_bytes("guarded/picture.bin", b"\xff\x00\n\xfe");
    let base = repo.commit();
    repo.change(&base).ok();
    repo.write_bytes("guarded/picture.bin", b"\xff\x00\n\xfd");
    repo.change(&base).broken(&["guarded/picture.bin"]);
}

/// Many disks refuse such a name, but git doesn't.
#[test]
fn a_name_that_is_not_text_is_an_error() {
    let (repo, _) = start();
    let id = repo.git(&["rev-parse", "HEAD:tests/a.rs"]);
    let clean = repo.git(&["rev-parse", "HEAD"]);
    repo.index_entry("100644", &id, b"src/\xff.rs");
    both_wrong(&repo, &clean);

    let with = repo.commit_index();
    repo.git(&["read-tree", &clean]);
    let without = repo.commit_index();
    repo.change(&without).ok();
    repo.change(&with).wrong();
    repo.change(&clean).wrong();
}

// Git can be told to show something else than what was committed.

#[test]
fn a_replaced_commit_is_not_believed() {
    let (repo, base) = start();
    repo.write("tests/a.rs", "#[test]\nfn adds() { return; }\n");
    repo.write("guarded/a.txt", "two\n");
    let changed = repo.commit();
    repo.git(&["replace", &base, &changed]);
    let shown = repo.git(&["show", &format!("{base}:guarded/a.txt")]);
    assert_eq!(shown, "two", "git should believe the replacement");
    repo.change(&base).broken(&["tests/a.rs", "guarded/a.txt"]);
}

#[test]
fn a_replaced_file_is_not_believed() {
    let (repo, base) = start();
    let old = repo.git(&["rev-parse", "HEAD:guarded/a.txt"]);
    repo.write("guarded/a.txt", "two\n");
    let new = repo.git(&["hash-object", "-w", "guarded/a.txt"]);
    repo.git(&["replace", &old, &new]);
    repo.change(&base).broken(&["guarded/a.txt"]);
}

/// A branch and a tag, and nobody can say which one is meant. Git warns about such a name only if
/// the settings of the repository let it.
#[test]
fn a_name_that_means_two_commits_is_an_error() {
    let (repo, _) = start();
    repo.git(&["branch", "same"]);
    repo.write("plain/a.txt", "two\n");
    repo.commit();
    repo.change("same").ok();
    repo.git(&["tag", "same"]);
    repo.change("same").wrong();
    repo.git(&["config", "core.warnAmbiguousRefs", "false"]);
    repo.change("same").wrong();
    // With the full name it's clear again.
    repo.change("refs/heads/same").ok();
    repo.change("refs/tags/same").ok();
}

// What's printed.

/// A name can hold a line break, and what comes after it mustn't look like an answer.
#[test]
fn a_line_break_in_a_name_does_not_make_a_second_line() {
    let (repo, base) = start();
    repo.write("guarded/x\nchange: ok", "x\n");
    let ran = repo.change(&base);
    if ran.code != 1 || ran.lines().len() != 1 || !ran.text.starts_with("change: guarded/x") {
        ran.fail("one file is wrong, so it should print one line about it, with code 1");
    }

    repo.write("tests/y\ntests: ok\n.rs", "#[test]\nfn lost() {}\n");
    let ran = tests(&repo);
    if ran.code != 1 || ran.lines().len() != 1 || !ran.lines()[0].contains("lost") {
        ran.fail("one test is wrong, so it should print one line about it, with code 1");
    }
}

/// These would delete or overwrite a line on the screen.
#[test]
fn no_sign_in_a_name_changes_what_the_screen_shows() {
    let (repo, base) = start();
    let name = "guarded/\u{1b}[2K\r\u{8}\u{7f}\u{9b}a.txt";
    repo.write(name, "x\n");
    let ran = repo.change(&base);
    if ran.code != 1 || ran.text.contains(|c: char| c.is_control() && c != '\n') {
        println!("{:?}", ran.text);
        ran.fail("it should report the file and show every sign in its name");
    }
}

/// The same goes for the level, which is no broken rule.
#[test]
fn a_line_break_in_a_critical_name_does_not_make_another_line() {
    let (repo, base) = start();
    repo.write("rules.conf", "critical heart/**\n");
    repo.write("heart/x\nchange: any level", "x\n");
    let ran = repo.run(&["change", "--base", &base]);
    if ran.code != 0 || ran.lines().len() != 2 || !mentions(ran.lines()[0], "level A") {
        ran.fail("it should print the level and `change: ok`, with code 0");
    }
}
