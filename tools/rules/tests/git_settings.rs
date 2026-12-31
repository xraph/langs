//! Settings of git, in the repository, in your own configuration or in the environment. None of
//! them may change what `rules change` and `rules tests` say.

mod common;

use common::{Ran, Repo, manifest, output, run_in};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

const CONF: &str = "tests tests/**\n";
const TEST: &str = "#[test]\nfn adds() {}\n";
const LOST: &str = "#[test]\nfn lost() {}\n";

/// A repository with a test file and a run of its test, and its first commit.
fn start() -> (Repo, String) {
    let repo = Repo::git_with(&[
        ("rules.conf", CONF),
        ("Cargo.toml", &manifest("small")),
        ("tests/a.rs", TEST),
        ("ran.txt", &ran()),
    ]);
    let commit = repo.commit();
    repo.change(&commit).ok();
    tests(&repo).ok();
    (repo, commit)
}

/// What cargo prints about the one test.
fn ran() -> String {
    output(&[("tests/a.rs", &["adds"])])
}

fn tests(repo: &Repo) -> Ran {
    repo.tests(&[])
}

/// Written straight into the file, because some settings stop git itself from working there.
fn set(repo: &Repo, name: &str, value: &str) {
    repo.git(&["config", "--file", ".git/config", name, value]);
}

#[track_caller]
fn both_wrong(repo: &Repo, base: &str) {
    repo.change(base).wrong();
    tests(repo).wrong();
}

#[track_caller]
fn both_ok(repo: &Repo, base: &str) {
    repo.change(base).ok();
    tests(repo).ok();
}

/// Both commands still find the new file `tests/new.rs` with the test `lost`.
#[track_caller]
fn both_find_the_new_file(repo: &Repo, base: &str) {
    repo.change(base).broken(&["tests/new.rs"]);
    tests(repo).broken(&["tests/new.rs::lost"]);
}

/// A program at `path` that leaves the file `../mark` and then does `more`.
fn marking(repo: &Repo, path: &str, more: &str) -> PathBuf {
    let mark = repo.dir().join("../mark");
    repo.write(
        path,
        &format!("#!/bin/sh\n: >'{}'\n{more}\n", mark.display()),
    );
    let path = repo.dir().join(path);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.canonicalize().unwrap()
}

fn marked(repo: &Repo) -> bool {
    repo.dir().join("../mark").exists()
}

