//! The decisions and GO projections consumed by Keeper.

use super::{go_document, go_statement};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    sync::LazyLock,
};
mod close_scope;
mod delivery;
mod part;
mod scan;
mod snapshot;

pub(super) const MODES: &[&str] = &[
    "--decision-rows",
    "--decision-fields",
    "--keeper-request",
    "--prose-lines",
    "--scope",
    "--scope-batch",
    "--scope-proof",
    "--scan-scopes",
    "--scope-resolve",
    "--parts",
    "--part-scope",
    "--closes",
    "--close-rows",
    "--close-decision",
    "--row-project",
    "--row-external",
    "--binding",
    "--leading-head",
    "--heads",
    "--key-scope",
    "--key-set",
    "--key-tokens",
    "--names-item",
    "--landing-rows",
    "--landing-snapshot",
    "--decision-delivery",
    "--delivery-snapshot",
];

#[derive(Deserialize)]
struct Scope {
    key: String,
    project: String,
    merge_project: String,
    require_key: bool,
}

#[derive(Deserialize)]
struct ScopeQuery {
    rows: Vec<String>,
    #[serde(flatten)]
    scope: Scope,
}

#[derive(Deserialize)]
struct ScopeBatch {
    rows: BTreeMap<String, Vec<String>>,
    #[serde(flatten)]
    scope: Scope,
}

type PartProof<'a> = (Vec<String>, Vec<&'a str>);

#[derive(Deserialize)]
struct PartScope {
    cell: String,
    project: String,
    key: String,
}

#[derive(Deserialize)]
struct Binding {
    statement: String,
    project: String,
}

#[derive(Deserialize)]
struct Named {
    statement: String,
    key: String,
}

#[derive(Deserialize)]
struct LandingRows {
    key: String,
    projects: Vec<String>,
    candidates: Vec<(String, Option<String>)>,
    proofs: Vec<(Option<u64>, String)>,
}

/// Preserve the live authority's row order and duplicates while ignoring code.
fn decision_rows(document: &str) -> BTreeMap<String, Vec<&str>> {
    let mut rows = BTreeMap::<_, Vec<_>>::new();
    for line in go_document::prose_lines(document) {
        if let Some((id, _)) = go_document::decision_row(line) {
            rows.entry(id).or_default().push(line);
        }
    }
    rows
}

/// Legacy item references must be bounded by prose separators.
fn adjacent_name(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | ':' | '-')
}

/// Check a token using the same boundaries for qualified keys and bare names.
fn names(text: &str, name: &str) -> bool {
    !name.is_empty()
        && text.char_indices().any(|(start, _)| {
            !text[..start].chars().next_back().is_some_and(adjacent_name)
                && text[start..].starts_with(name)
                && !text[start + name.len()..]
                    .chars()
                    .next()
                    .is_some_and(adjacent_name)
        })
}

/// Check the explicit train scope first, then the whole-token legacy forms.
fn names_item(statement: &str, key: &str) -> bool {
    if let Some(keys) = go_document::key_scope(statement, false) {
        return keys.iter().any(|name| name == key);
    }
    names(statement, key)
        || key
            .split_once(':')
            .is_some_and(|(_, bare)| names(statement, bare))
}

