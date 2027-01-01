//! Checks the rules of a repository, so a machine refuses what a person or a tool forgot.
//!
//! The settings are in `rules.conf`, in the folder the rules are run on.

mod cases;
mod change;
mod conf;
mod dependencies;
mod disk;
mod git;
mod layers;
mod licence;
mod metadata;
mod options;
mod promises;
mod ran;
mod source;
mod tables;
mod tested;

use std::process::{Command, Stdio};
use std::{collections::BTreeSet, ffi::OsString, fmt::Display, io::Write, path::Path};

/// What a command found. A command that couldn't do its work gives an `Err` instead.
#[derive(Default)]
struct Report {
    /// One line for each broken rule, sorted.
    broken: BTreeSet<String>,
    /// What you should know anyway, in the order it's printed. It comes first.
    notes: Vec<String>,
}

impl Report {
    fn broken(&mut self, line: String) {
        self.broken.insert(line);
    }
}

/// Runs one command on the repository in `dir` and prints what it finds to `out`.
///
/// `args` are the words after the program's name. Gives 0 if everything holds, 1 if a rule is
/// broken, and 2 if it was called wrongly or couldn't read something.
pub fn run(args: &[String], dir: &Path, out: &mut dyn Write) -> i32 {
    let rule = args.first().map_or("", String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    let mut report = Report::default();
    let done = match rule {
        "layers" => layers::check(rest, dir, &mut report),
        "dependencies" => dependencies::check(rest, dir, &mut report),
        "change" => change::check(rest, dir, &mut report),
        "tests" => tested::check(rest, dir, &mut report),
        "cases" => cases::check(rest, dir, &mut report),
        "promises" => promises::check(rest, dir, &mut report),
        _ => Err(format!(
            "`{rule}` isn't layers, dependencies, change, tests, cases or promises"
        )),
    };
    let (code, start, lines) = if let Err(why) = done {
        (2, "rules", vec![why])
    } else {
        let holds = report.broken.is_empty();
        let ok = holds.then(|| "ok".to_string());
        let lines = report.notes.into_iter().chain(report.broken).chain(ok);
        (i32::from(!holds), rule, lines.collect())
    };
    let text: String = lines.iter().map(|line| one_line(start, line)).collect();
    // If nobody can see the answer, it isn't a yes.
    let written = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    written.map_or(2, |()| code)
}

/// A file name can hold a line break, and it mustn't look like a line of its own.
fn one_line(start: &str, text: &str) -> String {
    let mut line = text.to_string();
    for c in text.chars().filter(|c| c.is_control()) {
        line = line.replace(c, &c.escape_default().to_string());
    }
    format!("{start}: {line}\n")
}

/// Whether it's Rust code by its name. Some systems take `a.RS` for `a.rs`, so case doesn't count.
fn is_rust(path: &str) -> bool {
    conf::any_case(path).strip_suffix(".RS").is_some()
}

/// The text of a file, without the mark some editors put at the start.
fn read(dir: &Path, path: &str) -> Result<String, String> {
    let bytes = std::fs::read(dir.join(path));
    let bytes = bytes.map_err(|why| format!("can't read {path}: {why}"))?;
    text(&bytes, path).map(str::to_string)
}

fn text<'a>(bytes: &'a [u8], name: &str) -> Result<&'a str, String> {
    let text = str::from_utf8(bytes).map_err(|_| format!("{name} isn't UTF-8 text"))?;
    Ok(text.trim_start_matches('\u{feff}'))
}

/// What a program prints when it gets `input`. It's an error if the program says so, and for git
/// a warning is one too. Git ends with 0 when it can't open a folder and leaves out what's in it,
/// or when a name means two commits. Cargo stops in such a case, and its warnings are only advice.
fn output(dir: &Path, program: &str, args: &[&str], input: String) -> Result<Vec<u8>, String> {
    let failed = |why: &dyn Display| format!("`{program} {}` failed: {why}", args.join(" "));
    // With these, git could look at another repository, index or file than the ones here.
    let is_for_git = |name: &OsString| name.as_encoded_bytes().starts_with(b"GIT_");
    let child = Command::new(program)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| !is_for_git(name)))
        // Without this, git could fetch a missing file from the network.
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    // It writes while it reads, so both have to happen at once. A program that stops reading
    // early gives an error or too little, and both are noticed.
    let output = child.and_then(|mut child| {
        let stdin = child.stdin.take();
        std::thread::spawn(move || stdin.map(|mut stdin| stdin.write_all(input.as_bytes())));
        child.wait_with_output()
    });
    let output = output.map_err(|why| failed(&why))?;
    if output.status.success() && (program != "git" || output.stderr.is_empty()) {
        return Ok(output.stdout);
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let errors = Vec::from_iter(errors.lines().map(str::trim)).join(" ");
    Err(failed(&errors))
}
