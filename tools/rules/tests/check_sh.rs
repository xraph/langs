//! `check.sh`: what it calls, when it stops, and what its last line says.
//!
//! Each test copies the script into a small repository and puts a false `cargo` and `rustc` before
//! the real ones. They write down how they were called.

mod common;

use common::{Repo, output};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The script of this repository.
fn script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../check.sh")
}

/// The compiler that the checks are made for.
const RUST: &str = "1.101.0";

/// Says that it's this version, and then this happens.
fn rustc(version: &str, then: &str) -> String {
    format!("if [ \"$1\" = --version ]; then echo \"rustc {version} (a b)\"; exit; fi\n{then}")
}

/// Writes down the call, and then does what the test has asked for in `../does/<call>`.
const CARGO: &str = r#"beside=${0%/bin/*}
for word in "$@"; do printf '[%s]' "$word"; done >>"$beside/calls.txt"
echo >>"$beside/calls.txt"
call=$1
if [ "$1" = run ]; then
    while [ "$1" != -- ]; do shift; done
    shift
    call="rules $1"
elif [ "$1 $3" = 'clippy --lib' ]; then
    call="clippy --lib"
elif [ "$1" = llvm-cov ]; then
    case $2 in --version | report) call="llvm-cov $2" ;; esac
fi
if [ -f "$beside/does/$call" ]; then . "$beside/does/$call"; fi
"#;

const NOTHING: &str = "changes were not checked, the level was not checked, cases were not checked, branches were not measured";

/// What `cargo llvm-cov report --json` prints, shortened, with these numbers for branches.
fn report(count: u32, covered: u32) -> String {
    format!(
        "cat <<END\n{{\"data\":[{{\"files\":[],\"totals\":{{\n  \"branches\": {{\"count\": {count}, \"covered\": {covered}, \"notcovered\": 0, \"percent\": 9}},\n  \"lines\": {{\"count\": 7, \"covered\": 7}}}}}}]}}\nEND"
    )
}

/// A repository with one commit, a crate and the script. Everything holds in it, and the compiler
/// can't count branches.
fn start() -> Repo {
    let repo = Repo::git_with(&[("a.txt", "one\n")]);
    std::fs::copy(script(), repo.dir().join("check.sh")).unwrap();
    repo.false_program("cargo", CARGO);
    repo.false_program("rustc", &rustc(RUST, "exit 1"));
    // The real one doesn't let the test choose the place on every system.
    repo.false_program(
        "mktemp",
        "mkdir \"${0%/bin/*}/tmp/work\" && echo \"${0%/bin/*}/tmp/work\"",
    );
    has_crates(&repo, &["crates/a/Cargo.toml"]);
    repo.write("crates/a/Cargo.toml", "[lints]\nworkspace = true\n");
    repo.commit();
    repo
}

/// From now on `cargo` does this when it's called like that.
fn does(repo: &Repo, call: &str, what: &str) {
    repo.write(&format!("../does/{call}"), &format!("{what}\n"));
}

/// From now on `cargo` says that these are the crates of the workspace.
fn has_crates(repo: &Repo, manifests: &[&str]) {
    has_crates_in(repo, &repo.dir(), manifests);
}

/// The same, and this is what it calls the folder at the top. It gives whole paths.
fn has_crates_in(repo: &Repo, top: &Path, manifests: &[&str]) {
    let packages: Vec<String> = manifests
        .iter()
        .map(|path| {
            let path = top.join(path);
            format!("{{\"manifest_path\":\"{}\"}}", path.display())
        })
        .collect();
    let top = top.display();
    let answer = format!(
        "echo '{{\"packages\":[{}],\"workspace_members\":[],\"resolve\":null,\"target_directory\":\"{top}/target\",\"version\":1,\"workspace_root\":\"{top}\",\"metadata\":null}}'",
        packages.join(",")
    );
    does(repo, "metadata", &answer);
}

/// From now on this command of `rules` is the real one.
fn real_rules(repo: &Repo, command: &str) {
    let program = env!("CARGO_BIN_EXE_rules");
    does(
        repo,
        &format!("rules {command}"),
        &format!("exec '{program}' \"$@\""),
    );
}

struct Checked {
    code: i32,
    text: String,
    /// One for each call of cargo, `[fmt][--check]`.
    calls: Vec<String>,
}

fn check(repo: &Repo, env: &[(&str, &str)]) -> Checked {
    let calls = repo.dir().join("../calls.txt");
    std::fs::write(&calls, "").unwrap();
    std::fs::create_dir_all(repo.dir().join("../tmp")).unwrap();
    let path = std::env::var("PATH").unwrap();
    let mut command = Command::new(repo.dir().join("check.sh"));
    for name in [
        "CI",
        "RULES_BASE",
        "RULES_LEVEL",
        "RULES_ALLOW_OUTSIDE",
        "CARGO_LLVM_COV_SETUP",
    ] {
        command.env_remove(name);
    }
    let output = command
        .env(
            "PATH",
            format!("{}:{path}", repo.dir().join("../bin").display()),
        )
        .envs(env.iter().copied())
        // It has to find its own folder.
        .current_dir(repo.dir().join(".."))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let left: Vec<_> = std::fs::read_dir(repo.dir().join("../tmp"))
        .unwrap()
        .collect();
    assert!(left.is_empty(), "it left something behind: {left:?}");
    let checked = Checked {
        code: output.status.code().expect("the script ends by itself"),
        text: String::from_utf8(output.stdout).unwrap()
            + &String::from_utf8(output.stderr).unwrap(),
        calls: std::fs::read_to_string(calls)
            .unwrap()
            .lines()
            .map(String::from)
            .collect(),
    };
    println!(
        "{env:?} gave {}:\n{}\n{:#?}\n",
        checked.code, checked.text, checked.calls
    );
    checked
}