/// Parse the legacy form that leads with an abbreviated merged head.
fn leading_head(statement: &str) -> Option<&str> {
    static HEAD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^GO\s+`?([0-9a-fA-F]{8,64})").unwrap());
    let head = HEAD.captures(statement)?.get(1)?;
    statement[head.end()..]
        .chars()
        .next()
        .is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_'))
        .then_some(head.as_str())
}

/// Bind a GO PR spelling to the exact project and the unique full head.
fn binding(statement: &str, project: &str) -> Option<(u64, String)> {
    let (recorded, pr) = go_statement::pull_request(statement)?;
    if recorded.is_some_and(|name| name != project) {
        return None;
    }
    Some((pr, go_statement::full_head(statement)?))
}

/// Select decision IDs for the landed head proofs used by ready and claim.
fn landing_rows(input: LandingRows) -> Vec<Value> {
    let mut output = Vec::new();
    for (id, cell) in input.candidates {
        let Some(statement) = cell.as_deref().and_then(go_statement::statement) else {
            continue;
        };
        if !names_item(statement, &input.key) {
            continue;
        }
        let bound = input
            .projects
            .iter()
            .find_map(|project| binding(statement, project));
        let legacy = leading_head(statement).map(str::to_ascii_lowercase);
        for (pr, head) in &input.proofs {
            let matches = match &bound {
                Some((bound_pr, bound_head)) => {
                    Some(*bound_pr) == *pr && head.starts_with(bound_head)
                }
                None => legacy
                    .as_deref()
                    .is_some_and(|leading| head.starts_with(leading)),
            };
            if matches {
                output.push(json!({"decision_id":id,"pr":pr}));
            }
        }
    }
    output
}

/// Match the recorded project before interpreting the decision cell.
fn scope<'a>(rows: &'a [String], facts: &Scope) -> (bool, Option<&'a str>) {
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Za-z][A-Za-z0-9_.-]*:[A-Za-z0-9_.-]+").unwrap());
    let [row] = rows else {
        return (false, None);
    };
    let mut cells = row.split('|').skip(2).map(str::trim);
    let (Some(project), Some(cell)) = (cells.next(), cells.next()) else {
        return (false, None);
    };
    if project != facts.project && project != facts.merge_project {
        return (false, None);
    }
    if let Some(keys) =
        go_statement::statement(cell).and_then(|go| go_document::key_scope(go, false))
    {
        return (keys.contains(&facts.key), None);
    }
    let mut keys =
        match_after(cell, &KEY, |_, before| !before.is_some_and(adjacent_name)).peekable();
    let has_keys = keys.peek().is_some();
    let bare = facts.key.split_once(':').map_or("", |(_, id)| id);
    let matched = if has_keys {
        keys.any(|key| key.as_str() == facts.key)
            || (facts.merge_project != facts.project && names(cell, bare))
    } else {
        !facts.require_key || names(cell, bare)
    };
    (matched, (!matched).then_some(cell))
}

/// Send only explicit matches and candidates with complete, already parsed part facts.
fn batch_scope(query: &ScopeBatch) -> Value {
    let candidates: BTreeMap<_, _> = query
        .rows
        .iter()
        .filter_map(|(id, rows)| {
            let (matched, proof) = scope_proof(rows, &query.scope);
            (matched || proof.is_some()).then_some((id, (matched, proof)))
        })
        .collect();
    json!(candidates)
}

fn scope_proof<'a>(rows: &'a [String], query: &Scope) -> (bool, Option<PartProof<'a>>) {
    let (matched, cell) = scope(rows, query);
    let proof = cell
        .map(part_heads)
        .filter(|(heads, parts)| heads.len() == 1 && !parts.is_empty());
    (matched, proof)
}

/// Resume at the next character after a rejected start, including inside its match.
fn match_after<'a>(
    text: &'a str,
    pattern: &'a Regex,
    accepts: impl Fn(char, Option<char>) -> bool,
) -> impl Iterator<Item = regex::Match<'a>> {
    let mut cursor = 0;
    std::iter::from_fn(move || loop {
        let matched = pattern.find_at(text, cursor)?;
        let first = matched.as_str().chars().next().expect("nonempty pattern");
        if accepts(first, text[..matched.start()].chars().next_back()) {
            cursor = matched.end();
            return Some(matched);
        }
        let after = matched.start() + first.len_utf8();
        let mut before = first;
        cursor = text[after..matched.end()]
            .char_indices()
            .find_map(|(offset, ch)| {
                let prior = std::mem::replace(&mut before, ch);
                accepts(ch, Some(prior)).then_some(after + offset)
            })
            .unwrap_or(matched.end());
    })
}

/// Read part-table entries and reject names that run into a larger word or digest.
fn parts(statement: &str) -> Vec<(usize, usize, Vec<&str>)> {
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        let hex = r"`?[0-9a-f]{7,40}`?";
        Regex::new(&format!(
            r"Batch\s+\d+\w*(?:\s*\([^)]*\))?,\s*(?:PR\s*#\d+,\s*)?(?:(?:part|lane)\s+)?heads?\s+({hex}(?:(?:,\s*|\s+and\s+(?:fix\s+)?){hex})*)"
        )).unwrap()
    });
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9a-f]{7,40}").unwrap());
    match_after(statement, &PART, |_, before| {
        !before.is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-'))
    })
    .filter_map(|entry| {
        let row = PART.captures_at(statement, entry.start())?;
        let list = row.get(1)?;
        let tokens = TOKEN
            .find_iter(list.as_str())
            .map(|token| token.as_str())
            .collect();
        let last = statement.as_bytes().get(list.end().saturating_sub(1));
        if last != Some(&b'`')
            && statement[list.end()..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
        {
            return None;
        }
        Some((entry.start(), entry.end(), tokens))
    })
    .collect()
}

/// Return the unique heads and part tokens from the single affirmative ruling.
fn part_heads(cell: &str) -> (Vec<String>, Vec<&str>) {
    let Some(statement) = go_statement::statement(cell) else {
        return (Vec::new(), Vec::new());
    };
    let heads = go_statement::heads(statement).collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    let tokens = parts(statement)
        .into_iter()
        .flat_map(|(_, _, heads)| heads)
        .filter(|head| seen.insert(*head))
        .collect();
    (heads.into_iter().collect(), tokens)
}

