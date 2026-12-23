//! The done-point proof file of one item: `done.d/<ID>.toml`.
//!
//! The pull-request gate, the review question and the note of a landed part all read it here.

use crate::changelog_docs::git;
use std::path::Path;

/// The folder that holds one proof file per item.
pub const DIR: &str = "done.d";

/// One done point as the proof file states it.
#[derive(Debug, PartialEq, Eq)]
pub struct Point {
    pub text: String,
    /// `proved`, `live` or `missing`.
    pub state: String,
    /// `path::test_or_function` for a proved point, the fact to read for a live one.
    pub proof: String,
}

/// The path of an item's proof file, named by the part of the key after the project.
pub fn file_of(key: &str) -> String {
    let id = key.split_once(':').map_or(key, |(_, id)| id);
    format!("{DIR}/{id}.toml")
}

/// Compare points word for word, ignoring line wraps and the closing punctuation.
pub fn normalize(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches(['.', ';', ' ']).to_owned()
}

/// Split a done text at semicolons and sentence ends outside brackets and code spans.
pub fn points(done: &str) -> Vec<String> {
    let chars: Vec<char> = done.chars().collect();
    let (mut found, mut current) = (Vec::new(), String::new());
    let (mut depth, mut code) = (0_usize, false);
    for (index, &c) in chars.iter().enumerate() {
        current.push(c);
        match c {
            '`' => code = !code,
            '(' | '[' if !code => depth += 1,
            ')' | ']' if !code => depth = depth.saturating_sub(1),
            _ => {}
        }
        let rest = &chars[index + 1..];
        let sentence_end = matches!(c, '.' | '!' | '?')
            && rest.first().is_some_and(|next| next.is_whitespace())
            && rest
                .iter()
                .find(|next| !next.is_whitespace())
                .is_some_and(|next| next.is_uppercase());
        if !code && depth == 0 && (c == ';' || sentence_end) {
            found.push(std::mem::take(&mut current));
        }
    }
    found.push(current);
    found
        .iter()
        .map(|point| normalize(point))
        .filter(|point| !point.is_empty())
        .collect()
}

/// Read a proof file into its item key and points.
pub fn parse(text: &str) -> Result<(String, Vec<Point>), String> {
    let table: toml::Table = text.parse().map_err(|error| format!("{error}"))?;
    let item = table
        .get("item")
        .and_then(toml::Value::as_str)
        .ok_or("`item` must name the item key")?;
    let entries = table
        .get("point")
        .and_then(toml::Value::as_array)
        .ok_or("no [[point]] table")?;
    let points = entries
        .iter()
        .map(|entry| {
            let field = |name: &str| entry.get(name).and_then(toml::Value::as_str);
            let text = field("text").ok_or("a [[point]] has no `text`")?;
            let state = field("state")
                .filter(|state| matches!(*state, "proved" | "live" | "missing"))
                .ok_or_else(|| {
                    format!("point \"{text}\": `state` must be proved, live or missing")
                })?;
            Ok(Point {
                text: normalize(text),
                state: state.to_owned(),
                proof: field("proof").unwrap_or_default().trim().to_owned(),
            })
        })
        .collect::<Result<_, String>>()?;
    Ok((item.to_owned(), points))
}

/// A proof file for the writer to fill in: every point of the done text, marked missing.
pub fn draft(key: &str, done: &str) -> String {
    let quoted = |text: &str| toml::Value::String(text.to_owned()).to_string();
    let mut draft = format!("item = {}\n", quoted(key));
    for point in points(done) {
        draft.push_str(&format!(
            "\n[[point]]\ntext = {}\nstate = \"missing\"\nproof = \"\"\n",
            quoted(&point)
        ));
    }
    draft
}

/// The points that the proof file at `revision` marks as missing; none without a readable file.
pub fn missing(root: &Path, revision: &str, key: &str) -> Vec<String> {
    let spec = format!("{revision}:{}", file_of(key));
    let Ok(text) = git(root, &["show", "--end-of-options", &spec]) else {
        return Vec::new();
    };
    match parse(&text) {
        Ok((item, points)) if item == key => points
            .into_iter()
            .filter(|point| point.state == "missing")
            .map(|point| point.text)
            .collect(),
        _ => Vec::new(),
    }
}

/// The part of a review question that shows the proof files a range adds or changes.
pub fn review_section(root: &Path, base: &str, head: &str) -> Result<String, String> {
    let paths = git(
        root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=d",
            "-z",
            base,
            head,
            "--",
            DIR,
        ],
    )?;
    let mut section = String::new();
    for path in paths.split('\0').filter(|path| path.ends_with(".toml")) {
        let text = git(root, &["show", &format!("{head}:{path}")])?;
        section.push_str(&format!("\n----- {path} -----\n{}\n", text.trim_end()));
    }
    if section.is_empty() {
        return Ok(section);
    }
    Ok(format!(
        "Done-point proofs of this range. Check that each named proof really shows its point. A point without a real proof is a finding: it must be `missing` and its item `Plan-Item-Part`.{section}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_end_at_semicolons_and_sentences_only_outside_brackets_and_code() {
        assert_eq!(
            points("A (b; c. D) holds; `x; y` prints v1.5 e.g. this.\nThen it stops."),
            [
                "A (b; c. D) holds",
                "`x; y` prints v1.5 e.g. this",
                "Then it stops"
            ]
        );
        assert!(points("  ").is_empty());
    }

    #[test]
    fn a_draft_reads_back_with_every_point_missing() {
        let done = "It says \"no\" at C:\\x; it stops.";
        let (item, found) = parse(&draft("demo:A", done)).unwrap();
        assert_eq!(item, "demo:A");
        assert_eq!(
            found.iter().map(|p| p.text.clone()).collect::<Vec<_>>(),
            points(done)
        );
        assert!(found.iter().all(|point| point.state == "missing"));
    }

    #[test]
    fn an_unknown_state_is_an_error_that_names_the_point() {
        let error = parse("item=\"demo:A\"\n[[point]]\ntext=\"p\"\nstate=\"done\"\n").unwrap_err();
        assert!(error.contains("\"p\""), "{error}");
    }
}
