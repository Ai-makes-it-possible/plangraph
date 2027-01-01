//! Typed interpretation of the newest-first routing decision table.
use super::{config::Binding, decision_number, Error, Scope};
use pg_worker_core::routing_log;
use regex::Regex;
use std::{collections::HashMap, sync::LazyLock, time::Instant};

const HEADER: &str = "id|project|decision|by|why / evidence";
const LEGACY_CUTOFF: u64 = 7133;

static TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\((?:[01][0-9]|2[0-3]):[0-5][0-9]Z, date -u\) ").expect("decision time")
});
static GRANT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^One push grant \(rule 3\.55, D-6356\) for the (?P<project>[a-z0-9_.-]+) lane ref ",
        r"(?P<reference>refs/heads/[^ ,]+), owner (?P<session>[A-Za-z0-9][A-Za-z0-9_.-]*)",
        r"(?: \([^(),]+\))?, lane item (?P<item>[a-z0-9_.-]+:[A-Z][A-Za-z0-9_.-]*)",
        r"(?: \([^()]+\))?, covering every later `git push --no-verify` ",
        r"of that ref by that session \(no force, no other ref\) until the GO row for that lane's PR",
        r"(?:[.,].*)?$",
    ))
    .expect("rule 3.55 grant row")
});
static GO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^GO #(?P<pr>[1-9][0-9]*) (?P<project>[a-z0-9_.-]+)(?: \([^()]+\))? ",
        r"at GO-HEAD (?P<head>[0-9a-fA-F]{40})(?P<tail>(?:[., ].*)?)$",
    ))
    .expect("positive GO row")
});
static GRANT_CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^, on [A-Za-z0-9_.-]+'s GO-REQ(?: \([^()]*\))? under the push grant (D-[1-9][0-9]*) and rule 3\.58(?:\.|$)",
    ).expect("explicit rule 3.55 grant clause")
});

pub(super) struct Ledger<'a> {
    rows: Vec<Row<'a>>,
    counts: HashMap<&'a str, usize>,
}

struct Row<'a> {
    id: &'a str,
    project: &'a str,
    kind: Kind<'a>,
}

