//! Licence texts, such as `MIT OR (Apache-2.0 WITH LLVM-exception AND Zlib)`.

use std::{iter::Peekable, vec::IntoIter};

type Words = Peekable<IntoIter<String>>;

/// Whether some choice in this text uses only licences from `fine`. Gives `None` if the text
/// makes no sense.
pub fn is_fine(text: &str, fine: &[String]) -> Option<bool> {
    let mut words = split(text);
    let answer = joined(&mut words, fine, "OR")?;
    words.next().is_none().then_some(answer)
}

/// The one licence this text names, if that's all it does.
pub fn only_name(text: &str) -> Option<String> {
    let mut words = split(text);
    let name = name(&mut words)?;
    words.next().is_none().then_some(name)
}

fn split(text: &str) -> Words {
    let text = text.replace('/', " OR ");
    let text = text.replace('(', " ( ").replace(')', " ) ");
    let words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    words.into_iter().peekable()
}

/// Everything up to the end or a `)`. `AND` holds its names together closer than `OR` does.
fn joined(words: &mut Words, fine: &[String], sign: &str) -> Option<bool> {
    let part = |words: &mut Words| match sign {
        "OR" => joined(words, fine, "AND"),
        _ => one(words, fine),
    };
    let mut parts = vec![part(words)?];
    while words.next_if(|word| word == sign).is_some() {
        parts.push(part(words)?);
    }
    let any = sign == "OR";
    Some(parts.contains(&any) == any)
}

fn one(words: &mut Words, fine: &[String]) -> Option<bool> {
    if words.next_if(|word| word == "(").is_some() {
        let answer = joined(words, fine, "OR")?;
        return (words.next()? == ")").then_some(answer);
    }
    Some(fine.contains(&name(words)?))
}

/// `A`, or `A WITH B`, which is one name.
fn name(words: &mut Words) -> Option<String> {
    let is_name = |word: &String| !["OR", "AND", "WITH", "(", ")"].contains(&word.as_str());
    let mut name = words.next_if(is_name)?;
    if words.next_if(|word| word == "WITH").is_some() {
        name = format!("{name} WITH {}", words.next_if(is_name)?);
    }
    Some(name)
}
