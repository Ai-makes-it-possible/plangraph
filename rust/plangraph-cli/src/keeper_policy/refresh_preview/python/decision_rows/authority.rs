//! Check ledger row shape and authority before allocating its decision ID.
use super::store::{self, document, head, select};
use super::{refused, Object, Python, Result};
use crate::{
    decision_ledger::digest,
    keeper_policy::claim_activity::{hold_fields, seconds},
    land::{decision_go_statement, finish_row, go_statement},
};
use regex::RegexSet;
use serde::Deserialize;
use serde_json::json;
use std::sync::LazyLock;

mod scope;
use scope::{foreign_premise, items_are_local, local_go, local_retirements};
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Row {
    pub project: String,
    by: String,
    text: String,
    why: String,
    kind: String,
}

impl Row {
    /// Keep appended rows out of the table-control syntax used by legacy readers.
    fn validate(&self) -> std::result::Result<(), String> {
        for (label, field) in [
            ("project", &self.project),
            ("by", &self.by),
            ("why", &self.why),
            ("text", &self.text),
        ] {
            crate::decision_record::one_line(label, field, self.kind == "go" && label == "text")?;
            let trimmed = field.trim();
            let separator = trimmed.trim_matches(':');
            if (label == "text" && trimmed.eq_ignore_ascii_case("decision"))
                || (separator.len() >= 3 && separator.bytes().all(|byte| byte == b'-'))
            {
                return Err(format!(
                    "{label} cannot be a decision table header or separator"
                ));
            }
        }
        let mut names = super::names(&self.project).peekable();
        if names.peek().is_none()
            || names.any(|name| {
                name.len() > 64
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        {
            return Err("invalid decision project cell".into());
        }
        if self.by.trim().is_empty() || self.text.trim().is_empty() {
            return Err("by and text must not be empty".into());
        }
        match self.kind.as_str() {
            "decision" if self.statement().is_some() => {
                Err("a decision cannot carry a GO statement".into())
            }
            "decision"
                if [&self.project, &self.by, &self.text, &self.why]
                    .iter()
                    .any(|field| field.contains("GO-KEYS")) =>
            {
                Err("a decision cannot carry GO-KEYS".into())
            }
            "decision" | "go" => Ok(()),
            _ => Err("kind must be decision or go".into()),
        }
    }
    /// Match both physical-cell readers and those that collapse whitespace before reading a GO.
    fn statement(&self) -> Option<String> {
        decision_go_statement(self.text.trim())
            .map(str::to_owned)
            .or_else(|| {
                let normalized = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
                decision_go_statement(&normalized).map(str::to_owned)
            })
    }
}

/// Identify fields reserved for the router, including the reader's Unicode waiver spellings.
fn router_effect(
    py: &Python,
    adapter: &Object<'_>,
    cells: [&str; 3],
) -> Result<Option<&'static str>> {
    const EFFECTS: [(&str, &str); 15] = [
        (
            "Source: operator",
            r"(?i)source\s*:\s*operator(?:$|[^A-Za-z0-9_])",
        ),
        ("Waiver:", r"(?i)waiver\s*:"),
        ("Waives:", r"(?i)waives\s*:"),
        ("Waives-seats:", r"(?i)waives-seats\s*:"),
        ("Cutoff:", r"(?i)cutoff\s*:"),
        ("Date:", r"(?i)date\s*:"),
        ("Feeder-Live:", r"(?i)feeder-live\s*:"),
        ("Deploy-Hold:", r"(?i)deploy-hold\s*:"),
        ("Gate-Edit:", r"(?i)gate-edit\s*:"),
        ("Models:", r"(?i)models\s*:"),
        ("CLOSE", r"CLOSE [A-Za-z0-9_.-]+:[A-Za-z0-9_.-]+"),
        ("MIGRATION", r"MIGRATION\s+"),
        ("EXCEPTION:main-red-fix", r"EXCEPTION:main-red-fix"),
        ("PLAN conforms", r"PLAN\s+\S+\s+conforms="),
        ("Supersedes: item retirement", r"(?i)supersedes\s*:"),
    ];
    // A reader's Unicode word boundary can be narrower than the Rust regex boundary.
    static PATTERNS: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSet::new(EFFECTS.map(|(_, pattern)| format!("(?:^|[^A-Za-z0-9_])(?:{pattern})")))
            .unwrap()
    });
    for cell in cells {
        if let Some(index) = PATTERNS.matches(cell).iter().next() {
            return Ok(Some(EFFECTS[index].0));
        }
    }
    if hold_fields(cells[0]).is_some() {
        return Ok(Some("HOLD idle-claim"));
    }
    let waiver = adapter
        .attr("_WAIVES_RE")?
        .method("search", &[&py.text(cells[0])?])?;
    Ok(waiver.truth()?.then_some("Waives:"))
}

