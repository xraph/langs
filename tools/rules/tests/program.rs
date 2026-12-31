//! The program `rules` itself: it hands over its words and the folder it's in, and ends with the
//! code it gets back.

mod common;

use common::{Repo, manifest, output};
use std::ffi::OsStr;
use std::io::{Error, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Output};

/// Runs the real program in `repo` and checks that it does what the library does.
#[track_caller]
fn program(repo: &Repo, args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rules"))
        .args(args)
        .current_dir(repo.dir())
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "rules {args:?} printed:\n{text}\nand as errors:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let library = repo.run(args);
    assert_eq!(
        (library.code, &library.text),
        (code, &text),
        "the library says something else"
    );
    text
}

fn workspace(layers: &str) -> Repo {
    let repo = Repo::workspace(layers);
    repo.member("low", "[dependencies]\nhigh = { path = \"../high\" }");
    repo.member("high", "");
    repo.lock();
    repo
}

#[test]
fn it_ends_with_0_if_everything_holds() {
    let repo = workspace("layer 1 low high\n");
    assert_eq!(program(&repo, &["layers"], 0), "layers: ok\n");
    assert_eq!(program(&repo, &["dependencies"], 0), "dependencies: ok\n");
}

#[test]
fn it_ends_with_1_if_a_rule_is_broken() {
    let repo = workspace("layer 1 low\nlayer 2 high\n");
    assert_eq!(
        program(&repo, &["layers"], 1),
        "layers: low (1) uses high (2)\n"
    );
}

#[test]
fn it_ends_with_2_if_it_is_called_wrongly_or_can_not_read_something() {
    let repo = workspace("layer 1 low high\n");
    program(&repo, &[], 2);
    program(&repo, &["nonsense"], 2);
    program(&repo, &["change", "--base", "HEAD"], 2);
    repo.remove("rules.conf");
    program(&repo, &["layers"], 2);
}

#[test]
fn a_word_that_is_not_text_is_an_error() {
    let repo = workspace("layer 1 low high\n");
    for words in [
        &[&b"\xff"[..]][..],
        &[b"layers", b"\xff"],
        &[b"\xff", b"layers"],
    ] {
        let words: Vec<&OsStr> = words.iter().map(|word| OsStr::from_bytes(word)).collect();
        let output = Command::new(env!("CARGO_BIN_EXE_rules"))
            .args(&words)
            .current_dir(repo.dir())
            .output()
            .unwrap();
        refused(&output, &format!("{words:?}"));
    }
}

/// Code 2, something on the normal output, and nothing that looks like a yes.
#[track_caller]
fn refused(output: &Output, what: &str) {
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    let fine = output.status.code() == Some(2) && !text.trim().is_empty() && !text.contains(": ok");
    assert!(
        fine,
        "{what}: {}, printed:\n{text}\nand as errors:\n{errors}",
        output.status
    );
}

/// Runs the real program with only the folder `../bin` to find other programs in.
fn with_bin(repo: &Repo, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rules"))
        .args(args)
        .env("PATH", repo.dir().join("../bin"))
        .current_dir(repo.dir())
        .output()
        .unwrap()
}

#[test]
fn without_cargo_or_git_it_is_an_error() {
    let repo = workspace("layer 1 low high\n");
    repo.git(&["init", "-q", "-b", "main"]);
    let commit = repo.commit();
    repo.write("ran.txt", &output(&[("tests/a.rs", &["adds"])]));
    repo.write("../bin/readme.txt", "no programs here\n");
    for args in [
        &["layers"][..],
        &["dependencies"],
        &["change", "--base", &commit],
        &["tests", "--ran", "ran.txt"],
    ] {
        refused(&with_bin(&repo, args), args[0]);
    }
}