impl Checked {
    /// The last line of the script itself. The false programs print nothing after it.
    fn last(&self) -> &str {
        self.text.trim_end().lines().last().unwrap_or("")
    }

    /// Everything held, and only these weren't checked. Their order is free.
    #[track_caller]
    fn holds_except(&self, missing: &str) {
        assert_eq!(self.code, 0, "everything holds here");
        let last = self.last();
        let sorted = |list: &str| {
            let mut list: Vec<String> = list.split(", ").map(String::from).collect();
            list.sort();
            list
        };
        let named = last.strip_prefix("everything holds, except: ");
        assert_eq!(named.map(sorted), Some(sorted(missing)), "it says: {last}");
    }

    /// It ended with an error, and says so.
    #[track_caller]
    fn stopped(&self) {
        assert_ne!(self.code, 0, "it should have stopped with an error");
        assert!(
            !self.text.contains("everything holds"),
            "it says that everything holds"
        );
        assert!(
            self.text.contains("stopped, because"),
            "it doesn't say that it stopped"
        );
    }

    /// It stopped before it called cargo, and `why` is in what it says.
    #[track_caller]
    fn stopped_at_once(&self, why: &str) {
        self.stopped();
        assert_eq!(self.calls, [""; 0], "it called cargo");
        assert!(self.text.contains(why), "it doesn't say {why}");
    }

    /// The words that `rules` got after this command.
    #[track_caller]
    fn rules(&self, command: &str) -> Vec<&str> {
        let start = format!("[--][{command}]");
        let calls: Vec<&str> = self
            .calls
            .iter()
            .filter_map(|call| call.split_once(&start))
            .map(|(_, words)| words)
            .collect();
        assert_eq!(calls.len(), 1, "`rules {command}` should run once");
        assert!(
            calls[0].is_empty() || calls[0].ends_with(']'),
            "a word has a line break in it"
        );
        let words = calls[0].trim_start_matches('[').trim_end_matches(']');
        words.split("][").filter(|word| !word.is_empty()).collect()
    }
}

// Steps.

#[test]
fn every_step_runs_in_order() {
    let repo = start();
    let base = repo.git(&["rev-parse", "HEAD"]);
    let checked = check(&repo, &[("RULES_BASE", &base)]);
    let starts = [
        "[fmt][--check]",
        "[metadata]",
        "[clippy][--workspace][--all-targets]",
        "[clippy][--workspace][--lib][--bins]",
        "[test][--workspace]",
        "[run]",
        "[run]",
        "[run]",
        "[run]",
        "[llvm-cov][--version]",
        "[llvm-cov][--workspace]",
    ];
    assert_eq!(checked.calls.len(), starts.len());
    for (call, start) in checked.calls.iter().zip(starts) {
        assert!(call.starts_with(start), "{call} should begin with {start}");
    }
    let lists = "[clippy::disallowed_methods][{}][clippy::disallowed_macros]";
    for (call, level) in checked.calls[2..4].iter().zip(["-A", "-F"]) {
        let end = format!("[--][-D][warnings][{level}]{}", lists.replace("{}", level));
        assert!(call.ends_with(&end), "{call} should end with {end}");
    }
    for (call, rule) in checked.calls[5..]
        .iter()
        .zip(["layers", "dependencies", "tests", "change"])
    {
        assert!(
            call.contains(&format!("[-p][rules][--][{rule}]")),
            "{call} should be {rule}"
        );
    }
    // The lock file decides which crates there are, and none of these may change it.
    for call in checked.calls[1..9].iter().chain(&checked.calls[10..]) {
        assert!(
            call.contains("[--locked]"),
            "{call} may change the lock file"
        );
    }
}

/// Every step that fails stops the script, and nothing is called after it.
#[test]
fn a_step_that_fails_stops_everything() {
    let repo = start();
    does(&repo, "llvm-cov --version", "exit 0");
    does(&repo, "llvm-cov report", &report(3, 3));
    repo.false_program("rustc", &rustc(RUST, "exit 0"));
    let env = [("RULES_BASE", "HEAD"), ("RULES_LEVEL", "A")];
    check(&repo, &env).holds_except("no commit was compared, cases were not checked");
    let steps = [
        "fmt",
        "metadata",
        "clippy",
        "clippy --lib",
        "test",
        "rules layers",
        "rules dependencies",
        "rules tests",
        "rules change",
        "llvm-cov",
        "llvm-cov report",
    ];
    for (number, step) in steps.iter().enumerate() {
        for code in [1, 2, 101] {
            println!("{step} ends with {code}");
            let path = format!("../does/{step}");
            let before = std::fs::read_to_string(repo.dir().join(&path)).unwrap_or_default();
            does(
                &repo,
                step,
                &format!("echo \"what's wrong\" >&2\nexit {code}"),
            );
            let checked = check(&repo, &env);
            repo.write(&path, &before);
            checked.stopped();
            // Asking for the version of the coverage tool is a call too.
            let calls = number + 1 + usize::from(number > 8);
            assert_eq!(checked.calls.len(), calls, "it went on after {step}");
            assert!(checked.text.contains("what's wrong"), "it doesn't show why");
        }
    }
}

/// `rules` needs everything that was printed, and so do you.
#[test]
fn both_streams_of_the_run_are_shown_and_handed_on() {
    let repo = start();
    does(
        &repo,
        "test",
        "echo 'on the first'; echo 'on the second' >&2",
    );
    does(&repo, "rules tests", "sed 's/^/rules read: /' \"$3\"");
    let checked = check(&repo, &[]);
    checked.holds_except(NOTHING);
    for line in ["on the first", "on the second"] {
        assert!(
            checked.text.contains(&format!("\n{line}\n")),
            "{line} isn't shown"
        );
        assert!(
            checked.text.contains(&format!("rules read: {line}\n")),
            "{line} is lost"
        );
    }
    let words = checked.rules("tests");
    assert_eq!((words.len(), words[0]), (2, "--ran"));
}

