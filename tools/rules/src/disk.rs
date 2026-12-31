//! What's in the folders on the disk, with every name spelled the way the disk spells it.

use std::ffi::{OsStr, OsString};
use std::fs::{DirEntry, FileType, read_dir};
use std::{collections::BTreeMap, path::Path};

pub type Folder = BTreeMap<OsString, FileType>;

/// Remembers the folders it has read.
#[derive(Default)]
pub struct Disk(BTreeMap<String, Folder>);

impl Disk {
    /// Everything right inside this folder. The one that rules runs on is an empty path.
    pub fn folder(&mut self, dir: &Path, path: &str) -> Result<&Folder, String> {
        if !self.0.contains_key(path) {
            let named = |entry: DirEntry| entry.file_type().map(|kind| (entry.file_name(), kind));
            let entries = read_dir(dir.join(path));
            let folder = entries.and_then(|all| all.map(|entry| entry.and_then(named)).collect());
            let folder = folder.map_err(|why| format!("can't read the folder {path}: {why}"))?;
            self.0.insert(path.to_string(), folder);
        }
        Ok(&self.0[path])
    }

    /// Whether there's something at this path, and it's of this kind itself, and not as a link.
    pub fn is(&mut self, dir: &Path, path: &str, wanted: fn(&FileType) -> bool) -> bool {
        matches!(self.kind(dir, path), Ok(Some(kind)) if wanted(&kind))
    }

    /// What's at this path, or `None` if there's nothing. A Mac would also open `Check.sh` as
    /// `check.sh`, and every system follows a link to a folder. Here neither counts.
    pub fn kind(&mut self, dir: &Path, path: &str) -> Result<Option<FileType>, String> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        if !folder.is_empty() && !self.kind(dir, folder)?.is_some_and(|kind| kind.is_dir()) {
            return Ok(None);
        }
        Ok(self.folder(dir, folder)?.get(OsStr::new(name)).copied())
    }
}
