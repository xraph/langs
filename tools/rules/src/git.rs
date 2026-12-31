//! The files of a commit, and those in the folder now.

use crate::{conf::Folders, disk::Disk, output, text};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};
use std::{fs, fs::FileType, io, path::Path};

const LINK: &str = "120000";

pub const ADDED: &str = "was added";
const REMOVED: &str = "was removed";
const CHANGED: &str = "was changed";

#[derive(PartialEq)]
pub struct File {
    /// As git writes it: a plain file, one you can run, or a link.
    mode: String,
    /// The exact bytes, or where a link leads.
    content: Vec<u8>,
}

impl File {
    /// The text, if it's a real file with one, without the mark some editors put at the start.
    pub fn text(&self, path: &str) -> Result<&str, String> {
        if self.mode == LINK {
            return Err(format!("{path} is a link, and rules doesn't follow links"));
        }
        text(&self.content, path)
    }

    /// Whether it's a link to Rust code or to a folder. Git shows only where it leads, and nothing
    /// of what's there. A link that leads nowhere could be one too.
    pub fn leads_away(&self, dir: &Path, path: &str) -> bool {
        self.mode == LINK && (crate::is_rust(path) || !dir.join(path).is_file())
    }
}

pub type Files = BTreeMap<String, File>;

/// What the answers depend on, whatever the settings of the repository or the user say.
const SETTINGS: [&str; 6] = [
    // `git replace` could show another commit than the one you named, and so could a wrong list
    // of commits that git keeps to be faster.
    "core.useReplaceRefs=false",
    "core.commitGraph=false",
    // A name that means two commits gives a warning.
    "core.warnAmbiguousRefs=true",
    // A new `A.rs` isn't the `a.rs` that git tracks, and `/Tests/` doesn't ignore `tests`.
    "core.ignoreCase=false",
    // Otherwise a Mac shows some names with accents in another way than they're on the disk.
    "core.precomposeUnicode=false",
    // This can name a program, and git would run it.
    "core.fsmonitor=false",
];

fn git(dir: &Path, args: &[&str], input: String) -> Result<Vec<u8>, String> {
    let settings = SETTINGS.iter().flat_map(|setting| ["-c", setting]);
    let args: Vec<&str> = settings.chain(args.iter().copied()).collect();
    output(dir, "git", &args, input)
}

/// Runs git and splits what it prints with `-z`.
fn entries(dir: &Path, words: &str, input: String) -> Result<Vec<Vec<u8>>, String> {
    let text = git(dir, &Vec::from_iter(words.split(' ')), input)?;
    // There's a zero after the last one too, and nothing behind it.
    let mut entries = Vec::from_iter(text.split(|byte| *byte == 0).map(<[u8]>::to_vec));
    entries.pop();
    Ok(entries)
}

/// Why this path can't be checked, if it can't. `about` is what git says about it. Nobody could
/// approve a name that isn't UTF-8, or find it in the settings.
fn trouble(about: &str, path: &[u8]) -> Option<&'static str> {
    if path.ends_with(b"/") || about.split([' ', ':']).any(|mode| mode == "160000") {
        return Some("is a git repository of its own, and rules can't see what's in it");
    }
    let is_text = str::from_utf8(path).is_ok();
    (!is_text).then_some("has a name that isn't UTF-8 text")
}

/// Every file in a list that git makes: what it says about the file, and the path. What's in an
/// `outside` folder is left out, but not a plain file or a link with the name of the folder.
fn list(dir: &Path, words: &str, outside: &Folders) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    for entry in entries(dir, words, String::new())? {
        // A new one is `? <path>`, and any other has a mark, its mode and more before a tab.
        let text = String::from_utf8_lossy(&entry);
        let new = text.strip_prefix("? ").map(|path| ("", path));
        let (about, path) = new.or(text.split_once('\t')).unwrap_or_default();
        let trouble = trouble(about, &entry);
        let is_inside = |top: &str| top != path || trouble.is_some();
        match trouble {
            _ if outside.of(path).is_some_and(is_inside) => {}
            Some(why) => return Err(format!("{path} {why}")),
            None => files.push((about.to_string(), path.to_string())),
        }
    }
    Ok(files)
}

