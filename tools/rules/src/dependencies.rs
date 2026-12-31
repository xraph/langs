//! `rules dependencies`: every crate from outside is approved, with exactly the licence it has.

use crate::metadata::{Package, packages};
use crate::{Report, conf::Conf, disk::Disk, licence, options::Options};
use std::{fs, fs::FileType, path::Path};

/// What cargo calls crates.io, however it reads it.
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    Options::read(args, [&[]; 3])?;
    let conf = Conf::read(dir)?;
    let packages = packages(dir)?;
    let outside = || packages.values().filter(|package| !package.member);
    let root = fs::canonicalize(dir).unwrap_or_default();
    let is_from = |package: &Package, folder: &Option<String>| match folder {
        Some(folder) => package.source.is_empty() && is_real(&root, folder, &package.manifest),
        None => package.source == CRATES_IO,
    };

    for package in outside() {
        let name = format!("{} {}", package.name, package.version);
        for used in package.uses.iter().map(|key| &packages[key]) {
            if used.member {
                let used = &used.name;
                report.broken(format!("{name} uses {used}, a crate of the workspace"));
            }
        }
        let lines = conf.dependencies.iter();
        let mut lines = lines.filter(|(it, _, from)| *it == package.name && is_from(package, from));
        if !is_from(package, &None) && lines.clone().next().is_none() {
            let but = "and no `path_dependency` line has its folder";
            report.broken(format!("{name} isn't from crates.io, {but}"));
        }
        let licence = &package.licence;
        if licence.is_empty() {
            report.broken(format!("{name} has no licence"));
            continue;
        }
        if !lines.any(|(_, approved, _)| approved == licence) {
            report.broken(format!("{name} isn't approved with the licence {licence}"));
        }
        let holds = licence::is_fine(licence, &conf.licences);
        if holds != Some(true) {
            let why = holds.map_or("makes no sense", |_| "isn't fine");
            report.broken(format!("{name} has a licence that {why}: {licence}"));
        }
    }
    for (name, licence, from) in &conf.dependencies {
        let is_it = |it: &Package| it.name == *name && it.licence == *licence && is_from(it, from);
        let place = from.as_deref().unwrap_or("crates.io");
        let is_in = |one: &&Package| {
            one.member && from.is_some() && Path::new(&one.manifest).starts_with(place)
        };
        let mut taken = packages.values().filter(is_in).peekable();
        if taken.peek().is_none() && !outside().any(is_it) {
            let line = format!("{name} from {place} is approved with {licence}");
            report.broken(format!("{line}, but isn't used"));
        }
        for Package { name, .. } in taken {
            let line = format!("{name} in {place} is a crate of the workspace");
            report.broken(format!("{line}, but belongs under `exclude` in Cargo.toml"));
        }
    }
    Ok(())
}

/// Whether this `Cargo.toml` is right in the folder, with every name as the disk spells it and
/// without a link on the way. Both are seen from `here`.
fn is_real(here: &Path, folder: &str, manifest: &str) -> bool {
    let root = here.ancestors().nth(folder.matches("../").count());
    let file = manifest.trim_start_matches("../");
    let is_there = |root| Disk::default().is(root, file, FileType::is_file);
    manifest == format!("{folder}/Cargo.toml") && root.is_some_and(is_there)
}