/// Bind reconciliation candidates to the PR, GO head and matching part-key list.
fn scoped_parts(facts: &PartScope) -> Option<(u64, String, Vec<Vec<&str>>)> {
    static KEYS: LazyLock<Regex> = LazyLock::new(|| {
        let key = r"[A-Za-z0-9_.-]+:[A-Za-z0-9_.-]+";
        Regex::new(&format!(
            r"(?i)^\s*,\s*keys(?:[ \t]*:[ \t]*|[ \t]+)(?:\[({key}(?:\s*,\s*{key})*)\]|({key}(?:(?:\s*,\s*|\s+){key})*))(?:$|[\s;,(])"
        )).unwrap()
    });
    let statement = go_statement::statement(&facts.cell)?;
    let (project, pr) = go_statement::pull_request(statement)?;
    if project.is_some_and(|name| name != facts.project) {
        return None;
    }
    let head = go_statement::full_head(statement)?;
    if go_document::key_scope(statement, false).is_some_and(|keys| !keys.contains(&facts.key)) {
        return None;
    }
    let parts = parts(statement);
    let tokens: Vec<_> = parts
        .iter()
        .enumerate()
        .filter(|(index, (_, end, _))| {
            let stop = parts.get(index + 1).map_or(statement.len(), |part| part.0);
            KEYS.captures(&statement[*end..stop])
                .and_then(|matched| matched.get(1).or_else(|| matched.get(2)))
                .is_some_and(|keys| {
                    keys.as_str()
                        .split([',', ' ', '\t', '\n', '\r'])
                        .any(|key| key == facts.key)
                })
        })
        .map(|(_, (_, _, heads))| heads.clone())
        .collect();
    (!tokens.is_empty()).then_some((pr, head, tokens))
}

fn row_project(rows: &[String]) -> Option<&str> {
    match rows {
        [row] => row.split('|').nth(2).map(str::trim),
        _ => None,
    }
}

pub(super) fn validate_keeper_reply(kind: &str) -> i32 {
    let mut input = String::new();
    if io::stdin().lock().read_to_string(&mut input).is_err() {
        println!("null");
    } else {
        println!("{}", scan::keeper_reply(kind, &input));
    }
    0
}

/// Decode one Keeper action from stdin and return its JSON projection.
pub(super) fn run(mode: &str) -> i32 {
    let result = (|| -> Result<Value, Box<dyn std::error::Error>> {
        let mut input = String::new();
        io::stdin().lock().read_to_string(&mut input)?;
        Ok(match mode {
            "--decision-rows" => json!(decision_rows(&input)),
            "--decision-fields" => snapshot::fields(serde_json::from_str(&input)?),
            "--keeper-request" => scan::keeper_request(serde_json::from_str(&input)?)?,
            "--prose-lines" => json!(go_document::prose_lines(&input).collect::<Vec<_>>()),
            "--scope" => {
                let query: ScopeQuery = serde_json::from_str(&input)?;
                json!(scope(&query.rows, &query.scope))
            }
            "--scope-batch" => json!(batch_scope(&serde_json::from_str(&input)?)),
            "--scan-scopes" => json!(scan::candidates(serde_json::from_str(&input)?)),
            "--scope-resolve" => json!(scan::resolve(serde_json::from_str(&input)?)),
            "--scope-proof" => {
                let query: ScopeQuery = serde_json::from_str(&input)?;
                json!(scope_proof(&query.rows, &query.scope))
            }
            "--parts" => json!(part_heads(&input)),
            "--part-scope" => json!(scoped_parts(&serde_json::from_str(&input)?)),
            "--closes" => json!(close_scope::closes([input.as_str()])),
            "--close-rows" => {
                let rows: Vec<String> = serde_json::from_str(&input)?;
                json!(close_scope::closes(
                    rows.iter().filter_map(|row| row.split('|').nth(3))
                ))
            }
            "--close-decision" => snapshot::close_decision(serde_json::from_str(&input)?),
            "--row-project" => {
                let rows: Vec<String> = serde_json::from_str(&input)?;
                json!(row_project(&rows))
            }
            "--row-external" => {
                let (rows, project): (Vec<String>, String) = serde_json::from_str(&input)?;
                json!(row_project(&rows).is_some_and(|recorded| recorded != project))
            }
            "--binding" => {
                let query: Binding = serde_json::from_str(&input)?;
                binding(&query.statement, &query.project)
                    .map_or(json!([null, null]), |answer| json!(answer))
            }
            "--leading-head" => json!(leading_head(&input)),
            "--heads" => json!(go_statement::heads(&input).collect::<Vec<_>>()),
            "--key-scope" => json!(go_document::key_scope(&input, false)),
            "--key-set" => json!(go_document::key_scope(&input, false).map(|keys| keys
                .into_iter()
                .map(|key| (key, ()))
                .collect::<BTreeMap<_, _>>())),
            "--key-tokens" => json!(go_document::raw_keys(&input)),
            "--names-item" => {
                let query: Named = serde_json::from_str(&input)?;
                json!(names_item(&query.statement, &query.key))
            }
            "--landing-rows" => json!(landing_rows(serde_json::from_str(&input)?)),
            "--landing-snapshot" => json!(snapshot::landing(serde_json::from_str(&input)?)),
            "--decision-delivery" => json!(delivery::project(serde_json::from_str(&input)?)),
            "--delivery-snapshot" => json!(delivery::snapshot(serde_json::from_str(&input)?)),
            _ => unreachable!("validated by go-statement dispatch"),
        })
    })();
    match result {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(error) => {
            eprintln!("go-statement {mode}: {error}");
            2
        }
    }
}