/// The real program, so a variable can be set for it without disturbing the other tests.
fn program(repo: &Repo, args: &[&str], set: &[(&str, String)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rules"))
        .args(args)
        .envs(set.iter().map(|(name, value)| (name, value)))
        .current_dir(repo.dir())
        .output()
        .unwrap()
}

#[track_caller]
fn same(with: &Output, without: &Output, what: &str) {
    let text = |output: &Output| String::from_utf8_lossy(&output.stdout).to_string();
    assert_eq!(
        (with.status.code(), text(with)),
        (without.status.code(), text(without)),
        "{what} changes the answer"
    );
}

// Files that git leaves out.

/// Only the `.gitignore` files are the same for everybody.
#[test]
fn your_own_ignore_lists_hide_no_new_test_file() {
    let (repo, base) = start();
    repo.write("tests/new.rs", LOST);
    both_find_the_new_file(&repo, &base);

    repo.write("../mine", "*.rs\n");
    let mine = repo.dir().join("../mine");
    let mine = mine.to_str().unwrap();
    set(&repo, "core.excludesFile", mine);
    let setting = format!("core.excludesFile={mine}");
    let hidden = repo.git(&["-c", &setting, "check-ignore", "tests/new.rs"]);
    assert_eq!(hidden, "tests/new.rs", "the list hides nothing from git");
    both_find_the_new_file(&repo, &base);
    set(&repo, "core.excludesFile", "/dev/null");

    repo.write(".git/info/exclude", "/tests/new.rs\n");
    let hidden = repo.git(&["check-ignore", "tests/new.rs"]);
    assert_eq!(hidden, "tests/new.rs", "the list hides nothing from git");
    both_find_the_new_file(&repo, &base);
}

/// Git looks in your home folder too.
#[test]
fn an_ignore_list_in_your_home_folder_hides_no_new_test_file() {
    let (repo, base) = start();
    repo.write("tests/new.rs", LOST);
    let change = ["change", "--base", &base, "--level", "A"];
    let list = ["tests", "--ran", "ran.txt"];
    repo.write("../home/.config/git/ignore", "*.rs\n");
    repo.write("../home/mine", "*.rs\n");
    repo.write("../other/.gitconfig", "[core]\n\texcludesFile = ~/mine\n");
    repo.write("../other/mine", "*.rs\n");
    for home in ["../home", "../other"] {
        let home = repo.dir().join(home).canonicalize().unwrap();
        let home = home.to_str().unwrap();
        let set = [
            ("HOME", home.to_string()),
            ("XDG_CONFIG_HOME", format!("{home}/.config")),
        ];
        for args in [&change[..], &list] {
            let without = program(&repo, args, &[]);
            assert_eq!(without.status.code(), Some(1), "{}", args[0]);
            same(&program(&repo, args, &set), &without, home);
        }
    }
}

#[test]
fn a_gitignore_leaves_files_out() {
    let (repo, _) = start();
    repo.write(".gitignore", "/tests/scratch/\n*.new.rs\n");
    repo.write("tests/deep/.gitignore", "/made.rs\n");
    let base = repo.commit();
    for path in [
        "tests/scratch/x.rs",
        "tests/x.new.rs",
        "src/x.new.rs",
        "tests/deep/made.rs",
    ] {
        repo.write(path, LOST);
    }
    both_ok(&repo, &base);
    // The second list is only about its own folder.
    repo.write("tests/made.rs", LOST);
    repo.change(&base).broken(&["tests/made.rs"]);
    tests(&repo).broken(&["tests/made.rs::lost"]);
}

/// With this setting `/TESTS/` would mean `tests` too, and only on some machines.
#[test]
fn a_pattern_in_another_case_hides_no_new_test_file() {
    for pattern in ["/TESTS/", "NEW.rs", "*.RS"] {
        println!("{pattern}");
        let (repo, _) = start();
        repo.write(".gitignore", &format!("{pattern}\n"));
        let base = repo.commit();
        repo.write("tests/new.rs", LOST);
        for value in ["false", "true"] {
            set(&repo, "core.ignoreCase", value);
            both_find_the_new_file(&repo, &base);
        }
        let hidden = repo.git(&["check-ignore", "tests/new.rs"]);
        assert_eq!(hidden, "tests/new.rs", "the pattern hides nothing from git");
    }
}

/// A Mac can write an accent as a sign of its own, and with this setting git shows such a name in
/// another way than it's on the disk. The file is there, so it mustn't look like a missing one.
#[test]
fn a_new_test_file_with_an_accent_of_its_own_is_found() {
    let (repo, base) = start();
    let name = "tests/ne\u{301}w.rs";
    repo.write(name, LOST);
    for value in ["true", "false"] {
        set(&repo, "core.precomposeUnicode", value);
        repo.change(&base).broken(&[name]);
        tests(&repo).broken(&[&format!("{name}::lost")]);
    }
}

// Programs that git would run.

/// Git asks this program which files have changed. It could do anything, and say anything.
#[test]
fn a_program_that_watches_the_files_is_never_run() {
    let (repo, _) = start();
    let watcher = marking(&repo, "../watcher", "printf 'token\\0'");
    // Git keeps the answers in its index, and the files it knew before it could be believed.
    set(&repo, "core.fsmonitor", &quoted(&watcher));
    set(&repo, "core.untrackedCache", "true");
    let base = repo.commit();
    repo.git(&["update-index", "--fsmonitor"]);
    repo.git(&["status"]);
    assert!(marked(&repo), "git doesn't run it, so this shows nothing");

    repo.remove("../mark");
    both_ok(&repo, &base);
    repo.write("tests/new.rs", LOST);
    both_find_the_new_file(&repo, &base);
    repo.write("tests/a.rs", "#[test]\nfn adds() { }\n");
    repo.change(&base).broken(&["tests/a.rs", "tests/new.rs"]);
    assert!(!marked(&repo), "a program of the repository was run");
}

/// A repository can have files that are still somewhere else. Git would fetch them when it needs
/// them, and that runs programs and uses the network.
#[test]
fn a_missing_file_is_never_fetched() {
    // Two of the same, because git keeps what it fetched.
    let prepared = || {
        let (repo, base) = start();
        repo.git(&["clone", "-q", "--bare", ".", "../from"]);
        let sends = marking(&repo, "../sends", "exec git-upload-pack \"$@\"");
        repo.git(&["remote", "add", "origin", "../from"]);
        set(&repo, "remote.origin.uploadpack", &quoted(&sends));
        set(&repo, "remote.origin.promisor", "true");
        set(&repo, "extensions.partialClone", "origin");
        set(&repo, "core.repositoryFormatVersion", "1");
        repo.git(&["-C", "../from", "config", "uploadpack.allowFilter", "true"]);
        let any = "uploadpack.allowAnySHA1InWant";
        repo.git(&["-C", "../from", "config", any, "true"]);
        let id = repo.git(&["rev-parse", "HEAD:tests/a.rs"]);
        repo.remove(&format!(".git/objects/{}/{}", &id[..2], &id[2..]));
        (repo, base)
    };
    let (repo, _) = prepared();
    repo.git(&["cat-file", "blob", "HEAD:tests/a.rs"]);
    assert!(marked(&repo), "git doesn't fetch it, so this shows nothing");

    let (repo, base) = prepared();
    repo.change(&base).wrong();
    assert!(!marked(&repo), "the missing file was fetched");

    // Nor if the one who starts the program asks git for it.
    let change = ["change", "--base", &base, "--level", "A"];
    let output = program(&repo, &change, &[("GIT_NO_LAZY_FETCH", "0".to_string())]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!marked(&repo), "the missing file was fetched");
}

/// Git gives the name of such a program to a shell.
fn quoted(path: &std::path::Path) -> String {
    format!("'{}'", path.display())
}

// Repositories whose files are somewhere else.

#[test]
fn a_repository_whose_files_are_somewhere_else_is_an_error() {
    let (repo, base) = start();
    repo.write("../elsewhere/x.txt", "x\n");
    let elsewhere = repo.dir().join("../elsewhere").canonicalize().unwrap();
    for place in [
        "../../elsewhere",
        elsewhere.to_str().unwrap(),
        // The folder around this one, and one inside it.
        "../..",
        "../tests",
        "../../nowhere",
    ] {
        println!("{place}");
        set(&repo, "core.worktree", place);
        both_wrong(&repo, &base);
    }
}

#[test]
fn a_bare_repository_is_an_error() {
    let (repo, base) = start();
    set(&repo, "core.bare", "true");
    both_wrong(&repo, &base);
    set(&repo, "core.bare", "false");
    both_ok(&repo, &base);

    repo.git(&["clone", "-q", "--bare", ".", "../bare"]);
    repo.write("../bare/rules.conf", CONF);
    repo.write("../bare/tests/a.rs", TEST);
    repo.write("../bare/Cargo.toml", &manifest("small"));
    repo.write("../bare/ran.txt", &ran());
    let bare = repo.dir().join("../bare");
    run_in(&bare, &["change", "--base", &base]).wrong();
    run_in(&bare, &["tests", "--ran", "ran.txt"]).wrong();
}

/// From there git shows only a part of the files.
#[test]
fn a_folder_inside_a_repository_is_an_error() {
    let (repo, _) = start();
    repo.write("inner/rules.conf", CONF);
    repo.write("inner/tests/b.rs", TEST);
    repo.write("inner/Cargo.toml", &manifest("inner"));
    repo.write("inner/ran.txt", &ran());
    // Tracked, and then new, and then ignored.
    for step in ["tracked", "new", "ignored"] {
        println!("{step}");
        let base = match step {
            "tracked" => repo.commit(),
            "new" => {
                repo.git(&["rm", "-q", "-r", "--cached", "inner"]);
                repo.commit_index()
            }
            _ => {
                repo.write(".gitignore", "/inner/\n");
                repo.commit()
            }
        };
        let inner = repo.dir().join("inner");
        let change = ["change", "--base", &base, "--level", "A"];
        run_in(&inner, &change).wrong();
        run_in(&inner, &["tests", "--ran", "ran.txt"]).wrong();
    }
}

/// A second folder with files for the same repository has its own files, so it works.
#[test]
fn a_second_work_tree_works() {
    let (repo, base) = start();
    repo.git(&["worktree", "add", "-q", "../second", "-b", "second"]);
    let second = repo.dir().join("../second");
    let change = ["change", "--base", &base, "--level", "A"];
    let list = ["tests", "--ran", "ran.txt"];
    run_in(&second, &change).ok();
    run_in(&second, &list).ok();
    repo.write("../second/tests/new.rs", LOST);
    run_in(&second, &change).broken(&["tests/new.rs"]);
    run_in(&second, &list).broken(&["tests/new.rs::lost"]);
    both_ok(&repo, &base);
}

// Variables.

/// Git sets some of these itself when it runs a hook. Each one would send git to another
/// repository, another list of files or another history, make it print more, or stop it with a
/// setting that makes no sense.
#[test]
fn variables_for_git_do_not_change_the_answer() {
    let (repo, _) = start();
    // Git tracks this one although it's ignored, so with another index it's gone.
    repo.write(".gitignore", "/tests/kept.rs\n");
    repo.write("tests/kept.rs", "#[test]\nfn kept() {}\n");
    repo.git(&["add", "-f", "tests/kept.rs"]);
    repo.commit();
    let commit = repo.commit();
    repo.write("tests/new.rs", LOST);
    let (other, _) = start();
    other.write("tests/other.rs", "#[test]\nfn other() {}\n");
    other.commit();

    let at = |path: &str| other.dir().join(path).to_str().unwrap().to_string();
    let git = at(".git");
    other.write("../commits", &format!("{commit}\n"));
    let commits = at("../commits");
    let text = |name: &'static str, value: &str| (name, value.to_string());
    let all = [
        vec![("GIT_DIR", git.clone())],
        vec![("GIT_INDEX_FILE", at(".git/index"))],
        vec![("GIT_INDEX_FILE", at("none"))],
        vec![("GIT_WORK_TREE", at(""))],
        vec![("GIT_DIR", git.clone()), ("GIT_WORK_TREE", at(""))],
        vec![("GIT_OBJECT_DIRECTORY", at(".git/objects"))],
        vec![("GIT_COMMON_DIR", git)],
        vec![text("GIT_CONFIG_PARAMETERS", "'core.abbrev'='nonsense'")],
        vec![
            text("GIT_CONFIG_COUNT", "1"),
            text("GIT_CONFIG_KEY_0", "core.abbrev"),
            text("GIT_CONFIG_VALUE_0", "nonsense"),
        ],
        vec![("GIT_SHALLOW_FILE", commits.clone())],
        vec![("GIT_GRAFT_FILE", commits)],
        vec![text("GIT_TRACE", "1")],
    ];
    // The parent of the last commit, so the history counts too.
    let change = ["change", "--base", "HEAD~1", "--level", "A"];
    let list = ["tests", "--ran", "ran.txt"];
    for (args, names) in [
        (&change[..], &["tests/new.rs"][..]),
        (&list, &["tests/new.rs::lost", "tests/kept.rs::kept"]),
    ] {
        // Without them it says what the library says.
        repo.run(args).broken(names);
        let without = program(&repo, args, &[]);
        assert_eq!(without.status.code(), Some(1));
        assert_eq!(
            String::from_utf8_lossy(&without.stdout),
            repo.run(args).text
        );
        for set in &all {
            let with = program(&repo, args, set);
            same(&with, &without, &format!("{}: {set:?}", args[0]));
        }
    }
}

// History.

/// A builder's commit that touches the tests, and after it one of the test writer that doesn't.
/// Gives the base and both.
fn with_a_bad_commit() -> (Repo, [String; 3]) {
    let (repo, base) = start();
    repo.write("tests/b.rs", "// by the builder\n");
    let bad = repo.commit_as("the code");
    repo.write("tests/c.rs", "// by the test writer\n");
    let last = repo.commit_as("tests: more");
    repo.change(&base).broken(&["tests/b.rs"]);
    repo.change(&bad).ok();
    (repo, [base, bad, last])
}

/// Git keeps a list of commits and their parents to be faster. If that's wrong, a commit can be
/// left out, and `HEAD~1` is another one than the one that's really there.
#[test]
fn a_wrong_list_of_commits_is_not_used() {
    let (repo, [base, bad, last]) = with_a_bad_commit();
    repo.git(&["commit-graph", "write", "--reachable"]);
    let path = repo.dir().join(".git/objects/info/commit-graph");
    let mut bytes = std::fs::read(&path).unwrap();
    replace_parent(&mut bytes, &last, &bad, &base);
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, bytes).unwrap();
    let parent = ["-c", "core.commitGraph=true", "rev-parse", "HEAD~1"];
    assert_eq!(repo.git(&parent), base, "git doesn't believe the list");

    set(&repo, "core.commitGraph", "true");
    repo.change(&base).broken(&["tests/b.rs"]);
    repo.change("HEAD~1").ok();
}

