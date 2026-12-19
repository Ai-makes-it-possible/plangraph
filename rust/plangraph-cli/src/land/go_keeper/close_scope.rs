use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// Extract the scoped tokens before the next field or a prose boundary.
fn tokens(cell: &str) -> Vec<&str> {
    static CLAUSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)closes\s*:").unwrap());
    static FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z-]+:").unwrap());
    static QUOTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"`[^`]*`|"[^"]*"|'[^']*'"#).unwrap());
    static DOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+·\s+").unwrap());
    let quotes: Vec<_> = super::match_after(cell, &QUOTE, |first, before| {
        first != '\'' || !before.is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    })
    .collect();
    let mut result = Vec::new();
    for clause in CLAUSE.find_iter(cell) {
        let preceding = cell[..clause.start()].chars().next_back();
        if preceding
            .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '\'' | '"' | '`'))
            || quotes
                .iter()
                .any(|quoted| quoted.start() <= clause.start() && clause.start() < quoted.end())
        {
            continue;
        }
        let after = &cell[clause.end()..];
        let next = FIELD.find_iter(after).find(|field| {
            after[..field.start()]
                .chars()
                .next_back()
                .is_none_or(|ch| ch.is_whitespace() || ch == '(')
                && after[field.end()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        });
        let list = &after[..next.map_or(after.len(), |field| field.start())];
        for entry in DOT.split(list) {
            let mut found = false;
            for word in entry
                .split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|word| !word.is_empty())
            {
                let token = word.trim_matches(&['.', ',', ';', ':', ')', ']', '\'', '"', '`'][..]);
                if token.is_empty() {
                    continue;
                }
                if !key(token.split('@').next().unwrap()) {
                    if !(word.starts_with('(') && entry.trim_end().ends_with(')')) {
                        found = false;
                    }
                    break;
                }
                found = true;
                result.push(token);
            }
            if !found {
                break;
            }
        }
    }
    result
}

/// A Closes item is one exact key, never a path, bracketed phrase or partial token.
fn key(value: &str) -> bool {
    let valid = |text: &str| {
        !text.is_empty()
            && !text
                .chars()
                .any(|ch| matches!(ch, ':' | '@' | '/' | ',') || ch.is_whitespace())
    };
    !value.starts_with(['(', '['])
        && value
            .split_once(':')
            .is_some_and(|(project, item)| valid(project) && valid(item))
}

/// Merge compatible revision prefixes and discard a key on any conflict.
pub(super) fn closes<'a>(
    cells: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<&'a str, Option<&'a str>> {
    let mut found = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    for token in cells.into_iter().flat_map(tokens) {
        let (name, revision) = match token.split_once('@') {
            Some((name, sha))
                if (7..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                (name, Some(sha))
            }
            Some(_) => continue,
            None => (token, None),
        };
        if conflicts.contains(name) {
            continue;
        }
        match (found.get(name).copied().flatten(), revision) {
            (Some(prior), Some(sha)) => {
                let prior = str::to_ascii_lowercase(prior);
                let lower = sha.to_ascii_lowercase();
                if lower.len() > prior.len() && lower.starts_with(&prior) {
                    found.insert(name, Some(sha));
                } else if !prior.starts_with(&lower) {
                    found.remove(name);
                    conflicts.insert(name);
                }
            }
            (None, _) => {
                found.insert(name, revision);
            }
            (Some(_), None) => {}
        }
    }
    found
}