/// Colours would stand between the words that `rules` looks for, and your own settings can make
/// cargo or a test print more, less or in another order, or a check pass that shouldn't.
#[test]
fn your_own_settings_change_nothing() {
    let repo = start();
    let show = "env | sort | sed -n -e 's/^CARGO/kept: &/p' -e 's/^RUST/kept: &/p' -e 's/^CLIPPY/kept: &/p'";
    does(&repo, "test", show);
    let set = [
        ("CARGO_TERM_COLOR", "always"),
        ("CARGO_TERM_VERBOSE", "true"),
        ("CARGO_TERM_QUIET", "true"),
        ("CARGO_TERM_PROGRESS_WHEN", "always"),
        ("CARGO_TERM_PROGRESS_WIDTH", "80"),
        ("RUST_TEST_THREADS", "1"),
        ("RUST_TEST_NOCAPTURE", "1"),
        ("RUST_TEST_SHUFFLE", "1"),
        ("RUST_TEST_SOMETHING_NEW", "one\ntwo"),
        ("RUSTFLAGS", "--cap-lints allow"),
        ("RUSTDOCFLAGS", "--cfg x"),
        ("RUSTC", "/not/there"),
        ("RUSTC_WRAPPER", "/not/there"),
        ("RUST_BACKTRACE", "1"),
        ("CARGO_ENCODED_RUSTFLAGS", "--cfg=x"),
        ("CARGO_BUILD_TARGET", "x"),
        ("CARGO_PROFILE_TEST_DEBUG_ASSERTIONS", "false"),
        ("CLIPPY_CONF_DIR", "/not/there"),
        // These only say where things are, and how much runs at once.
        ("CARGO_HOME", "/a/home"),
        ("CARGO_TARGET_DIR", "/a/target"),
        ("CARGO_BUILD_JOBS", "3"),
        ("RUSTUP_HOME", "/a/rustup"),
        ("RUSTUP_TOOLCHAIN", "one"),
        // rustup sets this one itself when it runs these tests.
        ("RUSTUP_TOOLCHAIN_SOURCE", "default"),
    ];
    let checked = check(&repo, &set);
    checked.holds_except(NOTHING);
    let kept: Vec<&str> = checked
        .text
        .lines()
        .filter_map(|line| line.strip_prefix("kept: "))
        .collect();
    assert_eq!(
        kept,
        [
            "CARGO_BUILD_JOBS=3",
            "CARGO_HOME=/a/home",
            "CARGO_TARGET_DIR=/a/target",
            "CARGO_TERM_COLOR=never",
            "RUSTUP_HOME=/a/rustup",
            "RUSTUP_TOOLCHAIN=one",
            "RUSTUP_TOOLCHAIN_SOURCE=default",
        ]
    );
}

/// Cargo says that all is well, and a test ended the program before the others.
#[test]
fn a_test_that_ended_early_stops_everything() {
    let repo = start();
    repo.write("rules.conf", common::TESTS);
    repo.write("Cargo.toml", &common::manifest("small"));
    repo.write(
        "tests/x.rs",
        "#[test]\nfn adds() {}\n#[test]\nfn ends() { std::process::exit(0) }\n",
    );
    real_rules(&repo, "tests");
    // Cargo writes to both streams.
    does(&repo, "test", "cat \"$beside/prints.txt\" >&2");
    let whole = output(&[("tests/x.rs", &["adds", "ends"])]);
    repo.write("../prints.txt", &whole);
    check(&repo, &[]).holds_except(NOTHING);
    repo.write("../prints.txt", whole.split_once("test adds").unwrap().0);
    let checked = check(&repo, &[]);
    checked.stopped();
    assert!(
        checked.text.contains("\ntests: "),
        "`rules tests` should say what's wrong"
    );
}

/// The real cargo, in a workspace like this one. Crates from a folder keep the format they came
/// with, and ours can't have it.
#[test]
fn the_format_is_checked_for_our_crates_and_for_no_others() {
    let odd = "pub fn one() -> u32 { 1 }\n";
    let right = "pub fn one() -> u32 {\n    1\n}\n";
    let repo = start();
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\", \"tools/rules\"]\n\
         exclude = [\"vendor\"]\n[workspace.lints.rust]\nmissing_docs = \"allow\"\n",
    );
    let lints = "[lints]\nworkspace = true";
    let uses = "[dependencies]\nlow = { path = \"../../vendor/low\" }\n\
                next = { path = \"../../../next\" }\n";
    repo.package("crates/a", "a", "0.1.0", "", &format!("{uses}\n{lints}"));
    repo.package("crates/x", "x", "0.1.0", "", lints);
    repo.package("tools/rules", "rules", "0.1.0", "", lints);
    repo.package("vendor/low", "low", "0.1.0", "", "");
    repo.package("../next", "next", "0.1.0", "", "");
    repo.write("vendor/low/src/lib.rs", odd);
    repo.write("../next/src/lib.rs", odd);
    repo.write("crates/x/src/lib.rs", "pub mod deep;\n");
    repo.write("crates/x/src/deep.rs", right);
    repo.write("crates/x/tests/t.rs", right);
    repo.write("tools/rules/src/main.rs", "fn main() {}\n");
    repo.write("crates/a/src/lib.rs", right);
    repo.write("tools/rules/src/lib.rs", right);
    repo.lock();
    // Without the false programs.
    let real = format!("PATH=${{PATH#*:}} exec '{}' \"$@\" 2>&1", env!("CARGO"));
    does(&repo, "fmt", &real);
    does(&repo, "metadata", &real);
    check(&repo, &[]).holds_except(NOTHING);
    for path in [
        "crates/a/src/lib.rs",
        "crates/x/src/deep.rs",
        "crates/x/tests/t.rs",
        "tools/rules/src/lib.rs",
        "tools/rules/src/main.rs",
    ] {
        println!("{path}");
        let before = std::fs::read_to_string(repo.dir().join(path)).unwrap();
        repo.write(path, odd);
        let checked = check(&repo, &[]);
        checked.stopped();
        assert_eq!(checked.calls, ["[fmt][--check]"], "the format is wrong");
        assert!(checked.text.contains(path), "it doesn't show {path}");
        repo.write(path, &before);
    }
    check(&repo, &[]).holds_except(NOTHING);
}

