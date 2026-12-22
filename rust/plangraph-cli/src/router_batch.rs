//! Router batch mode: one command for a batch PR's GO row, one row file for several grants and
//! one grouped ask, so the router works a batch in one step instead of one script per item.
//!
//! `plangraph router go-row|grant-rows|ask-group INPUT.json [OUT]` print (or write) the text;
//! `plangraph router ruling-row ROW.txt` prints `accept` or `refuse: <reason>` (no OUT).
//! The keeper plan batch is `tools/apply_batch.py` (dry run, atomic apply, every refused entry
//! listed); the procedure that ties these together is the batch section of
//! `skills/router-core/SKILL.md`.
use serde::Deserialize;
use std::path::Path;

#[cfg(test)]
#[path = "router_batch_tests.rs"]
mod tests;

/// One review seat of a part (rule 3.66 (f)): the review leg that ran, its review file and
/// reviewer family.
#[derive(Debug, Deserialize)]
pub struct Seat {
    /// The route leg id of the review (`opencode-go-muse-ember`, ...).
    pub leg: String,
    pub review_file: String,
    pub reviewer_family: String,
}

/// One part of a batch PR: a writer branch that was merged into the batch branch.
#[derive(Debug, Deserialize)]
pub struct Part {
    pub name: String,
    pub head: String,
    pub ci: String,
    pub writer_family: String,
    #[serde(default)]
    pub writer_families: Vec<String>,
    #[serde(default)]
    pub required_review_pair: bool,
    /// At least one outside reviewer must accept the exact part head with file citations.
    pub seats: Vec<Seat>,
}

use pg_worker_core::review_split::{required_review_leg, REQUIRED_LEGS};

#[derive(Debug, Deserialize)]
pub struct GoInput {
    pub decision: String,
    /// The keeper project of the batch PR; the decisions-log `project` column.
    pub project: String,
    pub pr: u64,
    /// Head of the batch PR; the keeper binds the GO to it.
    pub head: String,
    pub parts: Vec<Part>,
}

#[derive(Debug, Deserialize)]
pub struct Grant {
    pub lane: String,
    pub grantee: String,
    pub scope: String,
}

#[derive(Debug, Deserialize)]
pub struct GrantInput {
    pub decision: String,
    pub project: String,
    pub grants: Vec<Grant>,
}

#[derive(Debug, Deserialize)]
pub struct Ask {
    pub item: String,
    pub question: String,
}

#[derive(Debug, Deserialize)]
pub struct AskInput {
    pub to: String,
    pub topic: String,
    pub asks: Vec<Ask>,
}

fn sha40(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn decision_id(value: &str) -> bool {
    value
        .strip_prefix("D-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
fn token(value: &str) -> bool {
    !value.is_empty() && !value.contains(|c: char| c.is_whitespace() || c == '|' || c == ';')
}

/// Why `text` is no accepted review of `head`: every `HEAD:` line names that head, there is at
/// least one, the last `VERDICT:` line is `ACCEPT` and a `FILES READ:` line names repository paths
/// (a review of the diff alone is no seat, D-6652).
fn review_refusal(text: &str, head: &str, checked: bool) -> Option<&'static str> {
    let heads_valid = if checked {
        let mut heads = pg_worker_core::review_split::unquoted_lines(text)
            .filter_map(|line| pg_worker_core::review_split::key_tail(line, "HEAD"));
        heads.next().is_some_and(|value| {
            pg_worker_core::review_split::normalize_head_tail(value).eq_ignore_ascii_case(head)
        }) && heads.next().is_none()
    } else {
        let heads: Vec<_> = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("HEAD:"))
            .map(str::trim)
            .collect();
        !heads.is_empty() && heads.iter().all(|value| value.eq_ignore_ascii_case(head))
    };
    if !heads_valid {
        return Some("review file is not for this head");
    }
    let verdict = text
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("VERDICT:"))
        .map(str::trim);
    if verdict != Some("ACCEPT") && !(checked && verdict == Some("PASS")) {
        return Some("review file is not an ACCEPT");
    }
    (!pg_worker_core::review_split::has_files_read(text)).then_some("review file has no FILES READ")
}