/// Git has two more files that change what comes before a commit. Neither is in a commit itself,
/// so nobody else would see it.
#[test]
fn a_history_that_only_git_makes_up_is_not_believed() {
    let (repo, [base, _, last]) = with_a_bad_commit();
    set(&repo, "advice.graftFileDeprecated", "false");
    for (file, line, parents) in [
        ("info/grafts", format!("{last} {base}\n"), base.as_str()),
        ("shallow", format!("{last}\n"), ""),
    ] {
        println!("{file}");
        repo.write(&format!(".git/{file}"), &line);
        let shown = repo.git(&["log", "-1", "--format=%P"]);
        assert_eq!(shown, parents, "git doesn't believe the file");
        let ran = repo.change(&base);
        if ran.code == 0 || ran.text.contains("change: ok") {
            ran.fail("a commit was left out, so it can't hold");
        }
        repo.remove(&format!(".git/{file}"));
    }
}

/// The same with a good commit on both sides, so the line that git shows begins and ends as it
/// should, and only the one in the middle is gone.
#[test]
fn a_commit_hidden_in_the_middle_is_not_believed() {
    let (repo, base) = start();
    repo.write("tests/b.rs", "// by the test writer\n");
    let first = repo.commit_as("tests: more");
    repo.write("tests/a.rs", "// by the builder\n");
    repo.commit_as("the code");
    repo.write("tests/c.rs", "// by the test writer\n");
    let last = repo.commit_as("tests: once more");
    repo.change(&base).broken(&["tests/a.rs"]);
    set(&repo, "advice.graftFileDeprecated", "false");
    repo.write(".git/info/grafts", &format!("{last} {first}\n"));
    let shown = repo.git(&["log", "--format=%H", &format!("{base}..")]);
    assert_eq!(
        shown,
        format!("{last}\n{first}"),
        "git doesn't believe the file"
    );
    let ran = repo.change(&base);
    if ran.code == 0 || ran.text.contains("change: ok") {
        ran.fail("a commit was left out, so it can't hold");
    }
}

