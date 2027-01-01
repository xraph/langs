//! Finds the tests in the text of a `.rs` file, and what may not stand there, without compiling it.

use std::{collections::BTreeMap, iter::successors, ops::Range};

/// The Rust code of one file, cut into words and signs, without spaces and comments.
#[derive(Default)]
pub struct Source<'a> {
    text: &'a str,
    words: Vec<&'a str>,
    /// Where each word begins.
    starts: Vec<usize>,
    /// For a bracket, the other one of the pair. For anything else, the word itself.
    pairs: Vec<usize>,
    /// The opening bracket right around each word.
    inside: Vec<Option<usize>>,
    comments: Vec<Range<usize>>,
}

pub struct Test {
    /// With the modules around it in the file, and without `r#`: `small::adds`.
    pub name: String,
    pub ignored: bool,
    start: usize,
}

const MAYBE: &str = "`#[cfg_attr]` with `test` or `ignore` hides whether a test runs";

/// Anything else could hide code from the lints, from the coverage or from every build.
const HIDES: &str =
    "`cfg` may only ask for a system, or be `#[cfg(test)]` right above `mod tests;`";

const TAKES: &str = "`include_str!` and `include_bytes!` take one plain string, the name of a file \
    in this repository that isn't in a folder of another project, and no `include` changes its name";

/// What may stand in a `#[cfg(...)]`, next to the names of systems. An `all` could be nowhere.
const SYSTEMS: &str = "unix windows target_os target_family target_arch target_env not any ( ) , =";

const COVERS: &str = "// covers:";
const COVERS_PROMISE: &str = "// covers-promise:";

/// Words in attributes that make a test, switch it off or turn around what it has to show.
const FOR_TESTS: [&str; 4] = ["test", "bench", "ignore", "should_panic"];

/// `proptest`, and every macro that Rust 1.101 brings along by itself. One of your own with the
/// same name could let every test pass.
const MACROS: &str = "assert assert_eq assert_ne cfg cfg_select column compile_error concat dbg \
    debug_assert debug_assert_eq debug_assert_ne env eprint eprintln file format format_args \
    include include_bytes include_str is_x86_feature_detected line matches module_path \
    option_env panic print println proptest stringify thread_local todo try unimplemented \
    unreachable vec write writeln";

/// Attributes that a module on the way to a test may have. Any other could be a macro that puts
/// another module there, or it could switch the module off.
const HARMLESS: &str = "doc allow expect warn deny deprecated macro_use";

/// The only line outside of the files for tests that may name one.
const TESTS_MODULE: [&str; 10] = ["#", "[", "cfg", "(", "test", ")", "]", "mod", "tests", ";"];