// What stops it before anything else.

#[test]
fn in_ci_it_needs_to_know_where_the_change_begins() {
    let repo = start();
    check(&repo, &[("CI", "true")]).stopped_at_once("RULES_BASE");
    check(&repo, &[("CI", "1"), ("RULES_BASE", "")]).stopped_at_once("RULES_BASE");
    check(&repo, &[("CI", "true"), ("RULES_BASE", "HEAD")]).holds_except(
        "no commit was compared, the level was not checked, cases were not checked, branches were not measured",
    );
    check(&repo, &[("CI", "")]).holds_except(NOTHING);
}

/// Then `cargo` could be any program, and it could say anything.
#[test]
fn a_file_that_can_replace_the_compiler_stops_it_before_the_first_call() {
    let repo = start();
    for name in [
        "rust-toolchain",
        "rust-toolchain.toml",
        ".cargo/config.toml",
    ] {
        println!("{name}");
        repo.write(name, "");
        let first = name.split('/').next().unwrap();
        check(&repo, &[]).stopped_at_once(first);
        check(&repo, &[("CI", "true"), ("RULES_BASE", "HEAD")]).stopped_at_once(first);
        repo.remove(name);
        let _ = std::fs::remove_dir(repo.dir().join(first));
        // A link counts too, also one that leads nowhere yet.
        repo.link("../nowhere", first);
        check(&repo, &[]).stopped_at_once(first);
        repo.remove(first);
    }
    check(&repo, &[]).holds_except(NOTHING);
}

#[test]
fn a_base_that_does_not_exist_stops_it() {
    let repo = start();
    for base in [
        "nowhere",
        "1234567890123456789012345678901234567890",
        "--all",
    ] {
        let checked = check(&repo, &[("RULES_BASE", base)]);
        checked.stopped();
        assert_eq!(checked.calls, [""; 0], "it called cargo");
    }
}

/// Git sets these for a hook, and they would lead to another repository.
#[test]
fn it_looks_at_its_own_repository_even_in_a_hook() {
    let repo = start();
    let base = repo.git(&["rev-parse", "HEAD"]);
    repo.commit_as("tests: more");
    let other = Repo::git_with(&[("b.txt", "")]);
    other.commit();
    let folder = other.dir().join(".git");
    let folder = folder.to_str().unwrap();
    let checked = check(&repo, &[("RULES_BASE", &base), ("GIT_DIR", folder)]);
    assert_eq!(checked.rules("change"), ["--base", &base]);
}

// Where the change begins.

/// The other branch got new tests in the meantime. This one doesn't have them, and it hasn't lost
/// them either.
#[test]
fn a_branch_that_is_behind_is_compared_with_the_commit_where_it_left() {
    let repo = start();
    repo.write("rules.conf", "protected guarded/**\ntests tests/**\n");
    repo.write("guarded/a.txt", "one\n");
    let left = repo.commit_as("the last one in common");
    repo.git(&["checkout", "-q", "-b", "mine"]);
    repo.write("tests/mine.rs", "");
    repo.commit_as("tests: mine");
    repo.git(&["checkout", "-q", "main"]);
    repo.write("tests/theirs.rs", "");
    repo.write("guarded/a.txt", "two\n");
    let theirs = repo.commit_as("tests: theirs\n\nApprove: guarded/a.txt");
    repo.git(&["checkout", "-q", "mine"]);
    real_rules(&repo, "change");
    for base in ["main", &theirs, &left] {
        let checked = check(&repo, &[("RULES_BASE", base)]);
        assert_eq!(checked.rules("change"), ["--base", &left]);
        checked.holds_except(
            "the level was not checked, cases were not checked, branches were not measured",
        );
        let line = |line: &str| line.starts_with("base: ") && line.contains(&left);
        assert!(
            checked.text.lines().any(line),
            "it should say which commit it took"
        );
    }
}

/// Without a commit in common there's nothing to compare with.
#[test]
fn a_branch_with_another_history_stops_it() {
    let repo = start();
    repo.git(&["checkout", "-q", "--orphan", "other"]);
    repo.commit_as("the first one here");
    check(&repo, &[("RULES_BASE", "main")]).stopped_at_once("main");
}

/// The real `rules` reads the messages itself. What it says about them is shown.
#[test]
fn a_commit_that_approves_its_change_passes_and_another_one_does_not() {
    let repo = start();
    repo.write("rules.conf", "protected guarded/**\n");
    repo.write("guarded/the plan.txt", "one\n");
    let base = repo.commit_as("the base");
    real_rules(&repo, "change");
    let env = [("RULES_BASE", base.as_str()), ("RULES_LEVEL", "C")];
    let missing = "cases were not checked, branches were not measured";
    repo.write("guarded/the plan.txt", "two\n");
    repo.commit_as("agree to it\n\nApprove: guarded/the plan.txt");
    let checked = check(&repo, &env);
    checked.holds_except(missing);
    assert!(checked.text.contains(" approves guarded/the plan.txt\n"));
    repo.write("guarded/the plan.txt", "three\n");
    repo.commit_as("one more change");
    let checked = check(&repo, &env);
    checked.stopped();
    assert!(checked.text.contains("guarded/the plan.txt"));
}

