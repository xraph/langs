//! `rules.conf`, and what a pattern matches.

use crate::{git::Change, licence, read};
use std::{collections::BTreeSet, path::Path};

pub const FILE: &str = "rules.conf";

/// What's wrong with a link or a plain file in the place of one of the `Folders`.
pub const NO_FOLDER: &str = "has to be a real folder, because rules.conf says so";

/// Folders whose content isn't ours to read: those of other projects, and those of crates that
/// somebody else wrote.
#[derive(Default)]
pub struct Folders(pub BTreeSet<String>);

impl Folders {
    /// The one that this path is in, or that it names.
    pub fn of(&self, path: &str) -> Option<&str> {
        let mut folders = self.0.iter().map(String::as_str);
        folders.find(|folder| Path::new(path).starts_with(folder))
    }

    /// Those that are in these changes.
    pub fn folders(&self, changes: &[Change]) -> BTreeSet<&str> {
        changes.iter().filter_map(|one| self.of(&one.0)).collect()
    }
}

/// The lines of `rules.conf`.
#[derive(Default)]
pub struct Conf {
    /// A layer and a crate in it.
    pub layers: Vec<(u32, String)>,
    pub licences: Vec<String>,
    /// A crate, the licence it was approved with, and its folder if it isn't from crates.io.
    pub dependencies: Vec<(String, String, Option<String>)>,
    /// The `outside` lines.
    pub outside: Folders,
    /// These and the folders of the `path_dependency` lines. One that begins with `../` is never
    /// found in the repository.
    pub closed: Folders,
    /// `critical`, `protected` or `tests`, and a pattern.
    patterns: BTreeSet<(String, String)>,
    /// `elsewhere` or `ignored`, and a test such as `tests/x.rs::adds`. A name has no `r#` here,
    /// because `#` begins a comment.
    pub tests: Vec<(String, String)>,
}

impl Conf {
    pub fn read(dir: &Path) -> Result<Conf, String> {
        Conf::parse(&read(dir, FILE)?)
    }

    /// The lines of one version of the file. Nobody checks here what changes in an `outside`
    /// folder, so it can't hold anything that a line guards, and no crate that we use. `Crates`
    /// is the folder `crates` too. Lines of two versions may contradict each other.
    pub fn parse(text: &str) -> Result<Conf, String> {
        let mut conf = Conf::default();
        conf.add(text)?;
        let mut patterns = conf.patterns.iter().map(|(_, pattern)| pattern);
        let is_outside = |pattern: &&String| {
            let mut folders = conf.outside.0.iter();
            folders.any(|one| Path::new(&any_case(pattern)).starts_with(any_case(one)))
        };
        if let Some(pattern) = patterns.find(is_outside) {
            let why = "guards files or has a crate in an `outside` folder";
            return Err(format!("{FILE} {why}: {pattern}"));
        }
        Ok(conf)
    }

    /// Adds the lines of `text` to what's there.
    pub fn add(&mut self, text: &str) -> Result<(), String> {
        for (at, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default();
            let words: Vec<&str> = line.split_whitespace().collect();
            if !words.is_empty() && !self.add_line(&words) {
                let line = words.join(" ");
                return Err(format!("{FILE} line {} makes no sense: {line}", at + 1));
            }
        }
        Ok(())
    }

    /// Gives false if the line is unknown or incomplete.
    fn add_line(&mut self, words: &[&str]) -> bool {
        match *words {
            ["layer", number, ref crates @ ..] => {
                let number = number.parse().unwrap_or(0);
                self.layers
                    .extend(crates.iter().map(|name| (number, name.to_string())));
                number > 0 && words.len() > 2
            }
            ["licence", ref words @ ..] => {
                let name = licence::only_name(&words.join(" "));
                self.licences.extend(name.clone());
                name.is_some()
            }
            ["dependency", name, ref words @ ..] => {
                let licence = words.join(" ");
                self.dependencies.push((name.into(), licence, None));
                !words.is_empty()
            }
            ["path_dependency", name, folder, ref words @ ..] => {
                let approved = (name.into(), words.join(" "), Some(folder.into()));
                self.dependencies.push(approved);
                self.closed.0.insert(folder.into());
                // What's in there decides what our own code does.
                self.patterns
                    .insert(("critical".into(), format!("{folder}/**")));
                // It can be next to the repository, so it may begin with `../`.
                let rest = folder.trim_start_matches("../");
                can_match(rest) && !rest.contains('*') && !words.is_empty()
            }
            ["outside", folder] => {
                self.outside.0.insert(folder.into());
                self.closed.0.insert(folder.into());
                can_match(folder) && !folder.contains(['/', '*'])
            }
            [kind @ ("critical" | "protected" | "tests"), pattern] => {
                self.patterns.insert((kind.into(), pattern.into()));
                can_match(pattern)
            }
            [kind @ ("elsewhere" | "ignored"), test] => {
                self.tests.push((kind.into(), test.into()));
                true
            }
            _ => false,
        }
    }

    /// Whether one of the lines of this kind matches the path.
    pub fn has(&self, kind: &str, path: &str) -> bool {
        let mut patterns = self.patterns.iter().filter(|(of, _)| of == kind);
        patterns.any(|(_, pattern)| matches(pattern, path))
    }

    /// The same, but it doesn't matter how the letters are written. A Mac opens `Build.rs` when
    /// cargo asks for `build.rs`, so nobody may change that one unnoticed either.
    pub fn guards(&self, kind: &str, path: &str) -> bool {
        let mut patterns = self.patterns.iter().filter(|(of, _)| of == kind);
        patterns.any(|(_, pattern)| matches(&any_case(pattern), &any_case(path)))
    }
}

/// The same text for all names that a Mac takes for one. Some letters, such as `ß` and `ﬁ`, only
/// become the same as others when they're turned into capitals.
pub fn any_case(name: &str) -> String {
    name.to_lowercase().to_uppercase()
}

/// `src/`, `./src` and `/src` never match a path, and `src/**.rs` isn't what it looks like. They
/// would leave files unwatched without a sound, so they're wrong.
fn can_match(pattern: &str) -> bool {
    let is_bad = |part: &str| part.contains("**") || ["", ".", ".."].contains(&part);
    pattern.split('/').all(|part| part == "**" || !is_bad(part))
}

fn matches(pattern: &str, path: &str) -> bool {
    let [pattern, path] = [pattern, path].map(|path| Vec::from_iter(path.split('/')));
    fits(&pattern, &path, &"**", &|part, name| {
        fits(part.as_bytes(), name.as_bytes(), &b'*', &|a, b| a == b)
    })
}

/// Compares a pattern with a path folder by folder, or a part of it with a name byte by byte.
/// `any` stands for any number of pieces, and `one` compares two pieces.
fn fits<T: PartialEq>(pattern: &[T], text: &[T], any: &T, one: &dyn Fn(&T, &T) -> bool) -> bool {
    match (pattern, text) {
        ([], _) => text.is_empty(),
        ([first, rest @ ..], _) if first == any => {
            (0..=text.len()).any(|skip| fits(rest, &text[skip..], any, one))
        }
        ([first, rest @ ..], [next, more @ ..]) => one(first, next) && fits(rest, more, any, one),
        _ => false,
    }
}