/// A message is read as it's stored, whatever git would show.
#[test]
fn settings_for_messages_do_not_change_an_approval() {
    let (repo, _) = start();
    repo.write("rules.conf", "protected guarded/**\n");
    let base = repo.commit();
    let message = "größer\n\nApprove: guarded/größe.txt";
    repo.write("guarded/größe.txt", "one\n");
    repo.commit_as(message);
    // This one is written into the commit.
    set(&repo, "i18n.commitEncoding", "ISO-8859-1");
    repo.write("guarded/größe.txt", "two\n");
    repo.commit_as(message);
    repo.change(&base).ok();
    for (name, value) in [
        ("i18n.logOutputEncoding", "ISO-8859-1"),
        ("i18n.logOutputEncoding", "UTF-16"),
        ("log.showSignature", "true"),
        ("format.pretty", "%h"),
        ("color.ui", "always"),
        ("log.date", "nonsense"),
    ] {
        println!("{name}={value}");
        set(&repo, name, value);
        repo.change(&base).ok();
    }
}

/// The signature stands before the message, and it has lines of its own.
#[test]
fn a_signed_commit_is_read_like_any_other() {
    let (repo, _) = start();
    repo.write("rules.conf", "protected guarded/**\n");
    let base = repo.commit();
    repo.write("guarded/a.txt", "one\n");
    repo.commit_as("tests: signed\n\nApprove: guarded/a.txt");
    let plain = repo.git(&["cat-file", "commit", "HEAD"]);
    let signature = "\ngpgsig -----BEGIN SSH SIGNATURE-----\n \n Approve: b.txt\n -----END SSH SIGNATURE-----\n\n";
    repo.write("../signed", &plain.replacen("\n\n", signature, 1));
    let signed = repo.git(&["hash-object", "-t", "commit", "-w", "../signed"]);
    repo.git(&["update-ref", "HEAD", &signed]);
    let ran = repo.change(&base);
    ran.ok();
    ran.tells(&[
        (&signed, ": tests: signed"),
        (&signed, " approves guarded/a.txt"),
    ]);
}

