//! The settings of this repository itself: `rules.conf` and what CI does.

mod common;

use common::{Repo, manifest, output};
use std::process::Command;

fn real(path: &str) -> String {
    let path = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("can't read {path}: {e}"))
}

/// Without these, one small file could change what every check means.
#[test]
fn what_the_checks_rely_on_is_protected() {
    let repo = Repo::git_with(&[("rules.conf", &real("rules.conf"))]);
    let paths = [
        "rust-toolchain",
        "rust-toolchain.toml",
        "crates/dtl-lang/rust-toolchain.toml",
        ".cargo/config.toml",
        "crates/.cargo/config",
        "clippy.toml",
        ".clippy.toml",
        "crates/dql-lang/clippy.toml",
        "rustfmt.toml",
        ".rustfmt.toml",
        "crates/dql-lang/src/rustfmt.toml",
        ".gitattributes",
        "crates/.gitattributes",
        ".gitignore",
        "tools/rules/src/lib.rs",
        "tools/rules/src/deep/a.rs",
        "tools/other/run.sh",
        "check.sh",
        ".github/workflows/ci.yml",
        ".github/workflows/other.yml",
        "Cargo.toml",
        "Cargo.lock",
        "crates/dtl-lang/Cargo.toml",
        "crates/dtl-lang/build.rs",
        "LICENSE",
    ];
    let base = repo.commit();
    for path in paths {
        repo.write(path, "");
    }
    repo.write("crates/dtl-lang/src/lib.rs", "");
    repo.change(&base).broken(&paths);
    // A change to one that was there.
    let base = repo.commit();
    for path in paths {
        repo.write(path, "# changed\n");
    }
    repo.write("rules.conf", &format!("{}# changed\n", real("rules.conf")));
    let all = [&paths[..], &["rules.conf"]].concat();
    repo.change(&base).broken(&all);
}

#[test]
fn a_change_to_the_checks_or_to_the_expression_language_is_level_a() {
    for (path, text) in [
        ("tools/rules/src/lib.rs", "// changed\n"),
        ("crates/dtl-lang/src/deep/a.rs", "// changed\n"),
        ("rules.conf", ""),
    ] {
        println!("{path}");
        let repo = Repo::git_with(&[("rules.conf", &real("rules.conf"))]);
        let base = repo.commit();
        repo.write(
            path,
            &format!(
                "{}{text}# changed\n",
                if path == "rules.conf" {
                    real(path)
                } else {
                    String::new()
                }
            ),
        );
        // Some of them are protected too, and that's approved here.
        if path.starts_with("crates/") {
            repo.commit()
        } else {
            repo.commit_as(&format!("agreed\n\nApprove: {path}"))
        };
        let ran = repo.run(&["change", "--base", &base, "--level", "B"]);
        ran.broken(&[path]);
        assert_eq!(ran.lines().len(), 1, "{}", ran.text);
    }
}

/// Every place where a test may be is guarded, and no other.
#[test]
fn files_that_hold_tests_are_known() {
    let test = "#[test]\nfn adds() {}\n";
    let repo = Repo::ran(&[], &[]);
    repo.write("rules.conf", &real("rules.conf"));
    repo.write("crates/a/Cargo.toml", &manifest("a"));
    for path in [
        "crates/a/src/tests.rs",
        "crates/a/src/b/tests.rs",
        "crates/a/src/c/tests/mod.rs",
        "crates/a/src/c/tests/deep.rs",
        "crates/a/tests/x.rs",
        "crates/a/tests/common/mod.rs",
    ] {
        repo.write(path, test);
        if path.starts_with("crates/a/src/") {
            repo.lead_to("crates/a/src/lib.rs", path);
        }
    }
    repo.write(
        "ran.txt",
        &output(&[
            (
                "unittests src/lib.rs",
                &[
                    "tests::adds",
                    "b::tests::adds",
                    "c::tests::adds",
                    "c::tests::deep::adds",
                ],
            ),
            ("tests/x.rs", &["adds", "common::adds"]),
        ]),
    );
    repo.tests(&[]).ok();
    repo.write(
        "crates/a/src/b.rs",
        &format!("{test}\n#[cfg(test)]\nmod tests;\n"),
    );
    repo.write("crates/a/src/test.rs", test);
    repo.tests(&[])
        .broken(&["crates/a/src/b.rs", "crates/a/src/test.rs"]);
}

