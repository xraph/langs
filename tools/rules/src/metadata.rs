//! What cargo says about the crates of a workspace and everything they use.

use crate::output;
use std::collections::{BTreeMap, BTreeSet};
use std::{
    fs,
    iter::Peekable,
    path::{Path, PathBuf},
    str::Chars,
    sync::LazyLock,
};

pub struct Package {
    pub name: String,
    pub version: String,
    /// Empty if it has none.
    pub licence: String,
    /// Where cargo has it from. It's empty for a folder.
    pub source: String,
    /// Where its `Cargo.toml` is, seen from the folder that rules runs on: `crates/a/Cargo.toml`,
    /// or `../a/Cargo.toml`.
    pub manifest: String,
    /// The kind of its library, and of each program, test, example and so on, and where the first
    /// file is.
    pub targets: Vec<(String, String)>,
    /// Whether it's a crate of the workspace.
    pub member: bool,
    /// The keys of the crates it uses directly, for any system and any purpose.
    pub uses: Vec<String>,
}

const ASK: &str = "metadata --format-version=1 --manifest-path=Cargo.toml --all-features \
    --locked --offline";

/// Every crate of the workspace and every crate those use, optional ones too. Two versions of
/// a crate have two keys.
pub fn packages(dir: &Path) -> Result<BTreeMap<String, Package>, String> {
    let text = output(dir, "cargo", &Vec::from_iter(ASK.split(' ')), String::new())?;
    let text = String::from_utf8(text).unwrap_or_default();
    let mut chars = text.trim().chars().peekable();
    // Something after the end is as wrong as an end that's missing.
    let all = value(&mut chars).filter(|_| chars.next().is_none());
    let all = all.unwrap_or_default();
    let members = all.get("workspace_members").list.iter().flatten();
    let members: Vec<String> = members.map(|id| id.text.clone()).collect();
    let packages = all.get("packages").list.iter().flatten();
    let ids = BTreeSet::from_iter(packages.clone().map(|one| one.get("id").text.clone()));

    // Every crate has to be there twice, with what it is and with what it uses. A gap would look
    // like a crate that uses nothing.
    let mut uses = BTreeMap::new();
    for node in all.get("resolve").get("nodes").list.iter().flatten() {
        if let Some(deps) = &node.get("deps").list {
            let deps: Vec<String> = deps.iter().map(|dep| dep.get("pkg").text.clone()).collect();
            uses.insert(node.get("id").text.clone(), deps);
        }
    }
    let mut named = members.iter().chain(uses.values().flatten());
    if members.is_empty() || !uses.keys().eq(&ids) || !named.all(|id| ids.contains(id)) {
        return Err("cargo shows no crates here, or in a way that rules doesn't know".into());
    }
    // Cargo prints whole paths, without links in the way to this folder.
    let root = fs::canonicalize(dir).unwrap_or_default();
    let first = |target: &Json| {
        let kind = target.get("kind").list.iter().flatten().next();
        let kind = kind.map_or_default(|kind| kind.text.clone());
        (kind, place(&root, &target.get("src_path").text))
    };
    let packages = packages.map(|one| {
        let id = one.get("id").text.clone();
        let licence = one.get("license").text.split_whitespace();
        let targets = one.get("targets").list.iter().flatten();
        let package = Package {
            name: one.get("name").text.clone(),
            version: one.get("version").text.clone(),
            licence: Vec::from_iter(licence).join(" "),
            source: one.get("source").text.clone(),
            manifest: place(&root, &one.get("manifest_path").text),
            targets: targets.map(first).collect(),
            member: members.contains(&id),
            uses: uses[&id].clone(),
        };
        (id, package)
    });
    Ok(packages.collect())
}

/// This path as it's seen from the folder `root`. Cargo leaves a `..` in it only right after the
/// folder of a crate, so it's the way back, unless that folder is a link. Then its `Cargo.toml`
/// is no real file either, and that's reported.
fn place(root: &Path, path: &str) -> String {
    let mut plain = PathBuf::new();
    for part in Path::new(path) {
        if part == ".." {
            plain.pop();
        } else {
            plain.push(part);
        }
    }
    let seen = root.ancestors().enumerate().find_map(|(up, folder)| {
        let rest = plain.strip_prefix(folder).ok()?;
        Some(format!("{}{}", "../".repeat(up), rest.display()))
    });
    seen.unwrap_or_default()
}

/// One value. Numbers, `true`, `false` and `null` have nothing in here, because nobody needs them.
#[derive(Default)]
struct Json {
    fields: BTreeMap<String, Json>,
    list: Option<Vec<Json>>,
    text: String,
}

impl Json {
    fn get(&self, name: &str) -> &Json {
        static NOTHING: LazyLock<Json> = LazyLock::new(Json::default);
        self.fields.get(name).unwrap_or(&NOTHING)
    }
}

/// Reads one value as cargo writes it, without spaces. Gives `None` if it isn't closed. Cargo is
/// trusted with commas and colons.
fn value(chars: &mut Peekable<Chars>) -> Option<Json> {
    let mut json = Json::default();
    match chars.next()? {
        '"' => json.text = string(chars)?,
        '[' => {
            let list = json.list.insert(Vec::new());
            while chars.next_if_eq(&']').is_none() {
                list.push(value(chars)?);
                chars.next_if_eq(&',');
            }
        }
        '{' => {
            while chars.next_if_eq(&'}').is_none() {
                chars.next_if_eq(&'"');
                let name = string(chars)?;
                chars.next_if_eq(&':');
                json.fields.insert(name, value(chars)?);
                chars.next_if_eq(&',');
            }
        }
        _ => while chars.next_if(|c| !",]}".contains(*c)).is_some() {},
    }
    Some(json)
}

/// Reads the rest of a string, after its first quote.
fn string(chars: &mut Peekable<Chars>) -> Option<String> {
    let mut text = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(text),
            '\\' if chars.next_if_eq(&'u').is_some() => {
                let code: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&code, 16).ok();
                text.push(code.and_then(char::from_u32).unwrap_or('\u{fffd}'));
            }
            '\\' => {
                let c = chars.next()?;
                let at = "nrtbf".find(c);
                text.push(at.map_or(c, |at| ['\n', '\r', '\t', '\u{8}', '\u{c}'][at]));
            }
            c => text.push(c),
        }
    }
}