// The level and the last line.

#[test]
fn the_level_is_handed_on() {
    let repo = start();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let checked = check(&repo, &[("RULES_BASE", "HEAD"), ("RULES_LEVEL", "B")]);
    assert!(checked.text.contains("there is no commit since then"));
    assert_eq!(checked.rules("change"), ["--base", &head, "--level", "B"]);
    checked
        .holds_except("no commit was compared, cases were not checked, branches were not measured");
    // Without a base nothing looks at the level.
    check(&repo, &[("RULES_LEVEL", "B")]).holds_except(NOTHING);
    // And `RULES_ALLOW_OUTSIDE=1` passes `--allow-outside` to `rules change`.
    let checked = check(
        &repo,
        &[("RULES_BASE", "HEAD"), ("RULES_ALLOW_OUTSIDE", "1")],
    );
    assert_eq!(
        checked.rules("change"),
        ["--base", &head, "--allow-outside"]
    );
}

/// The real `rules change`, on a commit in a folder of another project and one of our own. Only
/// with the word for it does the whole range have to stay in such folders.
#[test]
fn only_one_word_holds_the_whole_range_to_other_projects() {
    let repo = start();
    repo.write("rules.conf", "outside studio\n");
    repo.write("studio/a.txt", "one\n");
    let base = repo.commit();
    real_rules(&repo, "change");
    let only = [("RULES_BASE", base.as_str())];
    let held = [only[0], ("RULES_ALLOW_OUTSIDE", "1")];
    repo.write("studio/a.txt", "two\n");
    repo.commit();
    let checked = check(&repo, &only);
    assert_eq!(checked.code, 0);
    let stays = " touches only outside folder studio\n";
    assert!(checked.text.contains(stays));
    assert_eq!(check(&repo, &held).code, 0);
    repo.write("a.txt", "two\n");
    repo.commit();
    assert_eq!(check(&repo, &only).code, 0);
    let mixes = " mixes outside folder studio with engine files\n";
    let checked = check(&repo, &held);
    checked.stopped();
    assert!(checked.text.contains(mixes));
    // Only `1` is that word.
    for other in ["0", "yes", "true", "", "11", "-1", "1 "] {
        let checked = check(&repo, &[only[0], ("RULES_ALLOW_OUTSIDE", other)]);
        assert_eq!(checked.code, 0, "{other:?} is another word");
        assert!(
            !checked.calls.concat().contains("--allow-outside"),
            "{other:?} was taken for it"
        );
    }
    // Both in one commit is wrong without it too.
    repo.write("studio/a.txt", "three\n");
    repo.write("a.txt", "three\n");
    repo.commit();
    let checked = check(&repo, &only);
    checked.stopped();
    assert!(checked.text.contains(mixes));
}

#[test]
fn the_last_line_names_everything_that_was_not_checked() {
    let repo = start();
    let base = [("RULES_BASE", "HEAD~1")];
    repo.commit();
    check(&repo, &[]).holds_except(NOTHING);
    check(&repo, &base).holds_except(
        "the level was not checked, cases were not checked, branches were not measured",
    );
    does(&repo, "llvm-cov --version", "exit 0");
    check(&repo, &base).holds_except(
        "the level was not checked, cases were not checked, branches were not measured",
    );
    repo.false_program("rustc", &rustc(RUST, "exit 0"));
    does(&repo, "llvm-cov report", &report(3, 3));
    check(&repo, &base).holds_except("the level was not checked, cases were not checked");
    check(&repo, &[]).holds_except(
        "changes were not checked, the level was not checked, cases were not checked",
    );
}

/// On `main` itself, `main` is today's commit. Nothing was looked at then, and the last line is all
/// that many people read.
#[test]
fn the_last_line_says_when_there_was_no_commit_to_compare() {
    let repo = start();
    let missing = "the level was not checked, cases were not checked, branches were not measured";
    let before = repo.git(&["rev-parse", "HEAD"]);
    repo.write("a.txt", "two\n");
    repo.commit();
    let head = repo.git(&["rev-parse", "HEAD"]);
    for changed in [false, true] {
        println!("something isn't committed: {changed}");
        if changed {
            repo.write("a.txt", "three\n");
        }
        for base in ["main", "HEAD", &head] {
            check(&repo, &[("RULES_BASE", base)])
                .holds_except(&format!("no commit was compared, {missing}"));
        }
        for base in ["HEAD~1", &before] {
            check(&repo, &[("RULES_BASE", base)]).holds_except(missing);
        }
    }
    // This one is ahead of today's commit, so there's nothing in between either.
    repo.git(&["checkout", "-q", "-f", "-b", "behind", "HEAD~1"]);
    for base in ["main", &head] {
        check(&repo, &[("RULES_BASE", base)])
            .holds_except(&format!("no commit was compared, {missing}"));
    }
}

/// The comment at the top is what people copy.
#[test]
fn its_comment_names_a_base_that_compares_something() {
    let text = std::fs::read_to_string(script()).unwrap();
    let comment: Vec<&str> = text
        .lines()
        .take_while(|line| line.starts_with('#'))
        .collect();
    let bases: Vec<&str> = comment
        .iter()
        .flat_map(|line| line.split_whitespace())
        .filter_map(|word| word.strip_prefix("RULES_BASE="))
        .collect();
    println!("{}", comment.join("\n"));
    assert!(!bases.is_empty(), "it doesn't say how to set RULES_BASE");
    assert!(!bases.contains(&"main"), "on `main` that's today's commit");
}

// Coverage.

