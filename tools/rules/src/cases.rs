//! `rules cases`: every row of a table names its pieces, and has a test once they're finished.

use crate::conf::{Conf, FILE, Folders, NO_FOLDER};
use crate::tables::{Table, plain, tables};
use crate::{Report, disk::Disk, options::Options, read, source::Source};
use std::collections::{BTreeMap, BTreeSet};
use std::{fs::FileType, path::Path};

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    let once = ["--pieces", "--finished"];
    let options = Options::read(args, [&[], &once, &["--table", "--covers"]])?;
    let mut disk = Disk::default();
    let outside = read_outside(dir, &mut disk)?;
    let pieces = pieces(dir, &options.needed("--pieces")?[0])?;
    let finished = read_finished(dir, &options.needed("--finished")?[0], &pieces, report)?;

    // Each case, how many rows it has, and whether it needs a test now.
    let mut cases: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for path in options.needed("--table")? {
        for (case, names) in rows(dir, path, report)? {
            for name in names.iter().filter(|name| !pieces.contains(*name)) {
                report.broken(format!("{case}: `{name}` is no piece"));
            }
            let row = cases.entry(case).or_default();
            row.0 += 1;
            row.1 |= names.iter().all(|name| finished.contains(name));
        }
    }

    let mut covered = BTreeSet::new();
    for folder in options.needed("--covers")? {
        let folder = folder.trim_end_matches('/');
        if skip_outside(dir, &mut disk, &outside, folder, false)?.is_none() {
            continue;
        }
        for path in rust_files(dir, &mut disk, folder)? {
            let text = read(dir, &path)?;
            let source = Source::read(&path, &text)?;
            for (line, case, test) in source.covers(&source.tests()?) {
                if !cases.contains_key(case) {
                    report.broken(format!("{path}:{line}: no row has the case `{case}`"));
                }
                if test.is_none() {
                    report.broken(format!("{path}:{line}: no test right under `{case}`"));
                }
                let runs = test.filter(|test| !test.ignored);
                covered.extend(runs.map(|_| case.to_string()));
            }
        }
    }
    for (case, (rows, needs_test)) in cases {
        if rows > 1 {
            report.broken(format!("{case}: {rows} rows have this case"));
        }
        if needs_test && !covered.contains(&case) {
            report.broken(format!("{case}: finished, but no test covers it"));
        }
    }
    Ok(())
}

/// The `outside` folders from `rules.conf`, if there is one. A link or plain file in their place
/// is an error, while a missing folder is fine.
pub(crate) fn read_outside(dir: &Path, disk: &mut Disk) -> Result<Folders, String> {
    let has_conf = disk.kind(dir, FILE)?.is_some();
    let conf = has_conf.then(|| Conf::read(dir)).transpose()?;
    let outside = conf.unwrap_or_default().outside;
    let mut is_taken = |name: &&String| disk.is(dir, name, |kind| !kind.is_dir());
    if let Some(name) = outside.0.iter().find(&mut is_taken) {
        return Err(format!("{name} {NO_FOLDER}"));
    }
    Ok(outside)
}

/// Checks `path` (or the `outside` folder holding it), returning its kind when not skipped.
pub(crate) fn skip_outside(
    dir: &Path,
    disk: &mut Disk,
    outside: &Folders,
    path: &str,
    allow_file: bool,
) -> Result<Option<FileType>, String> {
    // Nobody looks at what's inside a folder of another project.
    let other = outside.of(path).filter(|_| !path.contains("/.."));
    let seen = other.unwrap_or(path);
    let can_be_file = allow_file && other.is_none();
    let kind = disk.kind(dir, seen)?;
    let Some(kind) = kind.filter(|kind| kind.is_dir() || can_be_file && kind.is_file()) else {
        let what = if allow_file {
            "a file or folder"
        } else {
            "a folder"
        };
        return Err(format!("{seen} isn't {what}, or it's behind a link"));
    };
    Ok(other.is_none().then_some(kind))
}

