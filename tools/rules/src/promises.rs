//! `rules promises`: every promise mark names valid pieces, and finished ones have passing tests.

use crate::ran::Program;
use crate::{
    Report, cases, conf, disk::Disk, options::Options, read, source::Source, tables, tested,
};
use std::collections::{BTreeMap, BTreeSet};
use std::{fs::FileType, path::Path};

/// A promise mark found on a single Markdown line outside fenced code blocks.
enum Mark<'a> {
    None,
    Valid(&'a str, &'a str),
    Bad(&'static str),
}

/// What `--ran` showed about each test place and failing or incomplete programs.
struct Runs {
    states: BTreeMap<String, (bool, bool)>,
    bad_programs: Vec<String>,
    bad_shared: bool,
}

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    let once = ["--pieces", "--finished", "--ran"];
    let options = Options::read(args, [&[], &once, &["--docs", "--covers"]])?;
    let mut disk = Disk::default();
    let outside = cases::read_outside(dir, &mut disk)?;
    let pieces = cases::pieces(dir, &options.needed("--pieces")?[0])?;
    let finished = cases::read_finished(dir, &options.needed("--finished")?[0], &pieces, report)?;
    let ran_path = &options.needed("--ran")?[0];
    let ran_text = read(dir, ran_path)?;
    let programs = tested::parse_ran(ran_path, &ran_text)?;

    // Each promise id, how many kept marks have it, and whether all its pieces are finished.
    let mut promises: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for path in options.needed("--docs")? {
        let path = path.trim_end_matches('/');
        let Some(kind) = cases::skip_outside(dir, &mut disk, &outside, path, true)? else {
            continue;
        };
        let files = if kind.is_file() {
            vec![path.to_string()]
        } else {
            md_files(dir, &mut disk, path)?
        };
        for file in files {
            let text = read(dir, &file)?;
            scan_doc(&file, &text, &pieces, &finished, &mut promises, report)?;
        }
    }

    let mut covers = Vec::new();
    for folder in options.needed("--covers")? {
        let folder = folder.trim_end_matches('/');
        if cases::skip_outside(dir, &mut disk, &outside, folder, false)?.is_none() {
            continue;
        }
        for path in cases::rust_files(dir, &mut disk, folder)? {
            let text = read(dir, &path)?;
            covers.push((path, text));
        }
    }
    let mut sources = tested::Sources::new();
    for (path, text) in &covers {
        sources.insert(path, Source::read(path, text)?);
    }

    let mut known = BTreeSet::new();
    let mut shared = BTreeSet::new();
    let mut covered: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (path, source) in &sources {
        let tests = source.tests()?;
        let place = file_place(&sources, dir, &mut disk, path);
        if let Some((place, is_shared)) = &place {
            for test in &tests {
                let key = format!("{place}/{}", test.name.replace("::", "/"));
                if *is_shared {
                    shared.insert(key.clone());
                }
                known.insert(key);
            }
        }
        for (line, id, test) in source.covers_promises(&tests) {
            if !promises.contains_key(id) {
                report.broken(format!("{path}:{line}: no promise has the id `{id}`"));
            }
            let Some(test) = test else {
                report.broken(format!("{path}:{line}: no test right under `{id}`"));
                continue;
            };
            if !test.ignored
                && let Some((place, _)) = &place
            {
                let key = format!("{place}/{}", test.name.replace("::", "/"));
                covered.entry(id.to_string()).or_default().insert(key);
            }
        }
    }

    let runs = ran_states(programs, &known);
    let is_passing = |key: &String| {
        let clean = runs.states.get(key).is_some_and(|&(ok, bad)| ok && !bad);
        let tainted = runs.bad_shared && shared.contains(key)
            || runs
                .bad_programs
                .iter()
                .any(|prefix| key.starts_with(prefix));
        clean && !tainted
    };
    for (id, (count, needs_test)) in promises {
        if count > 1 {
            report.broken(format!("{id}: {count} marks have this promise"));
        }
        let passes = covered
            .get(&id)
            .is_some_and(|keys| keys.iter().any(is_passing));
        if needs_test && !passes {
            report.broken(format!("{id}: finished, but no passing test covers it"));
        }
    }
    Ok(())
}

/// Direct regular `.md` files (any letter case) in `folder`. A symlink named `.md` or a
/// non-UTF-8 entry name is an error, and subdirectories are skipped.
fn md_files(dir: &Path, disk: &mut Disk, folder: &str) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for (name, kind) in disk.folder(dir, folder)?.clone() {
        let is_odd = name.to_str().is_none();
        let path = format!("{folder}/{}", name.to_string_lossy());
        let is_md = conf::any_case(&path).strip_suffix(".MD").is_some();
        if is_odd || kind.is_symlink() && is_md {
            return Err(format!("{path} is a link, or its name isn't UTF-8 text"));
        }
        if kind.is_file() && is_md {
            files.push(path);
        }
    }
    if files.is_empty() {
        return Err(format!("{folder} has no .md files"));
    }
    Ok(files)
}