#[test]
fn every_line_and_every_branch_has_to_be_covered() {
    let repo = start();
    does(&repo, "llvm-cov --version", "exit 0");
    does(&repo, "llvm-cov", "echo \"setup: $CARGO_LLVM_COV_SETUP\"");
    repo.false_program("rustc", &rustc(RUST, "exit 0"));
    let all = |checked: &Checked| {
        let call = checked
            .calls
            .iter()
            .find(|call| call.contains("--fail-under"))
            .unwrap();
        for word in ["--workspace", "--locked"] {
            assert!(call.contains(&format!("[{word}]")), "{call} has no {word}");
        }
        for what in ["lines", "functions", "regions"] {
            assert!(
                call.contains(&format!("[--fail-under-{what}][100]")),
                "{call} without {what}"
            );
        }
        // The tool would download a missing part of the compiler.
        assert!(checked.text.contains("setup: no"));
        call.contains("[--branch]")
    };
    for (count, covered) in [(120, 120), (0, 0)] {
        does(&repo, "llvm-cov report", &report(count, covered));
        let checked = check(&repo, &[]);
        checked.holds_except(
            "changes were not checked, the level was not checked, cases were not checked",
        );
        assert!(all(&checked), "it should ask for branches");
    }
    for (count, covered) in [(120, 119), (12, 1), (1, 0)] {
        does(&repo, "llvm-cov report", &report(count, covered));
        check(&repo, &[]).stopped();
    }
    for nothing in [
        "",
        "echo '{}'",
        "echo '{\"data\":[{\"totals\":{\"lines\":{}}}]}'",
    ] {
        println!("the report: {nothing}");
        does(&repo, "llvm-cov report", nothing);
        check(&repo, &[]).stopped();
    }
    // This compiler can't count branches.
    repo.false_program("rustc", &rustc(RUST, "exit 1"));
    let checked = check(&repo, &[]);
    assert!(!all(&checked), "it shouldn't ask for branches");
}

/// A run without the tool would say nothing about the coverage, so there is none.
#[test]
fn without_the_tool_for_coverage_it_stops() {
    let repo = start();
    does(&repo, "llvm-cov --version", "exit 101");
    let checked = check(&repo, &[]);
    checked.stopped();
    assert!(checked.text.contains("cargo-llvm-cov is not installed"));
    assert_eq!(checked.calls.last().unwrap(), "[llvm-cov][--version]");
}

/// `cargo llvm-cov` leaves them out without a word.
#[test]
fn a_file_that_the_coverage_would_miss_stops_it() {
    for (path, named) in [
        ("crates/a/src/write_tests.rs", "crates/a/src/write_tests.rs"),
        (
            "crates/a/src/deep/write-tests.rs",
            "crates/a/src/deep/write-tests.rs",
        ),
        // The folder can have other letters too.
        ("crates/a/Src/write_tests.rs", "crates/a/Src/write_tests.rs"),
        (
            "crates/a/SRC/deep/write-tests.rs",
            "crates/a/SRC/deep/write-tests.rs",
        ),
        (
            "tools/rules/Src/write_tests.rs",
            "tools/rules/Src/write_tests.rs",
        ),
        // A Mac opens it for `mod write_tests;`, and then the name in the coverage is that one.
        ("crates/a/src/write_Tests.RS", "crates/a/src/write_Tests.RS"),
        (
            "tools/rules/src/write_tests.rs",
            "tools/rules/src/write_tests.rs",
        ),
        ("crates/a/src/examples/b.rs", "crates/a/src/examples"),
        (
            "crates/a/src/deep/benches/mod.rs",
            "crates/a/src/deep/benches",
        ),
        // Here it takes `a` for a version, and the file for one of Rust's own.
        ("crates/a/src/rustc/a/b.rs", "crates/a/src/rustc"),
    ] {
        println!("{path}");
        let repo = start();
        repo.write(path, "");
        let checked = check(&repo, &[]);
        checked.stopped();
        assert!(checked.text.contains(named), "it doesn't name {named}");
    }
    let repo = start();
    for path in [
        "crates/a/src/tests.rs",
        "crates/a/src/latests.rs",
        "crates/a/src/write_tests_a.rs",
        "crates/a/src/write_test.rs",
        "crates/a/tests/write_tests.rs",
        "docs/examples/b.rs",
    ] {
        repo.write(path, "");
    }
    check(&repo, &[]).holds_except(NOTHING);
}

/// A branch inside a macro isn't counted, so half of it could go without a test at 100%.
#[test]
fn a_macro_of_our_own_in_a_crate_stops_it() {
    let made = "macro_rules! twice {\n    ($a:expr) => {\n        $a + $a\n    };\n}\n";
    for path in [
        "crates/a/src/lib.rs",
        "crates/a/src/deep/er/b.rs",
        "crates/b-c/src/main.rs",
        // Everywhere in the folder, and not only in `src`.
        "crates/a/lib.rs",
        "crates/a/build.rs",
        "crates/a/deep/er/b.rs",
        "crates/deep/er/b/src/lib.rs",
        // On a Mac cargo finds these as well.
        "crates/a/Src/lib.rs",
        "crates/a/SRC/deep/b.rs",
        "crates/a/src/b.RS",
        "crates/a/src/b.Rs",
        // Only `tests.rs` and `tests`, in exactly these letters, are for tests.
        "crates/a/src/Tests.rs",
        "crates/a/src/tests.RS",
        "crates/a/Tests/b.rs",
        "crates/a/src/TESTS/b.rs",
        "crates/a/src/tests2/b.rs",
        // Files for tests are only those that a `tests` line in `rules.conf` matches.
        "crates/a/src/test.rs",
        "crates/a/src/mytests/b.rs",
        // This crate is only called like that.
        "crates/tests/src/lib.rs",
        "crates/tests/src/deep/b.rs",
    ] {
        println!("{path}");
        let repo = start();
        repo.write(path, &format!("//! What it does.\n\nmod b {{\n{made}}}\n"));
        let checked = check(&repo, &[]);
        checked.stopped();
        assert!(checked.text.contains(path), "it doesn't name {path}");
    }
    // It looks for the word, so a comment counts as well.
    let repo = start();
    repo.write("crates/a/src/b.rs", "// Not a macro_rules! yet.\n");
    let checked = check(&repo, &[]);
    checked.stopped();
    assert!(checked.text.contains("crates/a/src/b.rs"));
    let repo = start();
    for path in [
        "crates/a/src/tests.rs",
        "crates/a/src/b/tests.rs",
        "crates/a/src/b/tests/mod.rs",
        "crates/a/src/b/tests/deep/c.rs",
        "crates/a/tests/x.rs",
        "crates/a/tests/common/mod.rs",
        "crates/a/tests/b.RS",
        "crates/a/tests.rs",
        "crates/a/b.txt",
        "vendor/a/src/lib.rs",
        "tools/rules/src/lib.rs",
        "tools/rules/tests/x.rs",
    ] {
        repo.write(path, made);
    }
    repo.write("crates/a/src/lib.rs", "pub mod macro_rules_are_not_here;\n");
    check(&repo, &[]).holds_except(NOTHING);
}

