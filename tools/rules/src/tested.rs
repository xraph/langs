//! `rules tests`: every test in the files ran at its own place and passed, and nothing outside of
//! the files for tests can switch one off or stand in for it.

use crate::conf::{Conf, FILE, Folders, NO_FOLDER, any_case};
use crate::git::{self, File, Files};
use crate::ran::{Program, programs};
use crate::{Report, options::Options, read, source::Source};
use std::{collections::BTreeMap, path::Path};

/// The tests that cargo runs under one name in the same file of their crates, such as
/// `tests/x.rs::adds`, once for each crate, because cargo doesn't print which crate it's in. Then
/// how many of them ran, and how many were ignored.
type Place = (Vec<String>, [usize; 2]);

/// Every `.rs` file of the repository, by its path.
pub(crate) type Sources<'a> = BTreeMap<&'a String, Source<'a>>;

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    let options = Options::read(args, [&[], &["--ran"], &[]])?;
    let list = &options.needed("--ran")?[0];
    let text = read(dir, list)?;
    let programs = parse_ran(list, &text)?;
    let conf = Conf::read(dir)?;

    let mut places: BTreeMap<String, Place> = BTreeMap::new();
    let is_wanted = |path: &str| crate::is_rust(path) || path.ends_with("Cargo.toml");
    let files = git::current(dir, &conf.closed, is_wanted)?;
    let names = git::names(dir, &conf.outside)?;
    if let Some(name) = files.keys().find(|path| conf.closed.of(path).is_some()) {
        return Err(format!("{name} {NO_FOLDER}"));
    }
    let is_away = |(path, file): &(&String, &File)| file.leads_away(dir, path);
    if let Some((path, _)) = files.iter().find(is_away) {
        return Err(format!("{path} is a link, and rules doesn't follow links"));
    }
    let mut sources = Sources::new();
    for (path, file) in files.iter().filter(|(path, _)| crate::is_rust(path)) {
        sources.insert(path, Source::read(path, file.text(path)?)?);
    }
    for (path, source) in &sources {
        let holds_tests = conf.has("tests", path);
        // In a folder `tests` inside of `src` the name doesn't matter.
        let name = path.to_ascii_lowercase().replace('-', "_");
        let mut folders = path.rsplit('/').skip(1);
        let closest = folders.find(|folder| ["src", "tests"].contains(folder));
        let is_left_out = name.ends_with("_tests.rs") && closest == Some("src");
        // A Mac opens `exampleſ/a.rs` as `examples/a.rs`, and `check.sh` wouldn't find it.
        let is_odd = |sign: char| !sign.is_ascii() && any_case(&sign.to_string()).is_ascii();
        if is_left_out || path.contains(is_odd) {
            report.broken(format!("{path} has a name that the coverage can leave out"));
        }
        let is_ours = |name: &str| {
            let file = beside(&conf.outside, path, name);
            file.is_some_and(|file| git::has(dir, &names, &file))
        };
        for (line, what) in source.misplaced(holds_tests, &is_ours) {
            report.broken(format!("{path}:{line}: {what}"));
        }
        let (of_crate, file) = split(path, &files);
        let place = chain(&sources, of_crate, file, true);
        if holds_tests && file.starts_with("src/") && place.is_none() {
            report.broken(format!("{path} hangs on no plain chain of `mod` lines"));
        }
        // The file of a program next to `src`, or a module that such programs can share.
        let other = if is_own_test(file) {
            file
        } else {
            module(file)
        };
        // The program that a file with a broken chain could still belong to.
        let place = place.or_else(|| chain(&sources, of_crate, file, false));
        let place = place.unwrap_or(other.to_string());
        for test in source.tests()?.iter().filter(|_| holds_tests) {
            let place = format!("{place}/{}", test.name.replace("::", "/"));
            let tests = &mut places.entry(place).or_default().0;
            tests.push(format!("{path}::{}", test.name));
        }
    }

    for program in programs {
        let name = program.name.as_str();
        if !program.is_fine() {
            report.broken(format!("{name} ended early, or not everything passed"));
        }
        // Its own file, the modules next to it, and those that programs under `tests` share.
        let starts = result_starts(name);
        for (test, word) in program.results().filter(|_| !program.has_examples()) {
            let test = result_name(test);
            let module = test.replace("::", "/");
            let mut known = starts.iter().map(|start| format!("{start}/{module}"));
            // If no file has it, a macro made it, and only the output has its name.
            let made = format!("{name}::{test}");
            let key = known.find(|key| places.contains_key(key));
            let new = (vec![made.clone()], [0, 0]);
            let place = places.entry(key.unwrap_or(made)).or_insert(new);
            place.1[usize::from(*word == "ignored")] += 1;
        }
    }

    let mut known = Vec::new();
    for (tests, [ran, ignored]) in places.into_values() {
        let has = |kind: &str, test: &String| conf.tests.contains(&(kind.into(), test.clone()));
        let with = |kind: &str| tests.iter().filter(|test| has(kind, test)).count();
        let (may_miss, may_ignore) = (with("elsewhere"), with("ignored"));
        for test in &tests {
            if ran + ignored + may_miss < tests.len() && !has("elsewhere", test) {
                report.broken(format!("{test} didn't run, or not in each of its crates"));
            }
            if ignored > may_ignore && !has("ignored", test) {
                report.broken(format!("{test} was ignored"));
            }
            if ignored < may_ignore && ran + may_ignore > tests.len() && has("ignored", test) {
                report.broken(format!("{test} ran, so its `ignored` line has to go"));
            }
        }
        known.extend(tests);
    }
    for (kind, name) in conf.tests.iter().filter(|(_, name)| !known.contains(name)) {
        report.broken(format!("{name} is no test, but {FILE} has it as `{kind}`"));
    }
    Ok(())
}

