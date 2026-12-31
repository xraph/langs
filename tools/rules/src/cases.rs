//! `rules cases`: every row of a table names its pieces, and has a test once they're finished.

use crate::conf::{Conf, FILE, NO_FOLDER};
use crate::tables::{Table, plain, tables};
use crate::{Report, disk::Disk, options::Options, read, source::Source};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    let once = ["--pieces", "--finished"];
    let options = Options::read(args, [&[], &once, &["--table", "--covers"]])?;
    let mut disk = Disk::default();
    let has_conf = disk.kind(dir, FILE)?.is_some();
    let conf = has_conf.then(|| Conf::read(dir)).transpose()?;
    let outside = conf.unwrap_or_default().outside;
    let mut is_taken = |name: &&String| disk.is(dir, name, |kind| !kind.is_dir());
    if let Some(name) = outside.0.iter().find(&mut is_taken) {
        return Err(format!("{name} {NO_FOLDER}"));
    }
    let pieces = pieces(dir, &options.needed("--pieces")?[0])?;
    let list = &options.needed("--finished")?[0];
    let finished = read(dir, list)?;
    let finished = finished.lines().map(str::trim);
    let finished: BTreeSet<&str> = finished.filter(|line| !line.is_empty()).collect();
    for piece in finished.iter().filter(|piece| !pieces.contains(**piece)) {
        report.broken(format!("{list} names {piece}, which is no piece"));
    }

    // Each case, how many rows it has, and whether it needs a test now.
    let mut cases: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for path in options.needed("--table")? {
        for (case, names) in rows(dir, path, report)? {
            for name in names.iter().filter(|name| !pieces.contains(*name)) {
                report.broken(format!("{case}: `{name}` is no piece"));
            }
            let row = cases.entry(case).or_default();
            row.0 += 1;
            row.1 |= names.iter().all(|name| finished.contains(name.as_str()));
        }
    }

    let mut covered = BTreeSet::new();
    for folder in options.needed("--covers")? {
        let folder = folder.trim_end_matches('/');
        // Nobody looks at what's inside a folder of another project.
        let other = outside.of(folder).filter(|_| !folder.contains("/.."));
        let seen = other.unwrap_or(folder);
        if !disk.kind(dir, seen)?.is_some_and(|kind| kind.is_dir()) {
            return Err(format!("{seen} isn't a folder, or it's behind a link"));
        }
        if other.is_some() {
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

/// Whether it's a number such as 2.4.
fn is_number(text: &str) -> bool {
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
fn pieces(dir: &Path, path: &str) -> Result<BTreeSet<String>, String> {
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
            let is_later = |name: &&str| name.strip_suffix(" later").is_some_and(is_number);
            let is_now = |name: &&str| !is_later(name) && !last.starts_with("Not planned");
            let names = last.split(',').map(str::trim).filter(is_now);
            let names: Vec<_> = names.map(str::to_string).collect();
            if !names.is_empty() {
                found.push((case, names));
            }
        }
    }
    Ok(found)
}

/// Every `.rs` file under a folder. A link to one, or to anything but a file, is an error.
fn rust_files(dir: &Path, disk: &mut Disk, folder: &str) -> Result<Vec<String>, String> {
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