/// Code for the release build isn't there while coverage is measured.
#[test]
fn code_that_asks_for_the_kind_of_build_stops_it() {
    for (path, text) in [
        (
            "crates/a/src/lib.rs",
            "#[cfg(not(debug_assertions))]\nfn a() {}\n",
        ),
        (
            "crates/a/src/deep/er/b.rs",
            "fn a() -> bool {\n    cfg!(debug_assertions)\n}\n",
        ),
        (
            "crates/b-c/src/main.rs",
            "#[cfg(\n    debug_assertions\n)]\n",
        ),
        // It looks for the word, so a comment counts as well.
        ("crates/a/src/b.rs", "// Nothing about debug_assertions.\n"),
        ("crates/a/b.rs", "// debug_assertions\n"),
        ("crates/a/Src/b.rs", "// debug_assertions\n"),
        ("crates/a/src/d.RS", "// debug_assertions\n"),
        ("crates/a/src/Tests/b.rs", "// debug_assertions\n"),
        ("crates/a/src/c.rs", "/* debug_assertions */\n"),
        // This crate is only called like that.
        ("crates/tests/src/lib.rs", "// debug_assertions\n"),
        ("crates/tests/src/deep/b.rs", "// debug_assertions\n"),
    ] {
        println!("{path}");
        let repo = start();
        repo.write(path, text);
        let checked = check(&repo, &[]);
        checked.stopped();
        assert!(checked.text.contains(path), "it doesn't name {path}");
    }
    let repo = start();
    let word = "#[cfg(debug_assertions)]\nfn a() {}\n";
    for path in [
        "crates/a/src/tests.rs",
        "crates/a/src/b/tests.rs",
        "crates/a/src/b/tests/deep/c.rs",
        "crates/a/tests/x.rs",
        "crates/tests/src/tests.rs",
        "tools/rules/src/lib.rs",
    ] {
        repo.write(path, word);
    }
    // This one is something else.
    repo.write(
        "crates/a/src/lib.rs",
        "fn a() {\n    debug_assert!(true);\n}\n",
    );
    check(&repo, &[]).holds_except(NOTHING);
}

// The compiler.

#[test]
fn another_compiler_stops_it_before_the_first_call() {
    let repo = start();
    for other in [
        "1.0.0",
        "1.100.0",
        "1.102.0",
        "1.101.0-nightly",
        "1.101.00",
        "",
    ] {
        repo.false_program("rustc", &rustc(other, "exit 1"));
        let checked = check(&repo, &[]);
        checked.stopped_at_once(&format!("this is rustc {other}"));
        assert!(checked.text.contains(RUST), "it doesn't say which it needs");
    }
    repo.false_program("rustc", "exit 1");
    check(&repo, &[]).stopped_at_once(RUST);
}

// Lints.

/// Cargo gives a crate without these lines no warning, and none of the lints either.
#[test]
fn a_crate_without_the_list_of_lints_is_named() {
    let repo = start();
    for text in [
        "",
        "[package]\nname = \"a\"\n",
        "[lints]\nworkspace = false\n",
        "[lints.rust]\nmissing_docs = \"allow\"\n",
        "# [lints]\n# workspace = true\n",
        "a = \"\"\"\n[lints]\nworkspace = true\n\"\"\"\n",
        "#[lints]\nworkspace = true\n",
    ] {
        repo.write("crates/a/Cargo.toml", text);
        let checked = check(&repo, &[]);
        checked.stopped();
        assert!(checked.text.contains("crates/a/Cargo.toml"), "{text}");
    }
    repo.write(
        "crates/a/Cargo.toml",
        "[package]\n\n[lints]\nworkspace = true\n\n \n",
    );
    check(&repo, &[]).holds_except(NOTHING);
    // All of them are looked at, and all that are wrong are named.
    let two = ["crates/b/Cargo.toml", "crates/c d/Cargo.toml"];
    has_crates(&repo, &[two[0], "crates/a/Cargo.toml", two[1]]);
    for path in two {
        repo.write(path, "");
    }
    let checked = check(&repo, &[]);
    checked.stopped();
    for name in two {
        assert!(checked.text.contains(name), "{name} is missing");
    }
    assert!(!checked.text.contains("crates/a/Cargo.toml"));
    does(&repo, "metadata", "echo '{\"packages\":[]}'");
    check(&repo, &[]).stopped();
}