#[test]
fn a_cargo_that_says_something_else_is_not_believed() {
    let repo = workspace("layer 1 low high\n");
    let real = repo.metadata();
    repo.false_cargo(&real, 0);
    assert_eq!(
        with_bin(&repo, &["layers"]).stdout,
        b"layers: ok\n",
        "with the real answer it holds"
    );

    for (prints, code) in [
        ("", 0),
        ("hello\n", 0),
        ("null", 0),
        ("[]", 0),
        ("{}", 0),
        ("\"low\"", 0),
        (
            "{\"packages\":[],\"workspace_members\":[],\"resolve\":null}",
            0,
        ),
        (
            "{\"packages\":[{\"name\":\"low\",\"id\":\"a\"}],\"workspace_members\":[\"a\"],\"resolve\":null}",
            0,
        ),
        (
            "{\"packages\":7,\"workspace_members\":[7],\"resolve\":{\"nodes\":[{}]}}",
            0,
        ),
        (&real, 1),
    ] {
        println!("prints with code {code}: {prints}");
        repo.false_cargo(prints, code);
        for command in ["layers", "dependencies"] {
            refused(&with_bin(&repo, &[command]), command);
        }
    }
}

/// It names three crates in each place, and still one of them is missing.
#[test]
fn an_answer_of_cargo_whose_crates_do_not_fit_together_is_not_believed() {
    let repo = workspace("layer 1 low high other\n");
    repo.member("other", "");
    repo.lock();
    let real = repo.metadata();
    repo.false_cargo(&real, 0);
    for command in ["layers", "dependencies"] {
        assert_eq!(with_bin(&repo, &[command]).status.code(), Some(0));
    }
    // The id of the crate `other` in the three lists, each with what stands around it.
    let start = real.find("{\"name\":\"other\",\"version\"").unwrap();
    let (_, rest) = real[start..].split_once("\"id\":\"").unwrap();
    let (id, _) = rest.split_once('"').unwrap();
    let low = id.replace("other", "low");
    assert!(real.contains(&low), "{low} isn't in {real}");
    let in_list = |name: &str| {
        let list = real.find(&format!("\"{name}\":[")).unwrap();
        let start = if name == "workspace_members" {
            format!("\"{id}\"")
        } else {
            format!("\"id\":\"{id}\"")
        };
        list + real[list..].find(&start).unwrap() + start.len() - 1 - id.len()
    };
    // Nobody has the first one, and with the second one two have the same.
    let unknown = format!("{id}9");
    for (list, new) in [
        ("packages", &unknown),
        ("workspace_members", &unknown),
        ("nodes", &unknown),
        ("packages", &low),
        ("nodes", &low),
    ] {
        println!("in {list}: {new}");
        let at = in_list(list);
        assert_eq!(&real[at..at + id.len()], id);
        let answer = format!("{}{new}{}", &real[..at], &real[at + id.len()..]);
        repo.false_cargo(&answer, 0);
        for command in ["layers", "dependencies"] {
            refused(&with_bin(&repo, &[command]), command);
        }
    }
}

/// `low` uses `high`, which it may not. An answer that stops early mustn't make that disappear.
#[test]
fn an_answer_of_cargo_that_stops_early_is_not_believed() {
    let repo = workspace("layer 1 low\nlayer 2 high\n");
    let real = repo.metadata();
    let real = real.trim();
    let from = real.find("\"resolve\"").unwrap();
    for end in (0..from)
        .step_by(from / 10)
        .chain((from..real.len()).step_by(17))
    {
        repo.false_cargo(&real[..end], 0);
        let output = with_bin(&repo, &["layers"]);
        let text = String::from_utf8_lossy(&output.stdout);
        assert_ne!(
            output.status.code(),
            Some(0),
            "printed {text}\nfor {}",
            &real[..end]
        );
    }
}

