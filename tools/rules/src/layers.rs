//! `rules layers`: a crate uses only crates of its own layer or a lower one.

use crate::conf::{Conf, FILE};
use crate::{Report, git, metadata, options::Options};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    Options::read(args, [&[]; 3])?;
    let mut layers: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    let conf = Conf::read(dir)?;
    for (number, name) in conf.layers {
        layers.entry(name).or_default().insert(number);
    }
    let packages = metadata::packages(dir)?;
    let members = || packages.iter().filter(|(_, package)| package.member);

    // Nobody would check a crate that begins in another place, or see that it changes.
    let names = git::names(dir, &conf.outside)?;
    for one in packages.values() {
        let folder = one.manifest.trim_end_matches("Cargo.toml");
        let is_closed = conf.closed.0.contains(folder.trim_end_matches('/'));
        if !one.member && !is_closed {
            continue;
        }
        let targets = one.targets.iter().map(|(kind, file)| (&**kind, file));
        for (kind, file) in [("", &one.manifest)].into_iter().chain(targets) {
            let is_rust = file.strip_suffix(".rs").is_some();
            let is_right = match kind {
                "" => true,
                "custom-build" => *file == format!("{folder}build.rs"),
                "test" | "example" | "bench" => is_rust,
                _ => is_rust && file.starts_with(&format!("{folder}src/")),
            };
            let why = if !file.starts_with(folder) {
                "isn't in its folder"
            } else if one.member && conf.closed.of(file).is_some() {
                "is in a folder of another project"
            } else if (one.member || !folder.starts_with("../")) && !git::has(dir, &names, file) {
                // Git has nothing of an approved crate that's next to this repository.
                "is no real file that git has under this name"
            } else if one.member && !is_right {
                "isn't a `.rs` file where cargo looks for one"
            } else {
                continue;
            };
            let name = &one.name;
            report.broken(format!("{name} is built from {file}, and that {why}"));
        }
    }

    // The crates that stand in exactly one layer. The others are reported already.
    let mut layer = BTreeMap::new();
    for (key, crate_) in members() {
        let numbers = layers.remove(&crate_.name).unwrap_or_default();
        match Vec::from_iter(numbers)[..] {
            [number] => _ = layer.insert(key, number),
            [] => report.broken(format!("{} is in no layer", crate_.name)),
            _ => report.broken(format!("{} is in more than one layer", crate_.name)),
        }
    }
    for name in layers.keys() {
        report.broken(format!("{name} is in {FILE}, but not in the workspace"));
    }
    for (key, crate_) in members().filter(|(key, _)| layer.contains_key(key)) {
        let (user, low) = (&crate_.name, layer[key]);
        for key in &crate_.uses {
            if let Some(high) = layer.get(key).filter(|high| low < **high) {
                let used = &packages[key].name;
                report.broken(format!("{user} ({low}) uses {used} ({high})"));
            }
        }
    }
    Ok(())
}