impl<'a> Source<'a> {
    /// Gives an error if a bracket, a comment or a string isn't closed, because then nobody can
    /// say what's code and what's only text.
    pub fn read(path: &'a str, text: &'a str) -> Result<Source<'a>, String> {
        let open = format!("{path} isn't proper Rust, a bracket, a comment or a string is open");
        let empty = Source::default();
        let mut source = Source { text, ..empty };
        let mut around = Vec::new();
        let mut at = first_line(text);
        while let Some(first) = text[at..].chars().next() {
            let rest = &text[at..];
            let place = at..at + length(rest, first).ok_or(&open)?;
            at = place.end;
            if is_space(first) {
                continue;
            }
            if rest.starts_with("//") || rest.starts_with("/*") {
                source.comments.push(place);
                continue;
            }
            let here = source.words.len();
            let word = &text[place.clone()];
            source.pairs.push(here);
            if let Some(kind) = ")]}".find(word) {
                let begins = |open: &usize| "([{".find(source.words[*open]) == Some(kind);
                let pair = around.pop().filter(begins).ok_or(&open)?;
                (source.pairs[here], source.pairs[pair]) = (pair, here);
            }
            source.inside.push(around.last().copied());
            if "([{".contains(word) {
                around.push(here);
            }
            source.words.push(word);
            source.starts.push(place.start);
        }
        around.is_empty().then_some(source).ok_or(open)
    }

    /// A word, or nothing if there's no such one. What's before the first one wraps around, and
    /// there's nothing either.
    fn word(&self, at: usize) -> &'a str {
        self.words.get(at).copied().unwrap_or_default()
    }

    /// The same without `r#`, which changes nothing.
    fn name(&self, at: usize) -> &'a str {
        self.word(at).trim_start_matches("r#")
    }

    /// Every bracket around this token, the closest one first.
    fn around(&self, at: usize) -> impl Iterator<Item = usize> {
        let next = |at: &usize| self.inside[*at];
        successors(next(&at), next)
    }

    /// Whether a macro with this name is called here.
    fn calls(&self, at: usize, name: &str) -> bool {
        let bracket = ["(", "[", "{"].contains(&self.word(at + 2));
        self.name(at) == name && self.word(at + 1) == "!" && bracket
    }

    /// Every function with `#[test]` or `#[tokio::test]`, and every one right inside `proptest!`.
    /// One whose name a macro makes, or that stands inside `macro_rules!`, is left out, because
    /// nobody can know under which names it runs.
    pub fn tests(&self) -> Result<Vec<Test>, String> {
        let mut tests = Vec::new();
        let is_fn = |at: &usize| self.word(*at) == "fn" && self.word(at + 1).starts_with(is_word);
        for at in (0..self.words.len()).filter(is_fn) {
            let (start, attributes) = self.head(at);
            let block = self.inside[at].and_then(|open| open.checked_sub(2));
            let is_macro = |open: usize| self.word(open.wrapping_sub(3)) == "macro_rules";
            let is_property = block.is_some_and(|block| self.calls(block, "proptest"));
            let is_test = |open: &usize| ["test", "tokio::test"].contains(&&*self.path(*open));
            if !is_property && !attributes.iter().any(is_test) || self.around(at).any(is_macro) {
                continue;
            }
            let mut name = self.name(at + 1).to_string();
            let is_module = |open: &usize| self.word(open.wrapping_sub(2)) == "mod";
            for open in self.around(at).filter(is_module) {
                name = format!("{}::{name}", self.name(open - 1));
            }
            if !self.words[at..].contains(&"{") {
                return Err(format!("the test {name} at the end of a file has no body"));
            }
            tests.push(Test {
                name,
                ignored: attributes.iter().any(|open| self.says(*open, "ignore")),
                start: self.starts[start],
            });
        }
        Ok(tests)
    }

    /// Whether this file has a plain line for the module `name`, and is always there itself. Rust
    /// allows only one module of a name, so nothing else can take its place then.
    pub fn leads_to(&self, name: &str) -> bool {
        let is_line = |at: usize| match name {
            "tests" => self.words[at..].starts_with(&TESTS_MODULE),
            _ => [self.word(at), self.name(at + 1), self.word(at + 2)] == ["mod", name, ";"],
        };
        let is_harmless = |open: &usize| HARMLESS.split(' ').any(|word| word == self.path(*open));
        let is_cfg = |open: usize| self.path(open).starts_with("cfg");
        let is_off = |at| self.word(at + 1) == "!" && self.attribute(at).is_some_and(is_cfg);
        let is_there = |at| is_line(at) && self.head(at).1.iter().all(is_harmless);
        let top = || (0..self.words.len()).filter(|at| self.inside[*at].is_none());
        !top().any(is_off) && top().any(is_there)
    }

    /// What may not stand in this file, each with its line. In a file for tests that's only what
    /// sends the compiler to another file, and a test that's only sometimes one. `ours` says
    /// whether this file can include one with that name.
    pub fn misplaced(&self, is_tests: bool, ours: &dyn Fn(&str) -> bool) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        for (at, start) in self.starts.iter().enumerate() {
            let open = self.attribute(at);
            let sends = open.is_some_and(|open| self.says(open, "path"));
            let hides = |open| ["test", "ignore"].iter().any(|word| self.has(open, word));
            let is_maybe = |open: &usize| self.path(*open) == "cfg_attr" && hides(*open);
            let what = match sends || self.calls(at, "include") {
                true => Some("`#[path]` and `include!` hide which file is which module".into()),
                false if self.takes_other(at, ours) => Some(TAKES.into()),
                false if !is_tests => self.for_tests(at),
                false => open.filter(is_maybe).map(|_| MAYBE.into()),
            };
            found.extend(what.map(|what| (self.line(*start), what)));
        }
        found
    }

    /// Whether this is an `include_str!` or `include_bytes!` that takes anything else than one
    /// string with the name of a file of ours, or gives itself or `include!` another name.
    fn takes_other(&self, at: usize, ours: &dyn Fn(&str) -> bool) -> bool {
        ["include", "include_str", "include_bytes"].contains(&self.name(at))
            && match self.words[at + 1..] {
                ["as", ..] => self.is_in_use(at),
                ["!", _, text, ")" | "]" | "}", ..] if in_quotes(text).is_some_and(ours) => false,
                ["!", "(" | "[" | "{", ..] => true,
                _ => false,
            }
    }

    /// Whether a `use` leads to this word. Going back from it, there are only names and what can
    /// stand between them, also in a macro.
    fn is_in_use(&self, at: usize) -> bool {
        let is_part = |word: &str| word.starts_with(is_word) || ":,{}*$".contains(word);
        let mut back = self.words[..at].iter().rev();
        back.find(|word| **word == "use" || !is_part(word)) == Some(&"use")
    }

    fn for_tests(&self, at: usize) -> Option<String> {
        let taken = |at| MACROS.split(' ').find(|name| *name == self.name(at));
        let what = match self.word(at) {
            "as" => format!("as {}", taken(at + 1)?),
            "macro_rules" => format!("macro_rules! {}", taken(at + 2)?),
            _ if self.calls(at, "proptest") => "proptest!".into(),
            _ if self.name(at) == "automatically_derived" => "#[automatically_derived]".into(),
            _ if self.hides(at) => return Some(HIDES.into()),
            _ => {
                let is_other = |open: &usize| !self.path(*open).starts_with("cfg");
                let open = self.attribute(at).filter(is_other)?;
                let word = FOR_TESTS.iter().find(|word| self.has(open, word))?;
                format!("#[{word}]")
            }
        };
        Some(format!("`{what}` belongs in a file for tests"))
    }

    /// Whether this is a `cfg` that asks for more than the system, or one of its relatives. They
    /// count everywhere, because a macro can put an attribute together. Only `cfg` can also be a
    /// name of yours, as long as it can't switch anything off.
    fn hides(&self, at: usize) -> bool {
        let start = at.wrapping_sub(2);
        let rest = self.words.get(start..).unwrap_or_default();
        let is_known = |at| SYSTEMS.split(' ').any(|name| name == self.word(at));
        let is_empty = |at| [self.word(at), self.word(at + 1)] == ["(", ")"];
        let is_fine = |at| !is_empty(at) && (is_known(at) || self.word(at).starts_with('"'));
        // The `#` can be one or two places before the bracket.
        let begins = |open: usize, back| self.attribute(open.saturating_sub(back)) == Some(open);
        let is_attribute = |open| begins(open, 1) || begins(open, 2);
        match self.name(at) {
            // The line for the file with the tests.
            _ if rest.starts_with(&TESTS_MODULE) && self.inside[start].is_none() => false,
            "cfg" => match [self.word(at + 1), self.word(at + 2)] {
                ["(", _] => !(at + 1..self.pairs[at + 1]).all(is_fine),
                // `cfg != a` compares it.
                ["!", next] => next != "=",
                ["as", _] if self.is_in_use(at) => true,
                _ => self.around(at).any(is_attribute),
            },
            name => ["cfg_attr", "cfg_select"].contains(&name),
        }
    }

    /// The `[` of the attribute that begins here.
    fn attribute(&self, at: usize) -> Option<usize> {
        let open = at + 1 + usize::from(self.word(at + 1) == "!");
        (self.word(at) == "#" && self.word(open) == "[").then_some(open)
    }

    /// Whether this word is anywhere inside a bracket.
    fn has(&self, open: usize, word: &str) -> bool {
        (open..self.pairs[open]).any(|at| self.name(at) == word)
    }

    /// Whether an attribute is this one, or could be with `cfg_attr`.
    fn says(&self, open: usize, name: &str) -> bool {
        let first = self.path(open);
        first == name || first == "cfg_attr" && self.has(open, name)
    }

    fn line(&self, start: usize) -> usize {
        self.text[..start].matches('\n').count() + 1
    }

    /// Where the function with this `fn` begins, and the `[` of each of its attributes. Everything
    /// after the last `;`, `}` or `#![...]` belongs to it.
    fn head(&self, at: usize) -> (usize, Vec<usize>) {
        let mut start = at;
        let mut attributes = Vec::new();
        while let Some(last) = start.checked_sub(1) {
            let open = self.pairs[last];
            let [mark, sign] = [2, 1].map(|back| self.word(open.wrapping_sub(back)));
            if open > last || [mark, sign] == ["#", "!"] || [";", "}"].contains(&self.word(last)) {
                break;
            }
            start = open;
            if self.word(open) == "[" && sign == "#" {
                attributes.push(open);
            }
        }
        (start, attributes)
    }

    /// The path at the start of an attribute, such as `tokio::test`.
    fn path(&self, open: usize) -> String {
        let words = (open + 1..self.pairs[open]).map(|at| self.name(at));
        let is_part = |word: &&str| *word == ":" || word.starts_with(is_word);
        let path: String = words.take_while(is_part).collect();
        path.trim_start_matches("::").to_string()
    }

    /// Every line `// covers: <case>`: its number, the case, and the test right under it. More of
    /// them, `// covers-promise:` lines and doc comments can stand between it and its test, but no
    /// empty line.
    pub fn covers<'t>(&'t self, tests: &'t [Test]) -> Vec<(usize, &'t str, Option<&'t Test>)> {
        self.covers_for(tests, COVERS)
    }

    /// Every line `// covers-promise: <id>`: its number, the id, and the test right under it. More
    /// of them, `// covers:` lines and doc comments can stand between it and its test, but no
    /// empty line.
    pub fn covers_promises<'t>(
        &'t self,
        tests: &'t [Test],
    ) -> Vec<(usize, &'t str, Option<&'t Test>)> {
        self.covers_for(tests, COVERS_PROMISE)
    }

    fn covers_for<'t>(
        &'t self,
        tests: &'t [Test],
        prefix: &str,
    ) -> Vec<(usize, &'t str, Option<&'t Test>)> {
        let mut found = Vec::new();
        let mut under = BTreeMap::from_iter(tests.iter().map(|test| (test.start, test)));
        for comment in self.comments.iter().rev() {
            let text = &self.text[comment.clone()];
            let after = &self.text[comment.end..];
            let gap = &after[..after.len() - after.trim_start().len()];
            let before = self.text[..comment.start].rsplit('\n').next();
            let alone = before.is_some_and(|before| before.trim().is_empty());
            let close = alone && gap.matches('\n').count() < 2;
            let test = under.get(&(comment.end + gap.len())).filter(|_| close);
            let test = test.copied();
            let explains = text.starts_with("///") && !text.starts_with("////");
            let is_cover = text.starts_with(COVERS) || text.starts_with(COVERS_PROMISE);
            let name = text.strip_prefix(prefix).map(str::trim);
            found.extend(name.map(|name| (self.line(comment.start), name, test)));
            let goes_on = is_cover || explains || text.starts_with("/**");
            under.extend(test.filter(|_| goes_on).map(|test| (comment.start, test)));
        }
        found
    }
}