/// The piece numbers in `--finished`, reporting any that aren't in `pieces`.
pub(crate) fn read_finished(
    dir: &Path,
    list: &str,
    pieces: &BTreeSet<String>,
    report: &mut Report,
) -> Result<BTreeSet<String>, String> {
    let finished = read(dir, list)?;
    let finished: BTreeSet<String> = finished
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    for piece in finished.iter().filter(|piece| !pieces.contains(*piece)) {
        report.broken(format!("{list} names {piece}, which is no piece"));
    }
    Ok(finished)
}

/// The piece numbers in a comma-separated cell, leaving out `later` and `Not planned`.
pub(crate) fn piece_names(cell: &str) -> Vec<String> {
    let is_later = |name: &&str| name.strip_suffix(" later").is_some_and(is_number);
    let is_now = |name: &&str| !is_later(name) && !cell.starts_with("Not planned");
    cell.split(',')
        .map(str::trim)
        .filter(is_now)
        .map(str::to_string)
        .collect()
}

/// Whether it's a number such as 2.4.
pub(crate) fn is_number(text: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let parts = text.split_once('.');
    parts.is_some_and(|(phase, piece)| digits(phase) && digits(piece))
}

/// The tables of a file whose first or last heading is `Piece`. Something close to it is an error,
/// because whoever wrote it wouldn't notice that nobody reads the table.
fn read_tables(dir: &Path, path: &str, is_last: bool) -> Result<Vec<Table>, String> {
    let mut tables = tables(path, &read(dir, path)?)?;
    let heading = |table: &Table| table[0][if is_last { table[0].len() - 1 } else { 0 }].clone();
    for name in tables.iter().map(heading) {
        let word = plain(&name).replace(['*', '_', '~'], "").to_lowercase();
        if name != "Piece" && ["piece", "pieces"].contains(&word.trim()) {
            return Err(format!("{path} has the heading {name} instead of `Piece`"));
        }
    }
    tables.retain(|table| heading(table) == "Piece");
    Ok(tables)
}

/// The numbers in the tables whose first heading is `Piece`.
pub(crate) fn pieces(dir: &Path, path: &str) -> Result<BTreeSet<String>, String> {
    let tables = read_tables(dir, path, false)?;
    let rows = tables.iter().flat_map(|table| &table[1..]);
    let numbers = rows.filter_map(|row| row[0].split(' ').next());
    let numbers = numbers.filter(|number| is_number(number));
    Ok(numbers.map(str::to_string).collect())
}

/// The case and the pieces of each row, from the tables whose last heading is `Piece`. Rows that
/// are for later or not planned are left out.
fn rows(dir: &Path, path: &str, report: &mut Report) -> Result<Vec<(String, Vec<String>)>, String> {
    let tables = read_tables(dir, path, true)?;
    if tables.is_empty() {
        return Err(format!("{path} has no table whose last heading is `Piece`"));
    }
    let mut found = Vec::new();
    for table in tables {
        for row in &table[1..] {
            let case = plain(&row[0]);
            let (cells, headings) = (row.len(), table[0].len());
            if cells != headings {
                report.broken(format!("{case}: {cells} cells under {headings} headings"));
            }
            let last = plain(&row[cells - 1]);
            let names = piece_names(&last);
            if !names.is_empty() {
                found.push((case, names));
            }
        }
    }
    Ok(found)
}

/// Every `.rs` file under a folder. A link to one, or to anything but a file, is an error.
pub(crate) fn rust_files(dir: &Path, disk: &mut Disk, folder: &str) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for (name, kind) in disk.folder(dir, folder)?.clone() {
        // The answer could be about another file if the name was changed without a word.
        let is_odd = name.to_str().is_none();
        let path = format!("{folder}/{}", name.to_string_lossy());
        let is_rust = crate::is_rust(&path);
        if is_odd || kind.is_symlink() && (is_rust || !dir.join(&path).is_file()) {
            return Err(format!("{path} is a link, or its name isn't UTF-8 text"));
        }
        if kind.is_dir() {
            files.extend(rust_files(dir, disk, &path)?);
        } else if is_rust {
            files.push(path);
        }
    }
    Ok(files)
}