/// Check the scoped effects granted to L1 and refuse every other authority-bearing field.
fn scoped_effects(
    py: &Python,
    conn: &Object<'_>,
    row: &Row,
    projects: &[String],
    log: &str,
) -> Result<Option<&'static str>> {
    let runs = py.module("plangraph.keeper.store_runs")?;
    if privileged_by(py, &runs, &row.by)? {
        return Ok(Some("operator authorship"));
    }
    let adapter = py.module("plangraph.keeper.evidence_decisions")?;
    if let Some(effect) = router_effect(py, &adapter, [&row.text, &row.by, &row.why])? {
        return Ok(Some(effect));
    }

    let cell = py.text(row.text.trim())?;
    let list = py.module("builtins")?.attr("list")?;
    let closes: Vec<String> = list
        .call(
            &[&adapter
                .method("close_commit_scope", &[&cell])?
                .method("keys", &[])?],
            &[],
        )?
        .decode_json()?;
    if (closes.is_empty()
        && adapter
            .attr("_CLOSES_RE")?
            .method("search", &[&cell])?
            .truth()?)
        || !items_are_local(py, conn, projects, closes)?
    {
        return Ok(Some("Closes: outside the writer's project scope"));
    }
    if row.kind == "go" && !local_go(py, conn, &runs, row, projects)? {
        return Ok(Some("GO outside the writer's repository or item scope"));
    }
    if !local_retirements(py, conn, &adapter, row, projects, log)? {
        return Ok(Some(
            "retirement of a decision outside the writer's authority",
        ));
    }
    let mentions: Vec<String> = adapter
        .attr("_TOKEN_RE")?
        .method("findall", &[&cell])?
        .decode_json()?;
    if foreign_premise(py, conn, &mentions, projects)? {
        return Ok(Some("premise references to another project's items"));
    }
    Ok(None)
}

/// Treat an author containing `router` or `routing-` followed by an ASCII digit as router authorship, ignoring ASCII case.
fn router_authorship(by: &str) -> bool {
    let prefix = b"routing-";
    let author = by.to_ascii_lowercase();
    author.contains("router")
        || author
            .as_bytes()
            .windows(prefix.len() + 1)
            .any(|window| window.starts_with(prefix) && window[prefix.len()].is_ascii_digit())
}

/// Recognize the privileged authors used by Keeper and downstream export readers.
fn privileged_by(py: &Python, runs: &Object<'_>, by: &str) -> Result<bool> {
    if router_authorship(by) {
        return Ok(true);
    }
    runs.method("_operator_authority", &[&py.json(&json!({"by":by}))?])?
        .truth()
}

