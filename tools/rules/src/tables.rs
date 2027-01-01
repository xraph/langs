//! Tables in markdown.

/// The cells of each row. The first row is the heading.
pub type Table = Vec<Vec<String>>;

/// Every table in the text. A row that belongs to no table is an error, because an empty line in
/// the middle of a table would hide the rows after it. So is everything else that somebody could
/// take for a table and this doesn't. Blocks of code are no tables.
pub fn tables(path: &str, text: &str) -> Result<Vec<Table>, String> {
    let mut tables = Vec::new();
    let mut lines = text.lines().enumerate().peekable();
    let mut code = None;
    while let Some((at, line)) = lines.next() {
        code = match (code, fence(line)) {
            (Some(old), Some((new, after))) if new.starts_with(old) && after.is_empty() => None,
            (None, new) => new.map(|(marks, _)| marks),
            (old, _) => old,
        };
        if code.is_some() {
            continue;
        }
        let wrong = |at: usize, why| Err(format!("{path} line {} {why}", at + 1));
        let row = line.trim_start();
        let quoted = row.trim_start_matches(|c: char| c == '>' || c.is_whitespace());
        if row.starts_with('>') && (quoted.starts_with('|') || is_border(quoted)) {
            return wrong(at, "is a table in a quote");
        }
        let has_border = lines.next_if(|(_, under)| is_border(under)).is_some();
        match (row.starts_with('|'), has_border) {
            (true, true) => {}
            (false, false) => continue,
            _ => return wrong(at, "is a row without a table, or without its first `|`"),
        }
        let mut table = vec![cells(line)];
        while let Some((_, row)) = lines.next_if(|(_, row)| row.trim_start().starts_with('|')) {
            table.push(cells(row));
        }
        if let Some((at, _)) = lines.next_if(|(_, next)| !next.trim().is_empty()) {
            return wrong(at, "comes right after a table, but it has no first `|`");
        }
        tables.push(table);
    }
    let open = code.map(|_| format!("{path} has code that never ends"));
    open.map_or(Ok(tables), Err)
}

/// The marks that begin or end a block of code, and what comes after them.
pub(crate) fn fence(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start_matches(' ');
    let mark = rest.chars().next().filter(|c| ['`', '~'].contains(c))?;
    let after = rest.trim_start_matches(mark);
    let marks = &rest[..rest.len() - after.len()];
    // Code in a sentence can begin a line too, but then its end is in the same line.
    let in_sentence = mark == '`' && after.contains('`');
    let is_one = line.len() - rest.len() < 4 && marks.len() > 2 && !in_sentence;
    is_one.then_some((marks, after.trim()))
}

/// The line under the heading.
fn is_border(line: &str) -> bool {
    let dashes = |cell: &String| cell.contains('-') && cell.trim_matches([':', '-']).is_empty();
    line.contains('|') && cells(line).iter().all(dashes)
}

fn cells(line: &str) -> Vec<String> {
    // The first and the last border may be missing, and `\|` is no border.
    let line = line.trim().replace(r"\|", "\0");
    let line = line.strip_prefix('|').unwrap_or(&line);
    let line = line.strip_suffix('|').unwrap_or(line);
    Vec::from_iter(line.split('|').map(|cell| cell.trim().replace('\0', "|")))
}

/// The words of a cell without the marks for `code`, **bold**, *slanted* and [links](to).
pub fn plain(text: &str) -> String {
    let mut words = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let run = rest.len() - rest.trim_start_matches(first).len();
        let marked = link(rest).or_else(|| marked(rest, first, run));
        let (more, after) = marked.unwrap_or((rest[..run].into(), &rest[run..]));
        words += &more;
        rest = after;
    }
    words
}

/// The words inside of the marks that `rest` begins with, and what comes after them. They end
/// where the same number of marks comes again. A `*` next to a space is only a star.
fn marked(rest: &str, mark: char, run: usize) -> Option<(String, &str)> {
    let code = mark == '`';
    let (marks, more) = rest.split_at(run);
    let ends = |at: &usize| {
        let (inside, after) = (&more[..*at], &more[at + run..]);
        let is_whole = !inside.ends_with(mark) && !after.starts_with(mark);
        is_whole && (code || inside.trim() == inside)
    };
    let mut found = more.match_indices(marks).map(|(at, _)| at);
    let end = found.find(ends).filter(|_| code || mark == '*')?;
    let inside = &more[..end];
    let words = if code { inside.into() } else { plain(inside) };
    Some((words, &more[end + run..]))
}

/// The label of a link at the start of the text, and what comes after the link.
fn link(rest: &str) -> Option<(String, &str)> {
    let (label, more) = rest.strip_prefix('[')?.split_once("](")?;
    let (_, after) = more.split_once(')')?;
    (!label.contains(']')).then(|| (plain(label), after))
}