/// It looks for hidden code only in two folders, so a crate anywhere else could hide anything.
#[test]
fn a_crate_in_another_folder_stops_it() {
    let lints = "[package]\n\n[lints]\nworkspace = true\n";
    for path in [
        "Cargo.toml",
        "engine/Cargo.toml",
        // It has no folder of its own there.
        "crates/Cargo.toml",
        "vendor/crates/b/Cargo.toml",
        "crates-old/b/Cargo.toml",
        "tools/b/Cargo.toml",
        "tools/rules-old/Cargo.toml",
        "tools/deep/tools/rules/Cargo.toml",
        "../crates/b/Cargo.toml",
    ] {
        println!("{path}");
        let repo = start();
        repo.write(path, lints);
        // Cargo names a place next to the repository without the `..`.
        let beside = repo.dir().parent().unwrap().display().to_string();
        let named = path.replace("..", &beside);
        // It's found among others, too.
        has_crates(&repo, &["crates/a/Cargo.toml", &named]);
        let checked = check(&repo, &[]);
        checked.stopped();
        assert!(checked.text.contains(path.trim_start_matches("../")));
    }
    let repo = start();
    let fine = [
        "crates/a/Cargo.toml",
        "crates/deep/er/b/Cargo.toml",
        "tools/rules/Cargo.toml",
    ];
    for path in fine {
        repo.write(path, lints);
    }
    has_crates(&repo, &fine);
    check(&repo, &[]).holds_except(NOTHING);
}

/// A Mac finds the folder under a path in other letters, and cargo then uses that path. A link to
/// the folder is the same on every system.
#[test]
fn the_folder_at_the_top_is_the_one_that_cargo_names() {
    let repo = start();
    let beside = repo.dir().parent().unwrap().to_path_buf();
    repo.link("repo", "../other");
    let mut tops = vec![beside.join("other")];
    if beside.join("REPO").exists() {
        tops.push(beside.join("REPO"));
    }
    let lints = "[lints]\nworkspace = true\n";
    repo.write("tools/rules/Cargo.toml", lints);
    repo.write("engine/Cargo.toml", lints);
    for top in tops {
        println!("{}", top.display());
        has_crates_in(
            &repo,
            &top,
            &["crates/a/Cargo.toml", "tools/rules/Cargo.toml"],
        );
        check(&repo, &[]).holds_except(NOTHING);
        has_crates_in(&repo, &top, &["crates/a/Cargo.toml", "engine/Cargo.toml"]);
        let checked = check(&repo, &[]);
        checked.stopped();
        assert!(checked.text.contains("engine/Cargo.toml"));
    }
}

/// The real clippy with the real `clippy.toml`. It finds each of them inside a macro too, where the
/// other lints about them see nothing. Tests may use them.
#[test]
fn code_that_can_panic_stops_it_and_a_test_may() {
    let methods = [
        ("Option<u8>", "$a.unwrap()", "Option::unwrap"),
        ("Option<u8>", "$a.expect(\"b\")", "Option::expect"),
        ("Result<u8, u8>", "$a.unwrap()", "Result::unwrap"),
        ("Result<u8, u8>", "$a.expect(\"b\")", "Result::expect"),
        ("Result<u8, u8>", "$a.unwrap_err()", "Result::unwrap_err"),
        (
            "Result<u8, u8>",
            "$a.expect_err(\"b\")",
            "Result::expect_err",
        ),
        ("u8", "std::panic::panic_any($a)", "panic::panic_any"),
        (
            "std::alloc::Layout",
            "std::alloc::handle_alloc_error($a)",
            "alloc::handle_alloc_error",
        ),
        ("u8", "panic!(\"{}\", $a)", "std::panic"),
        ("u8", "core::panic!(\"{}\", $a)", "core::panic"),
        ("u8", "unreachable!(\"{}\", $a)", "std::unreachable"),
        ("u8", "todo!(\"{}\", $a)", "std::todo"),
        ("u8", "unimplemented!(\"{}\", $a)", "std::unimplemented"),
    ];
    let repo = start();
    let settings = script().with_file_name("clippy.toml");
    std::fs::copy(settings, repo.dir().join("clippy.toml")).unwrap();
    repo.write("Cargo.toml", &common::manifest("small"));
    repo.write("src/lib.rs", "");
    repo.lock();
    // Without the false programs.
    let real = format!("PATH=${{PATH#*:}} exec '{}' \"$@\" 2>&1", env!("CARGO"));
    does(&repo, "clippy", &real);
    does(&repo, "clippy --lib", &real);
    for in_macro in [true, false] {
        let mut text = String::new();
        for (at, (kind, code, _)) in methods.iter().enumerate() {
            text += &if in_macro {
                format!(
                    "macro_rules! m{at} {{\n    ($a:expr) => {{\n        {code}\n    }};\n}}\npub fn f{at}(a: {kind}) -> u8 {{\n    m{at}!(a)\n}}\n"
                )
            } else {
                let code = code.replace("$a", "a");
                format!("pub fn f{at}(a: {kind}) -> u8 {{\n    {code}\n}}\n")
            };
        }
        repo.write("tests/x.rs", "");
        repo.write("src/lib.rs", &text);
        let checked = check(&repo, &[]);
        checked.stopped();
        for (.., name) in methods {
            let found =
                |line: &str| line.contains("disallowed") && line.contains(&format!("{name}`"));
            assert!(checked.text.lines().any(found), "{name} isn't found");
        }
        assert!(checked.calls.last().unwrap().contains("[--lib]"));
        // The same as a test.
        repo.write("src/lib.rs", "");
        repo.write("tests/x.rs", &text);
        check(&repo, &[]).holds_except(NOTHING);
    }
    repo.write("tests/x.rs", "");
    repo.write(
        "src/lib.rs",
        "#[allow(clippy::disallowed_methods)]\npub fn a(b: Option<u8>) -> u8 {\n    b.unwrap()\n}\n",
    );
    check(&repo, &[]).stopped();
}