/// The path of the file that `path` includes as `name`, or `None` if the way there leaves the
/// repository or goes further into a folder of another project. `../studio/../docs/a.txt` only
/// names one on its way, so that's fine.
fn beside(outside: &Folders, path: &str, name: &str) -> Option<String> {
    let mut parts = Vec::from_iter(path.split('/'));
    parts.pop();
    for part in name.split('/').filter(|part| *part != ".") {
        let is_up = part == "..";
        if is_up && parts.pop().is_none() || outside.0.contains(&parts.join("/")) {
            return None;
        }
        parts.extend((!is_up).then_some(part));
    }
    Some(parts.join("/"))
}

/// The folder of the crate that a file belongs to, with a `/` at its end, and the path in there.
fn split<'a>(path: &'a str, files: &Files) -> (&'a str, &'a str) {
    let mut folders = path.rmatch_indices('/').map(|(at, _)| at + 1);
    let has_crate = |at: &usize| files.contains_key(&format!("{}Cargo.toml", &path[..*at]));
    path.split_at(folders.find(has_crate).unwrap_or(0))
}

/// Every program in `text`, or an error when cargo ran no test in it.
pub(crate) fn parse_ran<'a>(list: &str, text: &'a str) -> Result<Vec<Program<'a>>, String> {
    let programs = programs(text);
    // A program that ended before its first test is reported below.
    let is_empty = |one: &Program| one.is_fine() && one.results().next().is_none();
    if programs.iter().all(is_empty) {
        return Err(format!("{list} has no test that cargo ran"));
    }
    Ok(programs)
}

/// Whether `file` (relative to its crate) is its own integration test program under `tests/`.
pub(crate) fn is_own_test(file: &str) -> bool {
    let is_own = |rest: &str| !rest.contains('/') || rest.ends_with("/main.rs");
    file.strip_prefix("tests/").is_some_and(is_own)
}

/// Whether `file` (relative to its crate) is a unit-test program root.
pub(crate) fn is_root(file: &str, has_lib: bool) -> bool {
    match Vec::from_iter(file.split('/'))[..] {
        ["src", "lib.rs"] | ["src", "bin", _] | ["src", "bin", _, "main.rs"] => true,
        ["src", "main.rs"] => !has_lib,
        _ => false,
    }
}

/// The place prefixes that a test result from `name` can match, in precedence order.
pub(crate) fn result_starts(name: &str) -> Vec<&str> {
    let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
    [name, folder, "tests"]
        .into_iter()
        .filter(|start| name.starts_with(start))
        .collect()
}

/// A test result name without ` - should panic` or `r#`.
pub(crate) fn result_name(test: &str) -> String {
    test.trim_end_matches(" - should panic").replace("r#", "")
}

/// The path of a module without the end of its file: `src/a` for `src/a.rs` and `src/a/mod.rs`.
pub(crate) fn module(file: &str) -> &str {
    let file = file.strip_suffix(".rs").unwrap_or(file);
    file.strip_suffix("/mod").unwrap_or(file)
}

/// Where cargo runs the tests of a file in `src`, such as `src/lib.rs/a/tests`. With `is_sure` it's
/// nothing unless plain `mod` lines lead to the file, all the way from the first file of a program.
pub(crate) fn chain(
    sources: &Sources,
    of_crate: &str,
    file: &str,
    is_sure: bool,
) -> Option<String> {
    let (folder, name) = module(file).rsplit_once('/')?;
    sources.iter().find_map(|(path, source)| {
        let parent = path.strip_prefix(of_crate)?;
        let has_lib = sources.contains_key(&format!("{of_crate}src/lib.rs"));
        let is_first = is_root(parent, has_lib);
        let is_beside = parent.rsplit_once('/').is_some_and(|(of, _)| of == folder);
        let start = match is_first && is_beside {
            true => parent.to_string(),
            false if module(parent) == folder => chain(sources, of_crate, parent, is_sure)?,
            false => return None,
        };
        (!is_sure || source.leads_to(name)).then(|| format!("{start}/{name}"))
    })
}