/// The same answer with something added or missing at the very end, or a list that never ends.
#[test]
fn an_answer_of_cargo_with_a_wrong_end_is_not_believed() {
    let repo = workspace("layer 1 low high\n");
    let real = repo.metadata();
    let real = real.trim();
    let list = |name: &str| {
        let start = real.find(&format!("\"{name}\":[")).unwrap();
        real[..start + name.len() + 4].to_string()
    };
    let mut answers = vec![real[..real.len() - 1].to_string()];
    answers.extend(["packages", "workspace_members", "nodes"].map(list));
    answers.push("[".into());
    // Inside a string, and there right after a `\` or in the middle of a sign written with one.
    let name = real.find("\"name\":\"low\"").unwrap() + "\"name\":\"lo".len();
    answers.extend(["", "\\", "\\u", "\\u00", "\\\\"].map(|end| format!("{}{end}", &real[..name])));
    answers.push(format!("{real}["));
    answers.extend(
        ["}", "]", "{}", "x", " x", "\nwarning: something", ","]
            .map(|more| format!("{real}{more}")),
    );
    answers.push(format!("{real}{real}"));
    answers.push(format!("warning: something\n{real}"));
    for answer in answers {
        repo.false_cargo(&answer, 0);
        refused(&with_bin(&repo, &["layers"]), &answer);
        refused(&with_bin(&repo, &["dependencies"]), &answer);
    }
    // Spaces and line breaks around it are nothing.
    repo.false_cargo(&format!("\n{real} \n\n"), 0);
    assert_eq!(with_bin(&repo, &["layers"]).stdout, b"layers: ok\n");
}

/// JSON writes some characters as a `\` and a letter. Taking the letter for the character would
/// make another name of it.
#[test]
fn special_characters_in_the_name_of_a_crate_are_read_properly() {
    let repo = workspace("layer 1 low high\n");
    let real = repo.metadata();
    let answer = |name: &str| real.replace("\"name\":\"low\"", &format!("\"name\":\"{name}\""));
    for same in ["low", r"\u006cow", r"lo\u0077"] {
        println!("name: {same}");
        repo.false_cargo(&answer(same), 0);
        assert_eq!(with_bin(&repo, &["layers"]).stdout, b"layers: ok\n");
    }
    for letter in ["b", "f", "n", "r", "t"] {
        println!("letter: {letter}");
        repo.write("rules.conf", &format!("layer 1 lo{letter} lo high\n"));
        repo.false_cargo(&answer(&format!("lo\\{letter}")), 0);
        let output = with_bin(&repo, &["layers"]);
        let text = String::from_utf8(output.stdout).unwrap();
        // The crate has no layer, and the two names in the settings aren't crates.
        assert_eq!(
            (output.status.code(), text.lines().count()),
            (Some(1), 3),
            "{text}"
        );
    }
}

/// Nothing may be downloaded or changed. The tests switch the network off for cargo in another
/// way too, so this looks at what cargo is asked.
#[test]
fn cargo_is_told_to_stay_offline_and_to_leave_the_lock_file_alone() {
    let repo = workspace("layer 1 low high\n");
    let real = repo.metadata();
    for command in ["layers", "dependencies"] {
        repo.false_cargo(&real, 0);
        let script = std::fs::read_to_string(repo.dir().join("../bin/cargo")).unwrap();
        let asked = repo.dir().join("../bin/asked.txt");
        let write = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >'{}'", asked.display());
        // Written into the same file, so it stays a program.
        repo.write("../bin/cargo", &script.replacen("#!/bin/sh", &write, 1));
        let output = with_bin(&repo, &[command]);
        assert_eq!(output.status.code(), Some(0), "{command} should hold");
        let asked = std::fs::read_to_string(asked).unwrap_or_default();
        for option in ["--offline", "--locked"] {
            assert!(
                asked.lines().any(|word| word == option),
                "{command} asks without {option}:\n{asked}"
            );
        }
    }
}