/// Scans one document for promise marks outside fenced code blocks.
fn scan_doc(
    path: &str,
    text: &str,
    pieces: &BTreeSet<String>,
    finished: &BTreeSet<String>,
    promises: &mut BTreeMap<String, (usize, bool)>,
    report: &mut Report,
) -> Result<(), String> {
    let mut code = None;
    for (at, line) in text.lines().enumerate() {
        code = match (code, tables::fence(line)) {
            (Some(old), Some((new, after))) if new.starts_with(old) && after.is_empty() => None,
            (None, new) => new.map(|(marks, _)| marks),
            (old, _) => old,
        };
        if code.is_some() {
            continue;
        }
        match parse_mark(line) {
            Mark::None => {}
            Mark::Bad(why) => report.broken(format!("{path}:{}: {why}", at + 1)),
            Mark::Valid(id, list) => {
                let names = cases::piece_names(list);
                if names.is_empty() {
                    continue;
                }
                for name in names.iter().filter(|name| !pieces.contains(*name)) {
                    report.broken(format!("{id}: `{name}` is no piece"));
                }
                let entry = promises.entry(id.to_string()).or_default();
                entry.0 += 1;
                entry.1 |= names.iter().all(|name| finished.contains(name));
            }
        }
    }
    if code.is_some() {
        return Err(format!("{path} has code that never ends"));
    }
    Ok(())
}

/// Checks one line for a standalone promise mark, or a malformed attempt outside inline code spans.
fn parse_mark(line: &str) -> Mark<'_> {
    let trimmed = line.trim_matches([' ', '\t']);
    if let Some(rest) = trimmed.strip_prefix("<!-- promise:")
        && let Some(body) = rest.strip_suffix("-->")
    {
        return match body.split_once('|') {
            None => Mark::Bad("promise mark is missing `|`"),
            Some((id, pieces)) => {
                let (id, pieces) = (id.trim(), pieces.trim());
                if id.is_empty() || id.contains("-->") || id.chars().any(char::is_control) {
                    Mark::Bad("promise mark has an invalid id")
                } else if pieces.is_empty() || pieces.contains('|') || pieces.contains("-->") {
                    Mark::Bad("promise mark has invalid pieces")
                } else {
                    Mark::Valid(id, pieces)
                }
            }
        };
    }
    if has_promise_attempt(&blank_inline_code(line)) {
        Mark::Bad("malformed promise mark")
    } else {
        Mark::None
    }
}

/// Replaces matched inline code spans (equal-length backtick runs on one line) with `\0`, so
/// documentation examples are ignored without gluing surrounding text together.
fn blank_inline_code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(pos) = rest.find('`') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let run = after.len() - after.trim_start_matches('`').len();
        let tail = &after[run..];
        if let Some(end) = find_backticks(tail, run) {
            out.push('\0');
            rest = &tail[end..];
        } else {
            out.push_str(&after[..run]);
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// Byte offset right after the next run of exactly `run` contiguous backticks.
fn find_backticks(text: &str, run: usize) -> Option<usize> {
    let mut offset = 0;
    while let Some(pos) = text[offset..].find('`') {
        let start = offset + pos;
        let len = text[start..].len() - text[start..].trim_start_matches('`').len();
        offset = start + len;
        if len == run {
            return Some(offset);
        }
    }
    None
}

/// Whether `text` contains `<!--`, optional ASCII spaces or tabs, and `promise:` in any case.
fn has_promise_attempt(text: &str) -> bool {
    let mut rest = text;
    while let Some(pos) = rest.find("<!--") {
        rest = &rest[pos + "<!--".len()..];
        let after = rest.trim_start_matches([' ', '\t']);
        if after
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("promise:"))
        {
            return true;
        }
    }
    false
}

/// The enclosing crate folder (with trailing `/`) and file path inside it, when a real regular
/// `Cargo.toml` stands in an ancestor folder.
fn crate_of<'a>(dir: &Path, disk: &mut Disk, path: &'a str) -> Option<(&'a str, &'a str)> {
    let folders = path.rmatch_indices('/').map(|(at, _)| at + 1);
    let is_manifest = |at: &usize| {
        disk.is(
            dir,
            &format!("{}Cargo.toml", &path[..*at]),
            FileType::is_file,
        )
    };
    let at = folders.chain([0]).find(is_manifest)?;
    Some(path.split_at(at))
}

/// The program place of `path`, and whether it is a shared integration test module.
fn file_place(
    sources: &tested::Sources<'_>,
    dir: &Path,
    disk: &mut Disk,
    path: &str,
) -> Option<(String, bool)> {
    let (of_crate, file) = crate_of(dir, disk, path)?;
    if tested::is_own_test(file) {
        return Some((file.to_string(), false));
    }
    if file.starts_with("tests/") {
        return Some((tested::module(file).to_string(), true));
    }
    let has_lib = sources.contains_key(&format!("{of_crate}src/lib.rs"));
    if tested::is_root(file, has_lib) {
        return Some((file.to_string(), false));
    }
    tested::chain(sources, of_crate, file, true).map(|place| (place, false))
}

/// Records outcomes and tainting from non-`Doc-tests` programs in `--ran`.
fn ran_states(programs: Vec<Program<'_>>, known: &BTreeSet<String>) -> Runs {
    let mut states: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    let mut bad_programs = Vec::new();
    let mut bad_shared = false;
    for program in programs {
        if program.has_examples() {
            continue;
        }
        let name = program.name.as_str();
        let fine = program.is_fine();
        if !fine {
            bad_programs.push(format!("{name}/"));
            bad_shared |= name.starts_with("tests/");
        }
        let starts = tested::result_starts(name);
        for (test, word) in program.results() {
            let module = tested::result_name(test).replace("::", "/");
            let key = starts
                .iter()
                .map(|start| format!("{start}/{module}"))
                .find(|key| known.contains(key));
            if let Some(key) = key {
                let entry = states.entry(key).or_default();
                if fine && *word == "ok" {
                    entry.0 = true;
                } else {
                    entry.1 = true;
                }
            }
        }
    }
    Runs {
        states,
        bad_programs,
        bad_shared,
    }
}