/// The one GO row of a batch PR in the decisions-log schema (`| ID | project | decision | by |
/// why |`): the decision cell holds the GO and its binding (`GO #PR GO-HEAD head`), the why
/// cell the per-part evidence table. Refuses, naming the part, when a head is not 40 hex, CI is
/// not green, the part lacks an independent seat, a seat's review file is missing,
/// unreadable, not for the part's head, not an ACCEPT or without FILES READ, a reviewer family is
/// the writer's, or two seats share a review file or a keeper family. `read` returns the text of
/// a review file; `family` maps a family name to its keeper family (claude and anthropic are one,
/// gpt and openai are one), so spelling cannot make two seats look independent.
pub fn go_row(
    input: &GoInput,
    read: &dyn Fn(&str) -> Result<String, String>,
    family: &dyn Fn(&str) -> String,
) -> Result<String, String> {
    go_row_with_evidence(
        input,
        &|seat, _| {
            if seat.review_file.starts_with("run:") {
                return Err("checked review references require verified evidence".into());
            }
            read(&seat.review_file).map(|answer| (answer, false))
        },
        family,
    )
}

type ReviewEvidence = (String, bool);

fn go_row_with_evidence(
    input: &GoInput,
    read: &dyn Fn(&Seat, &Part) -> Result<ReviewEvidence, String>,
    family: &dyn Fn(&str) -> String,
) -> Result<String, String> {
    if !decision_id(&input.decision)
        || !token(&input.project)
        || !sha40(&input.head)
        || input.parts.is_empty()
    {
        return Err(
            "go-row needs a D-id, a project, a 40-hex batch head and at least one part".into(),
        );
    }
    let ordinary: Vec<&str> = serde_json::from_str(include_str!(
        "../../../src/plangraph/config/spawner-review-order.json"
    ))
    .map_err(|_| "invalid native review order")?;
    let mut table = Vec::new();
    for part in &input.parts {
        let writer_names = std::iter::once(&part.writer_family).chain(&part.writer_families);
        let writer_families: Vec<String> =
            writer_names.clone().map(|writer| family(writer)).collect();
        let why = if !token(&part.name) {
            Some("name")
        } else if !sha40(&part.head) {
            Some("head is not 40 hex")
        } else if part.ci != "green" {
            Some("CI is not green")
        } else if part.seats.is_empty() {
            Some("needs a review seat")
        } else if part.required_review_pair && part.seats.len() < 2 {
            Some("required_review_pair needs two review families")
        } else if part.seats.iter().any(|seat| !token(&seat.leg)) {
            Some("review leg missing")
        } else if part.seats.iter().any(|seat| !token(&seat.review_file)) {
            Some("review file missing")
        } else if writer_names.clone().any(|writer| !token(writer))
            || part.seats.iter().any(|seat| !token(&seat.reviewer_family))
        {
            Some("family missing")
        } else if part
            .seats
            .iter()
            .any(|seat| writer_families.contains(&family(&seat.reviewer_family)))
        {
            Some("reviewer family is the writer family")
        } else if part.seats.iter().enumerate().any(|(i, a)| {
            part.seats[..i]
                .iter()
                .any(|b| family(&a.reviewer_family) == family(&b.reviewer_family))
        }) {
            Some("review seats share a family")
        } else if part.seats.iter().enumerate().any(|(i, a)| {
            part.seats[..i]
                .iter()
                .any(|b| a.review_file == b.review_file)
        }) {
            Some("review seats share a review file")
        } else {
            required_seat_refusal(&part.seats, &ordinary, family)
        };
        if let Some(why) = why {
            return Err(format!("part {}: {why}", part.name));
        }
        let mut seats = Vec::new();
        for seat in &part.seats {
            let (review, checked) = read(seat, part)
                .map_err(|e| format!("part {}: review file unreadable: {e}", part.name))?;
            if let Some(why) = review_refusal(&review, &part.head, checked) {
                return Err(format!("part {}: {why}", part.name));
            }
            seats.push(format!(
                "review {} leg {} reviewer {}",
                seat.review_file, seat.leg, seat.reviewer_family
            ));
        }
        table.push(format!(
            "{} head {} ci {} writer {} {}",
            part.name,
            part.head,
            part.ci,
            writer_names
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(","),
            seats.join(" ")
        ));
    }
    Ok(format!(
        "| {} | {} | GO #{} GO-HEAD {} | router | parts {}: {} |",
        input.decision,
        input.project,
        input.pr,
        input.head,
        input.parts.len(),
        table.join("; ")
    ))
}

/// Verify the serving family of each published review leg.
fn required_seat_refusal(
    seats: &[Seat],
    ordinary: &[&str],
    family: &dyn Fn(&str) -> String,
) -> Option<&'static str> {
    for seat in seats {
        let reviewer = match required_review_leg(&seat.leg) {
            Some(leg) => family(leg.family),
            None if seat.leg == "opencode-meta-muse-ember" => {
                return Some("required review seat missing from the chain");
            }
            None if ordinary.contains(&seat.leg.as_str()) => family(&seat.leg),
            None => return Some("review leg is outside the registered route"),
        };
        if reviewer.is_empty() || reviewer != family(&seat.reviewer_family) {
            return Some("serving family differs from its review leg");
        }
    }
    None
}