/// A git that fails once and does the rest. Each time something would be missing, and that mustn't
/// look like a file or a commit that isn't there.
#[test]
fn a_git_that_fails_once_is_an_error() {
    let repo = Repo::git_with(&[
        ("rules.conf", "tests tests/**\n"),
        ("tests/a.rs", "#[test]\nfn adds() {}\n"),
        ("Cargo.toml", &manifest("small")),
        ("ran.txt", &output(&[("tests/a.rs", &["adds"])])),
    ]);
    let commit = repo.commit();
    repo.write("tests/b.txt", "one\n");
    repo.commit_as("tests: more");
    let found = Command::new("/bin/sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let git = String::from_utf8(found.stdout).unwrap();
    let count = repo.dir().join("../count.txt");
    // It counts the calls. For the one with this number it does something else.
    let run = |number: usize, instead: &str, args: &[&str]| {
        let script = "read n <'COUNT'\nn=$((n + 1))\necho $n >'COUNT'\n[ $n -ne NUMBER ] || { INSTEAD; }\nexec 'GIT' \"$@\""
            .replace("INSTEAD", instead)
            .replace("NUMBER", &number.to_string())
            .replace("COUNT", count.to_str().unwrap())
            .replace("GIT", git.trim());
        std::fs::write(&count, "0\n").unwrap();
        repo.false_program("git", &script);
        let output = with_bin(&repo, args);
        let calls = std::fs::read_to_string(&count).unwrap();
        (output, calls.trim().parse::<usize>().unwrap())
    };
    let change = ["change", "--base", &commit, "--level", "A"];
    for args in [&change[..], &["tests", "--ran", "ran.txt"]] {
        let (output, calls) = run(0, ":", args);
        assert_eq!(output.status.code(), Some(0), "{} should hold", args[0]);
        assert!(calls > 0, "{} doesn't ask git", args[0]);
        for number in 1..=calls {
            // It says nothing, it gives the right answer and fails after that, or it's stopped.
            for instead in [
                "exit 128",
                "'GIT' \"$@\"; exit 128",
                "'GIT' \"$@\"; kill -9 $$",
            ] {
                println!("{}, call {number}: {instead}", args[0]);
                refused(&run(number, instead, args).0, args[0]);
            }
        }
    }
    // It says that all is well, and shows nothing.
    let silent = format!(
        "case \" $* \" in *' cat-file '*) exit 0 ;; esac\nexec '{}' \"$@\"",
        git.trim()
    );
    repo.false_program("git", &silent);
    refused(&with_bin(&repo, &change), "cat-file without an answer");
}

/// `layers` asks git which files there are, so without an answer it can't say that all is well.
#[test]
fn layers_needs_every_answer_of_git() {
    let repo = workspace("layer 1 low high\n");
    repo.commit();
    repo.false_cargo(&repo.metadata(), 0);
    let real = std::fs::read_to_string(repo.dir().join("../bin/git")).unwrap();
    let real = real.lines().last().unwrap();
    assert_eq!(with_bin(&repo, &["layers"]).stdout, b"layers: ok\n");
    let does_it = real.strip_prefix("exec ").unwrap();
    for instead in [
        "exit 0".to_string(),
        "exit 128".to_string(),
        format!("{does_it}; exit 128"),
        format!("{does_it}; kill -9 $$"),
    ] {
        println!("{instead}");
        repo.false_program("git", &instead);
        let output = with_bin(&repo, &["layers"]);
        if instead == "exit 0" {
            // As far as this one says, there are no files.
            assert_ne!(output.status.code(), Some(0));
        } else {
            refused(&output, "layers");
        }
    }
    repo.remove("../bin/git");
    refused(&with_bin(&repo, &["layers"]), "layers");
}

/// A place to print to that is full, at once or when it's emptied.
struct Full {
    writes: bool,
}

impl Write for Full {
    fn write(&mut self, bytes: &[u8]) -> Result<usize, Error> {
        if self.writes {
            Ok(bytes.len())
        } else {
            Err(Error::other("full"))
        }
    }

    fn flush(&mut self) -> Result<(), Error> {
        Err(Error::other("full"))
    }
}

/// Nobody can see the answer, so it isn't a yes.
#[test]
fn an_answer_that_can_not_be_printed_is_an_error() {
    let repo = workspace("layer 1 low high\n");
    for writes in [false, true] {
        let code = rules::run(&["layers".to_string()], &repo.dir(), &mut Full { writes });
        assert_eq!(code, 2, "it can write: {writes}");
    }
}