/// The full id of the commit that `name` means.
pub fn commit(dir: &Path, name: &str) -> Result<String, String> {
    let name = format!("{name}^{{commit}}");
    let args = ["rev-parse", "--verify", "--end-of-options", &name];
    let id = git(dir, &args, String::new())?;
    Ok(String::from_utf8_lossy(&id).trim().to_string())
}

/// What each of these holds, exactly as git keeps it.
fn objects(dir: &Path, ids: &[String]) -> Result<Vec<Vec<u8>>, String> {
    let input = ids.iter().map(|id| format!("{id}\n")).collect();
    let mut rest = &git(dir, &["cat-file", "--batch"], input)?[..];
    let mut found = Vec::new();
    for id in ids {
        // Each one comes after a line with its id, kind and size, and with a line break after it.
        let end = rest.iter().position(|byte| *byte == b'\n').unwrap_or(0);
        let about = String::from_utf8_lossy(&rest[..end]);
        let size = about.rsplit(' ').next().and_then(|size| size.parse().ok());
        let content = size.and_then(|size| rest[end + 1..].split_at_checked(size));
        let (content, more) = content.ok_or(format!("git can't show {id}"))?;
        rest = more.strip_prefix(b"\n").unwrap_or(more);
        found.push(content.to_vec());
    }
    Ok(found)
}

/// The files of a commit whose path is `wanted`, and every link. After the id and a space, `what`
/// can name the only path to look at.
pub fn committed(
    dir: &Path,
    what: &str,
    outside: &Folders,
    wanted: impl Fn(&str) -> bool,
) -> Result<Files, String> {
    let mut found = Vec::new();
    let mut ids = Vec::new();
    for (about, path) in list(dir, &format!("ls-tree -r -z {what}"), outside)? {
        let (mode, id) = about.split_once(" blob ").unwrap_or_default();
        if wanted(&path) || mode == LINK {
            found.push((path, mode.to_string()));
            ids.push(id.to_string());
        }
    }
    let files = found.into_iter().zip(objects(dir, &ids)?);
    let file = |((path, mode), content)| (path, File { mode, content });
    Ok(files.map(file).collect())
}

/// A path that isn't the same as before, and what happened to it, or why it can't be checked.
pub type Change = (String, Result<&'static str, &'static str>);

/// The id of a commit, its message, and what it changed.
pub type Commit = (String, String, Vec<Change>);

/// Compares pairs of commits. A `.gitmodules` file could hide a repository inside this one.
const DIFF: &str = "diff-tree --stdin --always -r -z --raw --no-renames --ignore-submodules=none";

/// Every commit after `base` up to `last`, the oldest first. Gives `None` if they don't stand in
/// one line behind `base`. Git can be told to make up another history, so this reads what each
/// commit itself says.
pub fn history(dir: &Path, base: &str, last: &str) -> Result<Option<Vec<Commit>>, String> {
    let ids = git(dir, &["rev-list", last, &format!("^{base}")], String::new())?;
    let ids = Vec::from_iter(String::from_utf8_lossy(&ids).lines().map(str::to_string));
    let mut commits = Vec::new();
    let mut pairs = String::new();
    let mut next = last.to_string();
    for (id, commit) in ids.iter().zip(objects(dir, &ids)?) {
        let (about, message) = text(&commit, id)?.split_once("\n\n").unwrap_or_default();
        let lines = about.lines();
        let parents = Vec::from_iter(lines.filter_map(|line| line.strip_prefix("parent ")));
        if *id != next || parents.len() != 1 {
            return Ok(None);
        }
        next = parents[0].to_string();
        pairs += &format!("{id} {next}\n");
        let message = message.trim_matches('\n').to_string();
        commits.push((id.clone(), message, Vec::new()));
    }

    let mut parts = entries(dir, DIFF, pairs)?.into_iter();
    let mut count = 0;
    while let Some(part) = parts.next() {
        // First the id of the next commit, and then two parts for each of its files.
        if !part.starts_with(b":") {
            count += 1;
            continue;
        }
        let about = String::from_utf8_lossy(&part);
        let path = parts.next().unwrap_or_default();
        let what = match about.chars().last() {
            Some('A') => ADDED,
            Some('D') => REMOVED,
            _ => CHANGED,
        };
        let what = trouble(&about, &path).map_or(Ok(what), Err);
        let path = String::from_utf8_lossy(&path).into_owned();
        commits[count - 1].2.push((path, what));
    }
    commits.reverse();
    Ok((next == base).then_some(commits))
}