/// Changes the first parent of `child` in a commit-graph file, from `before` to `after`.
fn replace_parent(bytes: &mut [u8], child: &str, before: &str, after: &str) {
    let number = |at: usize, long: usize, bytes: &[u8]| {
        let part = &bytes[at..at + long];
        part.iter()
            .fold(0, |sum, byte| sum << 8 | usize::from(*byte))
    };
    // After 8 bytes comes a table of the chunks: a name of 4 bytes and a place of 8.
    let chunk = |name: &[u8], bytes: &[u8]| {
        let entry = (8..).step_by(12).find(|at| bytes[*at..].starts_with(name));
        number(entry.unwrap() + 4, 8, bytes)
    };
    let (ids, about) = (chunk(b"OIDL", bytes), chunk(b"CDAT", bytes));
    let long = child.len() / 2;
    let place = |id: &str, bytes: &[u8]| {
        let hex = |at: usize| -> String {
            let id = &bytes[ids + at * long..][..long];
            id.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        (0..bytes.len() / long).find(|at| hex(*at) == id).unwrap()
    };
    let (before, after) = (place(before, bytes), place(after, bytes));
    // For each commit: the id of its folder, two parents of 4 bytes, and 8 bytes about its age.
    let parent = about + place(child, bytes) * (long + 16) + long;
    assert_eq!(number(parent, 4, bytes), before, "that isn't its parent");
    bytes[parent..parent + 4].copy_from_slice(&u32::try_from(after).unwrap().to_be_bytes());
}
