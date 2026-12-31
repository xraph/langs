//! What the tests share: small real repositories and workspaces in a temporary folder, and
//! checks on what `rules` printed.

// Every test file is a program of its own and uses only a part of this.
#![allow(dead_code, reason = "every test file uses only a part of this")]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Makes git and cargo behave the same on every machine, whatever the user's own settings are.
/// It has to be the environment of the whole test program, because `rules` starts git itself.
fn prepare() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let set = [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "Test"),
            ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
            ("GIT_COMMITTER_NAME", "Test"),
            ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_CONFIG_COUNT", "5"),
            ("GIT_CONFIG_KEY_0", "commit.gpgSign"),
            ("GIT_CONFIG_VALUE_0", "false"),
            ("GIT_CONFIG_KEY_1", "core.hooksPath"),
            ("GIT_CONFIG_VALUE_1", "/dev/null"),
            ("GIT_CONFIG_KEY_2", "core.excludesFile"),
            ("GIT_CONFIG_VALUE_2", "/dev/null"),
            ("GIT_CONFIG_KEY_3", "core.attributesFile"),
            ("GIT_CONFIG_VALUE_3", "/dev/null"),
            ("GIT_CONFIG_KEY_4", "gc.auto"),
            ("GIT_CONFIG_VALUE_4", "0"),
            ("CARGO_NET_OFFLINE", "true"),
        ];
        // Git sets these when it runs a hook. Left in place, the tests would work on the
        // repository around them instead of on their own.
        let unset = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_PREFIX",
            "GIT_OBJECT_DIRECTORY",
            "GIT_COMMON_DIR",
            "GIT_NAMESPACE",
        ];
        // SAFETY: this runs once, before the first test starts a program or reads a variable,
        // and nothing here reads the environment without going through the standard library.
        unsafe {
            for (name, value) in set {
                std::env::set_var(name, value);
            }
            for name in unset {
                std::env::remove_var(name);
            }
        }
    });
}

/// Two names that are one on a Mac: capitals, and every special character that stands for plain
/// letters there.
pub const SAME: [(&str, &str); 14] = [
    ("Build", "build"),
    ("bUILD", "Build"),
    ("ru\u{17f}t", "rust"),
    ("chec\u{212a}", "check"),
    ("gla\u{df}", "glass"),
    ("GLA\u{1e9e}", "glass"),
    ("o\u{fb00}", "off"),
    ("\u{fb01}le", "file"),
    ("\u{fb02}ow", "FLOW"),
    ("o\u{fb03}ce", "office"),
    ("wa\u{fb04}e", "waffle"),
    ("te\u{fb05}", "test"),
    ("te\u{fb06}", "test"),
    ("\u{fb06}a\u{fb00}-\u{17f}\u{212a}Y", "staff-sky"),
];

/// Where tests live, as lines of `rules.conf`.
pub const TESTS: &str = "tests **/tests/**\ntests **/tests.rs\n";