/// The paths that aren't the same in both.
pub fn differences(old: &Files, new: &Files) -> Vec<Change> {
    let what = |path: &String| match (old.get(path), new.get(path)) {
        (None, _) => Some(ADDED),
        (_, None) => Some(REMOVED),
        (old, new) => (old != new).then_some(CHANGED),
    };
    let paths = BTreeSet::from_iter(old.keys().chain(new.keys())).into_iter();
    let changes = paths.filter_map(|path| Some((path.clone(), Ok(what(path)?))));
    changes.collect()
}

/// The path of every file that git tracks, also if it's gone, and of every new one that it doesn't
/// ignore. Only the `.gitignore` files count, because nobody else sees what your own settings
/// ignore.
pub fn names(dir: &Path, outside: &Folders) -> Result<BTreeSet<String>, String> {
    // With `core.worktree`, git can take another folder for the one with the files, and then it
    // shows nothing and says that all went well.
    let place = ["rev-parse", "--is-inside-work-tree", "--show-prefix"];
    if git(dir, &place, String::new())? != b"true\n\n" {
        return Err("this isn't the top folder of a git repository".into());
    }
    let mut ask = "ls-files -z -t --stage --others --exclude-per-directory=.gitignore".to_string();
    for name in &outside.0 {
        // Git doesn't even open this folder. With a `\` before it, no sign in a name is special.
        let plain: String = name.chars().flat_map(|c| ['\\', c]).collect();
        ask += &format!(" --exclude=/{plain}/");
    }
    let files = list(dir, &ask, outside)?.into_iter();
    Ok(files.map(|(_, path)| path).collect())
}

/// The files in the folder whose path is `wanted`, every link, and a file that has the name of an
/// `outside` folder. They're read from the disk, because git can be told to look away.
pub fn current(
    dir: &Path,
    outside: &Folders,
    wanted: impl Fn(&str) -> bool,
) -> Result<Files, String> {
    let mut files = Files::new();
    let mut disk = Disk::default();
    let paths = names(dir, outside)?.into_iter();
    for path in paths.chain(outside.0.iter().cloned()) {
        // Git still tracks it, but it's gone, or something else has taken its place.
        let kind = disk.kind(dir, &path)?;
        let is_link = kind.is_some_and(|kind| kind.is_symlink());
        let is_wanted = wanted(&path) || outside.of(&path).is_some();
        if is_link || is_wanted && kind.is_some_and(|kind| kind.is_file()) {
            let file = on_disk(&dir.join(&path), is_link);
            let file = file.map_err(|why| format!("can't read {path}: {why}"))?;
            files.insert(path, file);
        }
    }
    Ok(files)
}

/// Whether this is one of these paths, with exactly the same letters, and a real file.
pub fn has(dir: &Path, names: &BTreeSet<String>, path: &str) -> bool {
    names.contains(path) && Disk::default().is(dir, path, FileType::is_file)
}

fn on_disk(place: &Path, is_link: bool) -> io::Result<File> {
    let content = if is_link {
        fs::read_link(place).map(|to| to.into_os_string().into_vec())
    } else {
        fs::read(place)
    };
    let mode = fs::symlink_metadata(place).map(|about| match about.permissions().mode() & 0o100 {
        _ if is_link => LINK.to_string(),
        0 => "100644".to_string(),
        _ => "100755".to_string(),
    });
    mode.and_then(|mode| content.map(|content| File { mode, content }))
}
