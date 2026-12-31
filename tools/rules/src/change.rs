//! `rules change`: what each commit may do, what isn't committed, and which level a change needs.

use crate::conf::{Conf, FILE, Folders, NO_FOLDER};
use crate::git::{self, ADDED, Change, Commit, differences};
use crate::{Report, options::Options};
use std::{collections::BTreeSet, path::Path};

pub fn check(args: &[String], dir: &Path, report: &mut Report) -> Result<(), String> {
    let options = Options::read(args, [&["--allow-outside"], &["--base", "--level"], &[]])?;
    let allows_outside = options.needed("--allow-outside").is_ok();
    let base = git::commit(dir, &options.needed("--base")?[0])?;
    let last = git::commit(dir, "HEAD")?;
    let level = options.needed("--level").ok().map(|level| &*level[0]);
    if level.is_some_and(|level| !["A", "B", "C"].contains(&level)) {
        return Err("--level is A, B or C".into());
    }

    let Some(mut commits) = git::history(dir, &base, &last)? else {
        let why = "there's a merge since then, or today's commit doesn't come after it";
        report.broken(format!("not one straight line from {base}: {why}"));
        return Ok(());
    };

    let (conf, outsides) = settings(dir, &base, &commits)?;
    let today = &outsides[commits.len()];

    // What isn't committed is the last step, and nobody can have approved it.
    let kinds = ["tests", "protected", "critical"];
    let is_wanted = |path: &str| {
        let is_guarded = kinds.iter().any(|kind| conf.guards(kind, path));
        allows_outside || is_guarded || today.of(path).is_some()
    };
    let now = git::current(dir, today, is_wanted)?;
    let committed = git::committed(dir, &last, today, is_wanted)?;
    for name in now.keys().chain(committed.keys()) {
        if today.of(name).is_some() {
            report.broken(format!("{name} {NO_FOLDER}"));
        }
    }
    let before = git::committed(dir, &base, &conf.outside, |_| false)?;
    for (path, file) in &now {
        if before.get(path) != Some(file) && file.leads_away(dir, path) {
            report.broken(format!("{path} is a new link, and git can't see behind it"));
        }
    }
    let changes = differences(&committed, &now);
    commits.push((String::new(), String::new(), changes));

    let mut critical = BTreeSet::new();
    // What a commit could mix, and whether there's a file of ours in it. What isn't committed has
    // no other files, only things that took the place of a folder.
    let none = &Folders::default();
    let named = |id: &str| if id.is_empty() { none } else { &conf.outside };
    let has_ours =
        |(id, _, changes): &Commit| changes.iter().any(|one| named(id).of(&one.0).is_none());
    let is_all_mixed = allows_outside && commits.iter().any(has_ours);
    for (commit, before) in commits.iter().zip(&outsides) {
        let (id, message, changes) = commit;
        let place = id.get(..12).map(|id| format!("commit {id}"));
        let place = place.unwrap_or("the uncommitted changes".into());
        let subject = message.lines().next().unwrap_or_default();
        let for_tests = subject.starts_with("tests:");
        let told = for_tests.then(|| format!("{place}: {subject}"));
        report.notes.extend(told);

        // Without the flag, only a folder that was `outside` before this commit is free.
        let all = named(id);
        let free = if allows_outside { all } else { before };
        let is_judged = |one: &&Change| free.of(&one.0).is_none();
        let judged = Vec::from_iter(changes.iter().filter(is_judged));
        let is_theirs = judged.is_empty() && !changes.is_empty();

        let mixes = |folder| format!("{place} mixes outside folder {folder} with engine files");
        let stays = |folder| format!("{place} touches only outside folder {folder}");
        if has_ours(commit) || is_all_mixed {
            report.broken.extend(all.folders(changes).iter().map(mixes));
        } else if is_theirs && !allows_outside {
            report.notes.extend(free.folders(changes).iter().map(stays));
        }

        // Approvals in a commit that only touches free folders are for the other project.
        let approved = approvals(if is_theirs { "" } else { message });
        let approves = |path| format!("{place} approves {path}");
        report.notes.extend(approved.iter().map(approves));

        let mut needed = BTreeSet::new();
        for (path, what) in judged {
            let what = what.map_err(|why| format!("{path} {why}"))?;
            let holds_tests = conf.guards("tests", path);
            if holds_tests && !for_tests {
                let who = "only a commit whose subject begins with `tests:` may touch it";
                report.broken(format!("{path} {what} in {place}, and {who}"));
            }
            let is_older = holds_tests && for_tests && what != ADDED;
            if is_older || conf.guards("protected", path) {
                needed.insert(path.as_str());
            }
            if conf.guards("critical", path) {
                critical.insert(path.as_str());
            }
        }
        for path in needed.difference(&approved) {
            report.broken(format!("{path} changed without an approval in {place}"));
        }
        for path in approved.difference(&needed) {
            report.broken(format!("{path} is approved in {place}, but without need"));
        }
    }

    let Some(level) = level else {
        let paths = Vec::from_iter(critical).join(", ");
        let why = format!("level A, because of {paths}");
        let fine = "any level is fine".to_string();
        report.notes.push(if paths.is_empty() { fine } else { why });
        return Ok(());
    };
    for path in critical.iter().filter(|_| level != "A") {
        report.broken(format!("{path} is critical, so level {level} isn't enough"));
    }
    Ok(())
}

/// The settings since `base`, those of every commit and those in the folder together. That way
/// nobody can take a line out and then change what it guarded. Then the `outside` folders as each
/// commit found them, and at the end those of today's commit.
fn settings(dir: &Path, base: &str, commits: &[Commit]) -> Result<(Conf, Vec<Folders>), String> {
    let mut all = Conf::read(dir)?;
    let mut outsides = Vec::new();
    let ids = commits.iter().map(|(id, ..)| id.as_str());
    for id in [base].into_iter().chain(ids) {
        let files = git::committed(dir, &format!("{id} {FILE}"), &Folders::default(), |_| true);
        let one = files.and_then(|files| {
            let text = match files.first_key_value() {
                Some((path, file)) if path == FILE => file.text(FILE)?,
                Some(_) => return Err(format!("{FILE} is a folder")),
                None => "",
            };
            all.add(text)?;
            Conf::parse(text)
        });
        // Today's file can be fine, so nobody would know where to look.
        let one = one.map_err(|why| format!("{why}, in commit {}", &id[..12]))?;
        outsides.push(one.outside);
    }
    Ok((all, outsides))
}

/// The paths in the lines `Approve: <path>` of a message. They count only in its last paragraph,
/// if it isn't the only one, and if every line there looks like `Word: text`.
fn approvals(message: &str) -> BTreeSet<&str> {
    let (_, paragraph) = message.rsplit_once("\n\n").unwrap_or_default();
    let is_sign = |c: char| c != '-' && !c.is_alphanumeric();
    let is_other = |line: &str| {
        let (word, text) = line.split_once(": ").unwrap_or_default();
        word.is_empty() || word.contains(is_sign) || text.is_empty()
    };
    let none = paragraph.split('\n').any(is_other);
    let lines = paragraph.split('\n').filter(|_| !none);
    let paths = lines.filter_map(|line| line.strip_prefix("Approve: "));
    paths.collect()
}