/// Validate and append in the same transaction that selected the next ID.
pub(super) fn append<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    row: Row,
    actor: &str,
    router: bool,
    projects: &[String],
) -> Result<Option<Object<'py>>> {
    if let Err(reason) = row.validate() {
        return refused(py, "validation", &reason);
    }
    if let Some(mut fields) = hold_fields(&row.text) {
        let invalid = "invalid claim hold: expected HOLD idle-claim KEY EPOCH EXPIRY";
        let (Some(key), Some(epoch), Some(expiry), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return refused(py, "validation", invalid);
        };
        if epoch.parse::<i64>().is_err()
            || seconds(expiry).is_none()
            || !py
                .module("plangraph.keeper.context_sources")?
                .attr("_KEY_RE")?
                .method("fullmatch", &[&py.text(key)?])?
                .truth()?
        {
            return refused(py, "validation", invalid);
        }
    }
    if row.kind == "go" {
        let (accepted, reason): (bool, String) = py
            .module("plangraph.keeper.store_runs")?
            .method("go_row_check", &[&py.text(row.text.trim())?])?
            .decode_json()?;
        if !accepted {
            return refused(py, "validation", &reason);
        }
    }
    let [project, by, text, why, kind] = [
        row.project.as_str(),
        row.by.as_str(),
        row.text.as_str(),
        row.why.as_str(),
        row.kind.as_str(),
    ]
    .map(str::trim);
    let identity = if kind == "go" {
        go_statement::publication_cell(text)
    } else {
        text
    };
    let request = [project, by, identity, why, kind].join("\n");
    let mut hash = digest(request.as_bytes());
    let position = head(py, conn)?;
    let log = document(py, conn, &position)?;
    if !router {
        if let Some(effect) = scoped_effects(py, conn, &row, projects, &log)? {
            return refused(
                py,
                "forbidden",
                &format!("Only the router may record {effect}."),
            );
        }
    }
    let mut existing = store::receipt(py, conn, &hash)?;
    let mut replaced = None;
    if let (true, Some((id, _, false))) = (router, existing) {
        hash = digest(format!("router\n{request}").as_bytes());
        replaced = Some(id as u64);
        existing = store::receipt(py, conn, &hash)?;
    }
    let (id, seq) = if let Some((id, seq, existing_router)) = existing {
        if router && !existing_router {
            return refused(
                py,
                "conflict",
                "the prior router receipt has no router author",
            );
        }
        (id, seq)
    } else {
        if kind == "go" && finished_go_exists(&log, project, text, replaced) {
            return refused(
                py,
                "conflict",
                "a different finished GO is already recorded for this train head",
            );
        }
        if position.import_id.is_none() || !prose_table(py, &log)? {
            return refused(
                py,
                "conflict",
                "import a decision log with a complete table header first",
            );
        }
        let floor: i64 = select(
            py,
            conn,
            "SELECT COALESCE(MAX(next_id),1)::text FROM decision_imports",
            &[],
        )?;
        let highest: i64 = select(
            py,
            conn,
            "SELECT COALESCE(MAX(id),0)::text FROM decision_rows",
            &[],
        )?;
        let Some(next) = highest.checked_add(1) else {
            return refused(py, "conflict", "decision id space exhausted");
        };
        let id = next.max(floor);
        let line = finish_row::table_row(id as u64, project, &format!("{text} | {by} | {why}"));
        let seq = store::insert(
            py,
            conn,
            store::NewRow {
                id: Some(id),
                project,
                line: &line,
                kind,
                digest: Some(&hash),
            },
            actor,
        )?;
        (id, seq)
    };
    py.json(&json!({"id":id,"seq":seq})).map(Some)
}

/// Check for an active finished GO with the same train binding.
fn finished_go_exists(log: &str, project: &str, text: &str, replaced: Option<u64>) -> bool {
    let binding = |cell: &str| {
        let statement = go_statement::statement(cell)?;
        if !statement.starts_with("GO #") || !statement.contains(" merged as ") {
            return None;
        }
        go_statement::binding(statement, project)
    };
    let Some(wanted) = binding(text) else {
        return false;
    };
    let retired = crate::decision_ledger::retired_ids(log);
    let mut active = crate::decision_ledger::active_lines(log, &retired);
    active.any(|line| {
        crate::decision_ledger::row_cells(line).is_some_and(|(id, scope)| {
            scope == project && !replaced.is_some_and(|prior| id.parse::<u64>() == Ok(prior))
        }) && line
            .split('|')
            .nth(3)
            .map(str::trim)
            .and_then(binding)
            .is_some_and(|found| found == wanted)
    })
}

/// The first separator must place an appended row where the frozen readers can see it.
fn prose_table(py: &Python, log: &str) -> Result<bool> {
    let mut prefix = String::new();
    for line in log.split_inclusive('\n') {
        prefix.push_str(line);
        if let Some(separator) = line
            .strip_suffix('\n')
            .filter(|line| line.starts_with("|---"))
        {
            let lines = super::prose(py, &prefix)?;
            return Ok(matches!(lines.as_slice(), [.., header, last]
                if last == separator && append_header(header)));
        }
    }
    Ok(false)
}

/// When named fields can read new rows, their author must come from the By cell.
fn append_header(header: &str) -> bool {
    let names: Vec<_> = header
        .trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect();
    if !names
        .get(2)
        .is_some_and(|name| name.eq_ignore_ascii_case("decision"))
    {
        return false;
    }
    names.len() != 5
        || names.iter().enumerate().all(|(index, name)| {
            !name.eq_ignore_ascii_case("date") && (!name.eq_ignore_ascii_case("by") || index == 3)
        })
}
