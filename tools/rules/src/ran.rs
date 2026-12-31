//! What `cargo test` printed: which programs ran, and what each of their tests gave.

/// One program with tests, or the examples in the documentation of one crate.
pub struct Program<'a> {
    /// Its file, seen from the folder of its crate, or `Doc-tests` and the name of the crate.
    pub name: String,
    parts: Vec<Part<'a>>,
}

/// From `running 2 tests` to `test result: ...`.
#[derive(Default)]
struct Part<'a> {
    count: usize,
    results: Vec<Outcome<'a>>,
    /// What stands after `test result: `. There's nothing if the program ended before that.
    ends: Vec<&'a str>,
}

/// The name of a test, and `ok`, `FAILED` or `ignored`.
type Outcome<'a> = (&'a str, &'a str);

/// Every program in the output. A line that means nothing here is one that a test printed.
pub fn programs(text: &str) -> Vec<Program<'_>> {
    let mut programs: Vec<Program> = Vec::new();
    for line in text.lines() {
        let running = line.strip_prefix("     Running ");
        let file = running.and_then(|line| line.split_once(".rs ("));
        let file = file.map(|(file, _)| format!("{}.rs", file.trim_start_matches("unittests ")));
        let examples = line.starts_with("   Doc-tests ");
        if let Some(name) = file.or(examples.then(|| line.trim().to_string())) {
            let parts = Vec::new();
            programs.push(Program { name, parts });
        } else if let Some(program) = programs.last_mut() {
            if let Some(count) = count(line) {
                let part = Part::default();
                program.parts.push(Part { count, ..part });
            } else if let Some(part) = program.parts.last_mut() {
                part.results.extend(outcome(line));
                part.ends.extend(line.strip_prefix("test result: "));
            }
        }
    }
    programs
}

impl<'a> Program<'a> {
    pub fn has_examples(&self) -> bool {
        self.name.starts_with("Doc-tests ")
    }

    pub fn results(&self) -> impl Iterator<Item = &Outcome<'a>> {
        self.parts.iter().flat_map(|part| &part.results)
    }

    /// Whether it came to its end, left nothing out, and nothing failed. Examples can have a
    /// second part, for those that mustn't compile.
    pub fn is_fine(&self) -> bool {
        let most = if self.has_examples() { 2 } else { 1 };
        let is_fine = |part: &Part| {
            let number = |word| part.results.iter().filter(|(_, is)| *is == word).count();
            let [ran, off] = ["ok", "ignored"].map(number);
            let sum = format!("{ran} passed; 0 failed; {off} ignored; 0 measured; 0 filtered out;");
            let ends = part.ends.concat().starts_with(&format!("ok. {sum}"));
            ends && [ran + off, part.results.len(), part.ends.len()] == [part.count, part.count, 1]
        };
        (1..=most).contains(&self.parts.len()) && self.parts.iter().all(is_fine)
    }
}

/// The number in `running 2 tests`.
fn count(line: &str) -> Option<usize> {
    let (count, rest) = line.strip_prefix("running ")?.split_once(" test")?;
    ["", "s"].contains(&rest).then(|| count.parse().ok())?
}

/// Reads `test a::adds ... ok` and `test slow ... ignored, takes long`.
fn outcome(line: &str) -> Option<Outcome<'_>> {
    let (name, word) = line.strip_prefix("test ")?.split_once(" ... ")?;
    let word = word.split(',').next().unwrap_or(word);
    let known = ["ok", "FAILED", "ignored"].contains(&word);
    known.then_some((name, word))
}