/// Rows for several lanes in one row file, one line per grant, in input order.
pub fn grant_rows(input: &GrantInput) -> Result<String, String> {
    if !decision_id(&input.decision) || !token(&input.project) || input.grants.is_empty() {
        return Err("grant-rows needs a D-id, a project and at least one grant".into());
    }
    let mut seen = Vec::new();
    let mut out = String::new();
    for grant in &input.grants {
        if !token(&grant.lane) || !token(&grant.grantee) || !token(&grant.scope) {
            return Err(format!(
                "grant {}: lane, grantee and scope are single words",
                grant.lane
            ));
        }
        if seen.contains(&&grant.lane) {
            return Err(format!("grant {}: lane listed twice", grant.lane));
        }
        seen.push(&grant.lane);
        out.push_str(&format!(
            "| {} | {} | GRANT {} to {} scope {} | router | |\n",
            input.decision, input.project, grant.lane, grant.grantee, grant.scope
        ));
    }
    Ok(out)
}

/// One message to `to` that groups related asks, numbered, one line each.
pub fn ask_group(input: &AskInput) -> Result<String, String> {
    if !token(&input.to) || input.topic.trim().is_empty() || input.asks.is_empty() {
        return Err("ask-group needs a recipient, a topic and at least one ask".into());
    }
    let mut out = format!(
        "ASK-GROUP {} | {} | {} item(s)\n",
        input.to,
        input.topic.trim(),
        input.asks.len()
    );
    for (n, ask) in input.asks.iter().enumerate() {
        if ask.question.contains('\n') || ask.question.trim().is_empty() || !token(&ask.item) {
            return Err(format!(
                "ask {}: a one-line question and an item key",
                n + 1
            ));
        }
        out.push_str(&format!(
            "{}. {} | {}\n",
            n + 1,
            ask.item,
            ask.question.trim()
        ));
    }
    Ok(out)
}

fn read<T: for<'de> Deserialize<'de>>(path: &str) -> Result<T, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))
}

#[path = "router_batch/evidence.rs"]
mod evidence;
use evidence::read_go_evidence;
#[cfg(test)]
use evidence::read_review;

/// The keeper family of every family name the input uses, from the Python family table.
fn keeper_family_table(
    input: &GoInput,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut names: Vec<String> = REQUIRED_LEGS
        .iter()
        .map(|leg| leg.family.to_owned())
        .chain(input.parts.iter().flat_map(|p| {
            std::iter::once(p.writer_family.clone())
                .chain(p.writer_families.iter().cloned())
                .chain(
                    p.seats
                        .iter()
                        .flat_map(|s| [s.reviewer_family.clone(), s.leg.clone()]),
                )
        }))
        .collect();
    names.sort();
    names.dedup();
    let root = std::env::current_dir().ok();
    pg_worker_core::writer_families::keeper_families(&names, &|| {
        pg_worker_core::writer_families::python_command(root.as_deref())
    })
}

/// `plangraph router (go-row|grant-rows|ask-group) INPUT.json [OUT]` or `ruling-row ROW.txt`.
pub fn run(args: &[String]) -> i32 {
    let (Some(verb), Some(input)) = (args.first(), args.get(1)) else {
        eprintln!(
            "usage: plangraph router go-row|grant-rows|ask-group INPUT.json [OUT] | ruling-row ROW.txt"
        );
        return 2;
    };
    if verb == "ruling-row" && args.len() == 2 {
        return crate::router_ruling::run(input);
    }
    let text = match verb.as_str() {
        "go-row" => read(input)
            .and_then(|i: GoInput| {
                let table = keeper_family_table(&i)?;
                let family =
                    |name: &str| table.get(name).cloned().unwrap_or_else(|| name.to_owned());
                go_row_with_evidence(
                    &i,
                    &|seat, part| read_go_evidence(seat, part, &i.project, &family),
                    &family,
                )
            })
            .map(|t| t + "\n"),
        "grant-rows" => read(input).and_then(|i: GrantInput| grant_rows(&i)),
        "ask-group" => read(input).and_then(|i: AskInput| ask_group(&i)),
        _ => Err(format!("unknown router command {verb}")),
    };
    match text {
        Ok(text) => match args.get(2) {
            Some(out) => match std::fs::write(Path::new(out), &text) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("router {verb}: {e}");
                    2
                }
            },
            None => {
                print!("{text}");
                0
            }
        },
        Err(reason) => {
            eprintln!("router {verb}: {reason}");
            1
        }
    }
}
