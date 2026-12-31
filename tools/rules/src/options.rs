//! The words after a command.

use std::{collections::BTreeMap, iter};

/// Each option with its values.
pub struct Options(BTreeMap<String, Vec<String>>);

impl Options {
    /// `kinds` has the names of all options: those without a value, those with one, and those that
    /// can have several or be repeated.
    pub fn read(args: &[String], kinds: [&[&str]; 3]) -> Result<Options, String> {
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut args = args.iter().peekable();
        while let Some(name) = args.next() {
            let kind = kinds.iter().position(|one| one.contains(&name.as_str()));
            let kind = kind.ok_or(format!("`{name}` doesn't belong here"))?;
            let values = iter::from_fn(|| args.next_if(|word| !word.starts_with("--")));
            let values: Vec<String> = values.cloned().collect();
            let (is_new, count) = (!found.contains_key(name), values.len());
            if ![is_new && count == 0, is_new && count == 1, count > 0][kind] {
                let takes = ["no value, and once", "one value, and once", "a value"][kind];
                return Err(format!("{name} takes {takes}"));
            }
            found.entry(name.clone()).or_default().extend(values);
        }
        Ok(Options(found))
    }

    /// The values of an option that has to be there.
    pub fn needed(&self, name: &str) -> Result<&[String], String> {
        let values = self.0.get(name).map(Vec::as_slice);
        values.ok_or(format!("{name} is missing"))
    }
}