/// The script stops at any other one, so what the crates ask for has to be the same.
#[test]
fn the_compiler_is_the_same_one_everywhere() {
    let script = real("check.sh");
    assert!(
        script.lines().any(|line| line == "rust=1.101.0"),
        "check.sh asks for another one"
    );
    let manifest = real("Cargo.toml");
    let asks: Vec<&str> = manifest
        .lines()
        .filter(|line| line.starts_with("rust-version"))
        .collect();
    assert_eq!(asks, ["rust-version = \"1.101.0\""]);
}

#[test]
fn the_script_can_be_run() {
    use std::os::unix::fs::PermissionsExt;
    let path = format!("{}/../../check.sh", env!("CARGO_MANIFEST_DIR"));
    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "{mode:o}");
}

// CI.

const ZEROS: &str = "0000000000000000000000000000000000000000";

/// What stands under the only `run: |` in the workflow.
fn ci_step() -> String {
    let text = real(".github/workflows/ci.yml");
    let (_, after) = text.split_once("run: |\n").expect("there's a `run: |`");
    assert!(
        !after.contains("run:"),
        "there's more than one step to look at"
    );
    let indent = after.len() - after.trim_start().len();
    after
        .lines()
        .take_while(|line| line.trim().is_empty() || line.starts_with(&" ".repeat(indent)))
        .map(|line| format!("{}\n", line.get(indent..).unwrap_or("")))
        .collect()
}

/// Runs the step as GitHub does, with a script in the place of `check.sh` that prints its base.
fn ci(repo: &Repo, pull: &str, before: &str, code: i32) -> (String, i32) {
    repo.write(
        "check.sh",
        &format!("#!/bin/sh\necho \"base: $RULES_BASE\"\nexit {code}\n"),
    );
    repo.git(&["update-index", "--add", "--chmod=+x", "check.sh"]);
    let path = repo.dir().join("check.sh");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(path, mode).unwrap();
    let output = Command::new("sh")
        .args(["-e", "-c", &ci_step()])
        .env("PULL", pull)
        .env("BEFORE", before)
        .env_remove("RULES_BASE")
        .current_dir(repo.dir())
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    println!(
        "{pull:?} and {before:?} gave {text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (text.trim().to_string(), output.status.code().unwrap())
}

#[test]
fn ci_says_where_the_change_begins() {
    let repo = Repo::git_with(&[("a.txt", "one\n")]);
    let first = repo.commit();
    let second = repo.commit();
    let third = repo.commit();
    let base = |commit: &str| (format!("base: {commit}"), 0);
    // A pull request, then a push, then the first push of all.
    assert_eq!(ci(&repo, &second, "", 0), base(&second));
    assert_eq!(ci(&repo, &second, &third, 0), base(&second));
    assert_eq!(ci(&repo, "", &second, 0), base(&second));
    assert_eq!(ci(&repo, "", ZEROS, 0), base(&first));
    assert_eq!(ci(&repo, "", "", 0), base(&first));
    // What the script says is what the job says.
    assert_eq!(ci(&repo, &second, "", 7).1, 7);
}

#[test]
fn ci_gets_the_whole_history_and_the_right_commits() {
    let text = real(".github/workflows/ci.yml");
    for line in [
        // Without it, the commit to compare with isn't there.
        "fetch-depth: 0",
        // Otherwise it's a merge with main, and main's newest tests would be new ones.
        "ref: ${{ github.event.pull_request.head.sha || github.sha }}",
        "PULL: ${{ github.event.pull_request.base.sha }}",
        "BEFORE: ${{ github.event.before }}",
    ] {
        assert!(
            text.lines().any(|l| l.trim() == line),
            "`{line}` is missing"
        );
    }
    for word in ["continue-on-error", "CI:", "RULES_LEVEL", "|| true"] {
        assert!(!text.contains(word), "`{word}` would make a check weaker");
    }
}