/// How long the first line is if it's for the shell, such as `#!/bin/sh`. Rust skips it then, but
/// `#![...]` is an attribute, and there can be spaces and comments in it.
fn first_line(text: &str) -> usize {
    // Without `#!` it's as if there was an attribute.
    let mut rest = text.strip_prefix("#!").unwrap_or("[");
    loop {
        rest = rest.trim_start_matches(is_space);
        let is_comment = rest.starts_with("//") || rest.starts_with("/*");
        match length(rest, '/').filter(|_| is_comment) {
            Some(end) => rest = &rest[end..],
            None if rest.starts_with('[') => return 0,
            None => return text.find('\n').unwrap_or(text.len()),
        }
    }
}

/// What Rust takes for a space. Two of them are invisible marks that aren't spaces elsewhere.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ['\u{200e}', '\u{200f}'].contains(&c)
}

/// Letters, digits and `_`, so numbers are words too. A letter can have marks of its own.
fn is_word(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric() || !c.is_ascii() && !is_space(c)
}

fn word_length(text: &str) -> usize {
    text.find(|c| !is_word(c)).unwrap_or(text.len())
}

/// How long the piece at the start of `rest` is, or `None` if it doesn't end.
fn length(rest: &str, first: char) -> Option<usize> {
    match first {
        '/' if rest.starts_with("//") => Some(rest.find('\n').unwrap_or(rest.len())),
        '/' if rest.starts_with("/*") => comment_length(rest),
        '"' => {
            let mut chars = rest[1..].char_indices();
            loop {
                match chars.next()? {
                    (at, '"') => return Some(at + 2),
                    (_, '\\') => _ = chars.next(),
                    _ => {}
                }
            }
        }
        '\'' => {
            let second = 1 + rest[1..].chars().next()?.len_utf8();
            let third = rest[second..].chars().next()?;
            if rest[1..].starts_with('\\') {
                // What comes after the `\` can be a quote, and it isn't the last one.
                let after = second + third.len_utf8();
                return Some(after + rest[after..].find('\'')? + 1);
            }
            // Otherwise it's a lifetime.
            let lifetime = 1 + word_length(&rest[1..]);
            Some(if third == '\'' { second + 1 } else { lifetime })
        }
        _ if is_word(first) => {
            let word = word_length(rest);
            let after = rest[word..].trim_start_matches('#');
            let marks = rest.len() - word - after.len();
            if ["r", "br", "cr"].contains(&&rest[..word]) && after.starts_with('"') {
                let end = format!("\"{}", "#".repeat(marks));
                return Some(word + marks + 1 + after[1..].find(&end)? + end.len());
            }
            let name = word_length(after);
            let is_raw = &rest[..word] == "r" && marks == 1 && name > 0;
            Some(if is_raw { word + 1 + name } else { word })
        }
        _ => Some(first.len_utf8()),
    }
}

/// What's in a string, if it's a raw one, or a plain one without a `\`.
fn in_quotes(text: &str) -> Option<&str> {
    let raw = text.strip_prefix('r').map(|raw| raw.trim_matches('#'));
    let text = raw.or((!text.contains('\\')).then_some(text))?;
    text.strip_prefix('"')?.strip_suffix('"')
}

/// Comments with `/*` can hold each other.
fn comment_length(rest: &str) -> Option<usize> {
    let (mut depth, mut at) = (0, 0);
    while depth > 0 || at == 0 {
        let two = rest.as_bytes().get(at..at + 2)?;
        depth += i32::from(two == b"/*") - i32::from(two == b"*/");
        at += if two == b"/*" || two == b"*/" { 2 } else { 1 };
    }
    Some(at)
}