/// A temporary folder with a folder `repo` in it, which is what `rules` runs on. Paths are
/// relative to `repo`, so `../outside/x` is next to it. It's removed at the end.
pub struct Repo {
    root: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Repo {
    /// An empty folder, without git. The spaces in its name are there on purpose.
    pub fn new() -> Repo {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        prepare();
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let root = temp.join(format!("rules test {} {number}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        Repo { root }
    }

    /// A git repository with these files, not committed yet.
    pub fn git_with(files: &[(&str, &str)]) -> Repo {
        let repo = Repo::new();
        repo.git(&["init", "-q", "-b", "main"]);
        for (path, text) in files {
            repo.write(path, text);
        }
        repo
    }

    /// A git repository for `rules tests`: a crate at the top with these files, and what cargo
    /// printed about these programs. See `output` for how to write them.
    pub fn ran(files: &[(&str, &str)], programs: &[(&str, &[&str])]) -> Repo {
        let repo = Repo::git_with(&[("rules.conf", TESTS), ("Cargo.toml", &manifest("small"))]);
        for (path, text) in files {
            repo.write(path, text);
        }
        repo.write("ran.txt", &output(programs));
        repo
    }

    /// A git repository with a cargo workspace of everything in `crates/` and with these lines as
    /// `rules.conf`. Nothing is committed yet.
    pub fn workspace(conf: &str) -> Repo {
        let repo = Repo::git_with(&[]);
        repo.write(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
        );
        repo.write("rules.conf", conf);
        repo
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join("repo")
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.dir().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap_or_else(|e| panic!("can't write {}: {e}", path.display()));
    }

    pub fn write_bytes(&self, path: &str, bytes: &[u8]) {
        self.write(path, "");
        fs::write(self.dir().join(path), bytes).unwrap();
    }

    /// Makes a link at `path` that leads to `target`, seen from the folder of `path`.
    pub fn link(&self, target: &str, path: &str) {
        let path = self.dir().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&path);
        std::os::unix::fs::symlink(target, path).unwrap();
    }

    /// Does something while nobody may read `path`, and then puts its mode back. The checks come
    /// afterwards, so the folder can be removed even if they fail.
    pub fn while_unreadable<T>(&self, path: &str, then: impl FnOnce() -> T) -> T {
        self.while_mode(path, 0o000, then)
    }

    /// The same with this mode, which has to be one that lets nobody read.
    pub fn while_mode<T>(&self, path: &str, mode: u32, then: impl FnOnce() -> T) -> T {
        let path = self.dir().join(path);
        let before = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        let refused = fs::File::open(&path).is_err();
        let result = then();
        fs::set_permissions(&path, before).unwrap();
        assert!(
            refused,
            "this user can read everything, so the test shows nothing"
        );
        result
    }

    /// Adds the lines that make the file at `path` a part of the crate whose first file is `first`:
    /// `mod a;` in each file on the way, and `#[cfg(test)]` above `mod tests;`. For
    /// `src/a/tests.rs` that's a line in `src/lib.rs` and two in `src/a.rs`.
    pub fn lead_to(&self, first: &str, path: &str) {
        let (folder, _) = first.rsplit_once('/').unwrap();
        let module = path.strip_suffix("/mod.rs").or(path.strip_suffix(".rs"));
        let inside = module.unwrap().strip_prefix(&format!("{folder}/")).unwrap();
        let (mut parent, mut folder) = (first.to_string(), folder.to_string());
        for name in inside.split('/') {
            let line = match name {
                "tests" => "#[cfg(test)]\nmod tests;\n",
                "type" => "mod r#type;\n",
                _ => &format!("mod {name};\n"),
            };
            let text = fs::read_to_string(self.dir().join(&parent)).unwrap_or_default();
            if !text.contains(line) {
                self.write(&parent, &format!("{text}{line}"));
            }
            folder = format!("{folder}/{name}");
            parent = format!("{folder}.rs");
            if self.dir().join(&folder).join("mod.rs").exists() {
                parent = format!("{folder}/mod.rs");
            }
        }
    }

    /// Adds an entry to git's index without a file in the folder. The name can be any bytes, even
    /// where the disk refuses them.
    pub fn index_entry(&self, mode: &str, id: &str, name: &[u8]) {
        let mut child = Command::new("git")
            .args(["update-index", "-z", "--index-info"])
            .current_dir(self.dir())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let entry = [format!("{mode} {id}\t").as_bytes(), name, b"\0"].concat();
        child.stdin.take().unwrap().write_all(&entry).unwrap();
        assert!(child.wait().unwrap().success(), "git refused the entry");
    }

    /// Commits what's in git's index, whatever is in the folder.
    pub fn commit_index(&self) -> String {
        self.git(&["commit", "-q", "--allow-empty", "-m", "a commit"]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn remove(&self, path: &str) {
        let path = self.dir().join(path);
        fs::remove_file(&path).unwrap_or_else(|e| panic!("can't remove {}: {e}", path.display()));
    }

    pub fn rename(&self, from: &str, to: &str) {
        let to = self.dir().join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.dir().join(from), to).unwrap();
    }

    /// Adds a crate to the workspace, with `toml` after its `[package]` part.
    pub fn member(&self, name: &str, toml: &str) {
        self.package(&format!("crates/{name}"), name, "0.1.0", "", toml);
    }

    /// Adds a crate that cargo takes for one from crates.io. `licence` is a line such as
    /// `license = "MIT"`, and `toml` goes after the `[package]` part. Nothing is downloaded,
    /// because a setting next to `repo` tells cargo to look in a folder there.
    pub fn published(&self, name: &str, version: &str, licence: &str, toml: &str) {
        let folder = format!("../registry/{name}-{version}");
        self.package(&folder, name, version, licence, toml);
        self.write(&format!("{folder}/.cargo-checksum.json"), "{\"files\":{}}");
        self.write(
            "../.cargo/config.toml",
            "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"registry\"\n",
        );
    }

    /// Adds a crate in a folder next to the workspace, so it's an outside one too, but from
    /// nowhere that anybody else could see.
    pub fn outside(&self, name: &str, licence: &str, toml: &str) {
        self.package(&format!("../outside/{name}"), name, "0.1.0", licence, toml);
    }

    pub fn package(&self, folder: &str, name: &str, version: &str, more: &str, toml: &str) {
        self.write(
            &format!("{folder}/Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n{more}\n\n{toml}\n"
            ),
        );
        self.write(&format!("{folder}/src/lib.rs"), "");
    }

    /// Writes `Cargo.lock`, as any real workspace has.
    pub fn lock(&self) {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        succeed(
            Command::new(cargo)
                .args(["generate-lockfile", "--offline", "--quiet"])
                .current_dir(self.dir()),
        );
    }

    /// Really runs the tests of this workspace and keeps everything cargo prints in `ran.txt`.
    /// Gives cargo's code.
    pub fn really_run(&self, more: &[&str]) -> i32 {
        let out = fs::File::create(self.dir().join("ran.txt")).unwrap();
        let mut command = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        // Coverage tools set the first four for these tests, and they would apply to the small
        // crates too. The others change what's printed.
        for name in [
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_TERM_COLOR",
            "CARGO_TERM_VERBOSE",
            "CARGO_TERM_QUIET",
        ] {
            command.env_remove(name);
        }
        let status = command
            .args(["test", "--workspace", "--offline", "--locked", "-j", "2"])
            .args(more)
            // With one thread, a test's own output stands in the middle of its line.
            .env("RUST_TEST_THREADS", "2")
            .env("CARGO_TARGET_DIR", self.dir().join("../target"))
            .current_dir(self.dir())
            .stdin(Stdio::null())
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .status()
            .unwrap();
        println!(
            "{}",
            fs::read_to_string(self.dir().join("ran.txt")).unwrap()
        );
        status.code().expect("cargo ends by itself")
    }

    /// What the real cargo says about the workspace.
    pub fn metadata(&self) -> String {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let options = [
            "--format-version=1",
            "--all-features",
            "--locked",
            "--offline",
        ];
        succeed(
            Command::new(cargo)
                .arg("metadata")
                .args(options)
                .current_dir(self.dir()),
        )
    }

    /// Puts a program into `../bin`, as a script for the shell.
    pub fn false_program(&self, name: &str, script: &str) {
        let path = format!("../bin/{name}");
        self.write(&path, &format!("#!/bin/sh\n{script}\n"));
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(self.dir().join(path), mode).unwrap();
    }

    /// Puts a program called cargo in `../bin` that prints this and ends with this code. Beside it
    /// there's a git that does what the real one does.
    pub fn false_cargo(&self, prints: &str, code: i32) {
        if !self.dir().join("../bin/git").exists() {
            let real = succeed(Command::new("/bin/sh").args(["-c", "command -v git"]));
            self.false_program("git", &format!("exec '{real}' \"$@\""));
        }
        self.write("../bin/answer.txt", prints);
        let answer = self.dir().join("../bin/answer.txt");
        let script = format!("/bin/cat '{}'\nexit {code}", answer.display());
        self.false_program("cargo", &script);
    }

    /// Runs the real `rules` with only the folder `../bin` to find other programs in.
    pub fn with_false_programs(&self, args: &[&str]) -> Ran {
        let output = Command::new(env!("CARGO_BIN_EXE_rules"))
            .args(args)
            .env("PATH", self.dir().join("../bin"))
            .current_dir(self.dir())
            .output()
            .unwrap();
        Ran {
            command: args.join(" "),
            rule: args[0].to_string(),
            code: output.status.code().unwrap_or(-1),
            text: String::from_utf8(output.stdout).unwrap(),
        }
    }

    pub fn git(&self, args: &[&str]) -> String {
        succeed(Command::new("git").args(args).current_dir(self.dir()))
    }

    /// Commits everything in the folder and gives the commit.
    pub fn commit(&self) -> String {
        self.commit_as("a commit")
    }

    /// The same with this message, and git changes nothing in it.
    pub fn commit_as(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        let exact = ["--allow-empty", "--cleanup=verbatim", "-m", message];
        self.git(&[&["commit", "-q"][..], &exact].concat());
        self.git(&["rev-parse", "HEAD"])
    }

    /// Runs `rules` with these words.
    pub fn run(&self, args: &[&str]) -> Ran {
        run_in(&self.dir(), args)
    }

    /// Runs `rules tests` on `ran.txt`.
    pub fn tests(&self, more: &[&str]) -> Ran {
        self.run(&[&["tests", "--ran", "ran.txt"][..], more].concat())
    }

    /// Runs `rules change` with level A, so the level is never what's wrong.
    pub fn change(&self, base: &str) -> Ran {
        self.run(&["change", "--base", base, "--level", "A"])
    }
}

pub fn run_in(dir: &Path, args: &[&str]) -> Ran {
    prepare();
    let words: Vec<String> = args.iter().map(ToString::to_string).collect();
    let mut out = Vec::new();
    let code = rules::run(&words, dir, &mut out);
    Ran {
        command: args.join(" "),
        rule: args.first().unwrap_or(&"").to_string(),
        code,
        text: String::from_utf8(out).expect("the output is text"),
    }
}

fn succeed(command: &mut Command) -> String {
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("{command:?} doesn't start: {e}"));
    assert!(
        output.status.success(),
        "{command:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// How every line about a commit begins.
const COMMIT: &str = "change: commit ";

/// The id of the commit and the rest, if the line only tells you about one: `change: commit <id>:
/// <subject>` for one with tests, `change: commit <id> approves <path>`, and `change: commit <id>
/// touches only outside folder <name>`. Any other line about a commit says that a rule is broken.
fn told(line: &str) -> Option<(&str, &str)> {
    let about = line.strip_prefix(COMMIT)?;
    let (id, rest) = about.split_at(about.find([':', ' '])?);
    [": ", " approves ", " touches only outside folder "]
        .iter()
        .any(|start| rest.starts_with(start))
        .then_some((id, rest))
}

/// What one run of `rules` gave.
pub struct Ran {
    pub command: String,
    pub rule: String,
    pub code: i32,
    pub text: String,
}

impl Ran {
    /// Everything but the lines that only tell you about a commit.
    pub fn lines(&self) -> Vec<&str> {
        let lines = self.text.lines();
        lines.filter(|line| told(line).is_none()).collect()
    }

    /// It tells you about these commits and nothing more: the commit, and what comes after its id.
    /// The id can be shortened, and the order is free.
    #[track_caller]
    pub fn tells(&self, expected: &[(&str, &str)]) {
        let mut told: Vec<_> = self.text.lines().filter_map(told).collect();
        for (commit, what) in expected {
            let is_it =
                |(id, rest): &(&str, &str)| id.len() >= 7 && commit.starts_with(id) && rest == what;
            let Some(at) = told.iter().position(is_it) else {
                self.fail(&format!("no line `{COMMIT}{}{what}`", &commit[..12]));
            };
            told.remove(at);
        }
        if !told.is_empty() {
            self.fail(&format!("it shouldn't tell about {told:?}"));
        }
    }

    /// Fails the test and shows what was printed.
    #[track_caller]
    pub fn fail(&self, why: &str) -> ! {
        panic!(
            "{why}\n  command: rules {}\n  code: {}\n  printed:\n{}",
            self.command,
            self.code,
            self.text
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        );
    }

    /// Everything holds: code 0, and `<rule>: ok` is the last line and the only one of its kind.
    #[track_caller]
    pub fn ok(&self) {
        if self.code != 0 {
            self.fail("everything holds here, so the code should be 0");
        }
        let ok = format!("{}: ok", self.rule);
        if self.lines() != [ok.as_str()] || self.text.lines().last() != Some(&ok) {
            self.fail(&format!("it should print only `{ok}`"));
        }
    }

    /// Rules are broken: code 1, sorted lines that start with `<rule>: `, each of `names` is in
    /// a line, and there's no line about anything else.
    #[track_caller]
    pub fn broken(&self, names: &[&str]) {
        if self.code != 1 {
            self.fail(&format!("{names:?} should be reported, with code 1"));
        }
        let lines = self.lines();
        for line in &lines {
            if !line.starts_with(&format!("{}: ", self.rule)) {
                self.fail(&format!("`{line}` should start with `{}: `", self.rule));
            }
            if !names.iter().any(|name| mentions(line, name)) {
                self.fail(&format!("`{line}` is about none of {names:?}"));
            }
        }
        for name in names {
            if !lines.iter().any(|line| mentions(line, name)) {
                self.fail(&format!("no line names `{name}`"));
            }
        }
        if !lines.is_sorted() {
            self.fail("the lines should be sorted");
        }
    }

    /// It was called wrongly or couldn't read something: code 2, and it says something.
    #[track_caller]
    pub fn wrong(&self) {
        if self.code != 2 {
            self.fail("this should give code 2");
        }
        if self.text.trim().is_empty() {
            self.fail("it should say what's wrong");
        }
        if self.lines().iter().any(|line| line.ends_with(": ok")) {
            self.fail("it shouldn't say that a rule is ok");
        }
    }

    /// The same, and it says `in commit <id>` about this commit, or about none if the mistake is
    /// in the folder. The id can be shortened.
    #[track_caller]
    pub fn wrong_in(&self, commit: Option<&str>) {
        self.wrong();
        let ids: Vec<&str> = self
            .text
            .split("in commit ")
            .skip(1)
            .map(|rest| rest.split(|c: char| !c.is_ascii_hexdigit()).next().unwrap())
            .collect();
        let right = match commit {
            Some(commit) => {
                !ids.is_empty() && ids.iter().all(|id| id.len() >= 7 && commit.starts_with(id))
            }
            None => ids.is_empty(),
        };
        if !right {
            self.fail(&format!(
                "the mistake is in {commit:?}, and it names {ids:?}"
            ));
        }
    }
}

/// Whether `line` holds `name` as a whole name: not `src/a.rs` inside `x/src/a.rs`, not `1.1`
/// inside `1.10`, and not a file inside the name of a test in it, `src/a.rs::adds`.
pub fn mentions(line: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || "_-/".contains(c);
    line.match_indices(name).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = &line[at + name.len()..];
        let mut next = after.chars();
        let (first, second) = (next.next(), next.next());
        let starts = !before.is_some_and(|c| part(c) || c == '.');
        let ends = match first {
            Some('.') => !second.is_some_and(part),
            Some(':') => second != Some(':'),
            Some(c) => !part(c),
            None => true,
        };
        starts && ends
    })
}

/// The manifest of a crate that uses nothing.
pub fn manifest(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
}

/// What `cargo test --workspace` prints if these programs ran. Each one is named as cargo does,
/// `unittests src/lib.rs`, `tests/x.rs` or `Doc-tests small`. Its results are written as cargo
/// writes them, `slow ... ignored, takes long`, or only as a name if the test passed.
pub fn output(programs: &[(&str, &[&str])]) -> String {
    let mut text = String::from(
        "   Compiling small v0.1.0 (/work/small)\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.38s\n",
    );
    for (name, results) in programs {
        text += &if name.starts_with("Doc-tests") {
            format!("   {name}\n")
        } else {
            format!("     Running {name} (target/debug/deps/small-0123456789abcdef)\n")
        };
        text += &program(results);
    }
    text
}

/// What one program prints, from its number of tests to its result.
pub fn program(results: &[&str]) -> String {
    let s = if results.len() == 1 { "" } else { "s" };
    let mut text = format!("\nrunning {} test{s}\n", results.len());
    let (mut failed, mut ignored) = (0, 0);
    for result in results {
        failed += usize::from(result.ends_with(" ... FAILED"));
        ignored += usize::from(result.contains(" ... ignored"));
        let end = if result.contains(" ... ") {
            ""
        } else {
            " ... ok"
        };
        text += &format!("test {result}{end}\n");
    }
    let passed = results.len() - failed - ignored;
    let word = if failed == 0 { "ok" } else { "FAILED" };
    text + &format!(
        "\ntest result: {word}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n"
    )
}