#[derive(Clone, Copy)]
enum Kind<'a> {
    Grant(Scope<'a>),
    Go { pr: u64, grant: Option<&'a str> },
    UnclearGrant(&'a str),
    UnclearGo(&'a str),
    Other,
}

impl<'a> Ledger<'a> {
    /// Read only decision-table rows, keeping their printed newest-first order.
    pub(super) fn read(text: &'a str, deadline: Instant) -> Result<Self, Error> {
        let mut rows = Vec::new();
        let mut counts = HashMap::new();
        let (mut header, mut in_table, mut seen_table) = (false, false, false);
        for line in text.lines() {
            routing_log::before(deadline).map_err(|_| Error::Unavailable)?;
            let Some(cells) = cells(line) else {
                header = false;
                in_table = false;
                continue;
            };
            if cells.join("|") == HEADER {
                header = true;
                in_table = false;
                continue;
            }
            if header
                && cells.len() == 5
                && cells.iter().all(|cell| {
                    let dash = cell.trim_matches(':');
                    dash.len() >= 3 && dash.bytes().all(|byte| byte == b'-')
                })
            {
                header = false;
                in_table = true;
                seen_table = true;
                continue;
            }
            if in_table {
                let [id, project, decision, ..] = cells.as_slice() else {
                    return Err(Error::Refused("malformed decision table"));
                };
                // The pinned log includes compact rows and pipes in evidence. Only a
                // complete five-cell row can grant. Keep uncertain scope and GO rows
                // as denial evidence, including any text after an extra separator.
                let parsed = match (cells.len(), kind(project, decision)) {
                    (5, parsed) => parsed,
                    (_, Kind::Grant(_) | Kind::UnclearGrant(_)) => Kind::UnclearGrant(line),
                    (_, Kind::Go { .. } | Kind::UnclearGo(_)) => Kind::UnclearGo(line),
                    (_, Kind::Other) => Kind::Other,
                };
                if decision_number(id).is_some() {
                    *counts.entry(*id).or_default() += 1;
                    rows.push(Row {
                        id,
                        project,
                        kind: parsed,
                    });
                } else if !matches!(parsed, Kind::Other) {
                    return Err(Error::Refused("invalid decision ID"));
                }
            }
        }
        if !seen_table {
            return Err(Error::Unavailable);
        }
        Ok(Self { rows, counts })
    }

    /// Find the only live grant with the requested scope and an exact legacy lifecycle.
    pub(super) fn check(
        &self,
        project: &str,
        bindings: &[Binding],
        scope: Scope<'_>,
        wanted: Option<&str>,
        deadline: Instant,
    ) -> Result<(), Error> {
        let mut active = None;
        for (index, row) in self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.project == project)
        {
            routing_log::before(deadline).map_err(|_| Error::Unavailable)?;
            let exact = bindings
                .iter()
                .find(|binding| binding.grant_id == row.id && binding.matches(scope));
            if matches!(row.kind, Kind::UnclearGrant(body) if exact.is_some() || mentions(body, scope.reference))
            {
                return Err(Error::Refused("ambiguous grant scope"));
            }
            if !matches!(row.kind, Kind::Grant(found) if found == scope) {
                continue;
            }
            self.unique(row)?;
            let binding = exact.ok_or(Error::Refused("missing legacy lifecycle"))?;
            if decision_number(row.id).is_none_or(|id| id >= LEGACY_CUTOFF) {
                return Err(Error::Refused("grant is outside the legacy lifecycle"));
            }
            if self.ended(index, row, binding, deadline)? {
                continue;
            }
            if active.replace(row.id).is_some() {
                return Err(Error::Refused("multiple live grants"));
            }
        }
        match active {
            Some(id) if wanted.is_none_or(|wanted| wanted == id) => Ok(()),
            _ => Err(Error::Refused("no live scoped grant")),
        }
    }

    /// Newer GO rows are above a grant. NO GO and older rows cannot end it.
    fn ended(
        &self,
        index: usize,
        grant: &Row<'_>,
        binding: &Binding,
        deadline: Instant,
    ) -> Result<bool, Error> {
        let mut terminal = false;
        for row in &self.rows[..index] {
            routing_log::before(deadline).map_err(|_| Error::Unavailable)?;
            match row.kind {
                Kind::Go { pr, grant: cited }
                    if cited == Some(grant.id)
                        || (row.project == grant.project && binding.pr == Some(pr)) =>
                {
                    self.unique(row)?;
                    if row.project != grant.project
                        || cited.is_some_and(|id| id != grant.id)
                        || binding.pr.is_some_and(|known| known != pr)
                        || terminal
                    {
                        return Err(Error::Refused("contradictory GO lifecycle"));
                    }
                    terminal = true;
                }
                Kind::UnclearGo(body)
                    if mentions(body, grant.id)
                        || (row.project == grant.project
                            && binding
                                .pr
                                .is_some_and(|pr| mentions(body, &format!("#{pr}")))) =>
                {
                    return Err(Error::Refused("ambiguous GO lifecycle"));
                }
                _ => {}
            }
        }
        Ok(terminal)
    }

    /// Detect IDs that cannot uniquely identify a grant or terminal event.
    fn unique(&self, row: &Row<'_>) -> Result<(), Error> {
        if self.counts.get(row.id) != Some(&1) {
            return Err(Error::Refused("duplicate decision ID"));
        }
        Ok(())
    }
}

/// Split a Markdown row at unescaped pipes, preserving literal cell boundaries.
fn cells(line: &str) -> Option<Vec<&str>> {
    let line = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    let mut start = 0;
    let mut escaped = false;
    let mut fields = Vec::new();
    for (index, ch) in line.char_indices() {
        if ch == '|' && !escaped {
            fields.push(line[start..index].trim());
            start = index + 1;
        }
        escaped = ch == '\\' && !escaped;
    }
    fields.push(line[start..].trim());
    Some(fields)
}

/// Classify typed rows and keep relevant malformed rows as denial evidence.
fn kind<'a>(project: &str, decision: &'a str) -> Kind<'a> {
    let body = TIME.find(decision).map(|time| &decision[time.end()..]);
    if let Some(body) = body {
        if let Some(found) = GRANT.captures(body) {
            if &found["project"] == project {
                return Kind::Grant(Scope {
                    reference: found.name("reference").unwrap().as_str(),
                    item: found.name("item").unwrap().as_str(),
                    session: found.name("session").unwrap().as_str(),
                });
            }
        }
        if let Some(found) = GO.captures(body) {
            let tail = found.name("tail").unwrap().as_str();
            let grant = GRANT_CLAUSE.captures(tail).and_then(|clause| clause.get(1));
            if &found["project"] == project
                && (grant.is_some() || !tail.contains("under the push grant"))
            {
                if let Ok(pr) = found["pr"].parse() {
                    return Kind::Go {
                        pr,
                        grant: grant.map(|id| id.as_str()),
                    };
                }
            }
        }
    }
    let bare = body.unwrap_or_else(|| decision.split_once(") ").map_or(decision, |(_, tail)| tail));
    if bare.starts_with("One push grant") {
        Kind::UnclearGrant(bare)
    } else if bare.starts_with("GO #") {
        Kind::UnclearGo(bare)
    } else {
        Kind::Other
    }
}

/// Match one whole ref, PR or decision ID inside an uncertain row.
fn mentions(text: &str, value: &str) -> bool {
    text.split(|ch: char| ch.is_whitespace() || ",();`".contains(ch))
        .any(|word| word.trim_end_matches('.') == value)
}
