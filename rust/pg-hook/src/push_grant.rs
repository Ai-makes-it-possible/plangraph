//! Rule 3.55 authority shared by the Bash guard and handoff-check.

mod authority;
mod sessions;

use regex::Regex;
use std::{collections::HashSet, path::Path, sync::LazyLock};

const SCOPE: &str = "covering every later `git push --no-verify` of that ref by that session (no force, no other ref) until the GO row for the lane PR";

/// How the caller identifies the one routing grant it needs.
#[derive(Clone, Copy)]
pub enum Scope<'a> {
    Push {
        reference: &'a str,
        workspace: &'a Path,
    },
    Decision(&'a str),
}

/// The exact lane authorized by one live routing decision.
struct Grant<'a> {
    reference: &'a str,
    item: &'a str,
}

static GRANT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^One push grant \(rule 3\.55, D-[0-9]+\) for the (?P<project>[a-z0-9_.-]+) lane ref (?P<reference>refs/heads/[^,\s]+), owner (?P<owner>[A-Za-z0-9_.-]+), (?P<lane>[^,]+)(?:, PR #(?P<pr>[0-9]+))?, ",
    )
    .expect("static grant grammar")
});
static GO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^GO (?:[A-Za-z0-9_./-]+ PR )?`?#(?P<pr>[0-9]+)\b.*\bGO-HEAD `?[a-fA-F0-9]{40}\b")
        .expect("static GO grammar")
});

/// Resolve one live grant for the literal owner using the host's routing configuration.
pub fn lookup(session: &str, scope: Scope<'_>) -> Option<String> {
    let authority = authority::Authority::load()?;
    match scope {
        Scope::Push { workspace, .. } => {
            let binding = sessions::binding(session, workspace)?;
            authority.lookup(
                binding.owner.as_deref().unwrap_or(session),
                scope,
                Some(&binding.item),
            )
        }
        Scope::Decision(_) => authority.lookup(session, scope, None),
    }
}

/// Extract decision cells from table rows, outside fenced examples.
fn rows(log: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut fence = None;
    log.lines().filter_map(move |line| {
        let text = line.trim_start_matches(' ');
        if line.len() - text.len() <= 3 {
            for marker in ['`', '~'] {
                let width = text.chars().take_while(|&ch| ch == marker).count();
                if width >= 3 {
                    match fence {
                        None => fence = Some((marker, width)),
                        Some((open, minimum))
                            if marker == open
                                && width >= minimum
                                && text[width..].trim().is_empty() =>
                        {
                            fence = None;
                        }
                        _ => {}
                    }
                    return None;
                }
            }
        }
        if fence.is_some() || !line.starts_with('|') || !line.trim_end().ends_with('|') {
            return None;
        }
        let mut cells = line[1..].split('|').map(str::trim);
        let id = cells.next()?;
        let number = id.strip_prefix("D-")?;
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let project = cells.next()?;
        let cell = cells.next()?;
        let decision = cell
            .strip_prefix('(')
            .and_then(|text| text.split_once(") "))
            .filter(|(stamp, _)| stamp.ends_with("Z, date -u"))
            .map_or(cell, |(_, decision)| decision);
        Some((id, project, decision))
    })
}

/// Determine if a newer positive GO ends this grant. Unknown lane identity ends it.
fn ended(decision: &str, id: &str, grant: &Grant<'_>, pr: Option<&str>) -> bool {
    if decision == "GO" {
        return true;
    }
    let Some(rest) = decision.strip_prefix("GO ") else {
        return false;
    };
    let Some(go) = GO.captures(decision) else {
        return true;
    };
    let words = rest.split(|ch: char| ch.is_whitespace() || ",;()`[]{}<>".contains(ch));
    let mut other_lane = false;
    let mut scope = true;
    let mut previous = "";
    for word in words.filter(|word| !word.is_empty()) {
        if [id, grant.reference, grant.item].contains(&word.trim_end_matches('.')) {
            return true;
        }
        // Only the GO scope can prove disjointness. Narrative may name other refs or items.
        scope &= word != "GO-HEAD";
        other_lane |= (scope
            && (word.starts_with("refs/heads/")
                || word.split_once(':').is_some_and(|(project, item)| {
                    !project.is_empty()
                        && item.starts_with(|ch: char| ch.is_ascii_uppercase())
                        && item.bytes().all(|b| {
                            b.is_ascii_uppercase() || b.is_ascii_digit() || b"._-".contains(&b)
                        })
                })))
            || (previous == "grant"
                && word
                    .strip_prefix("D-")
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())));
        previous = word;
    }
    if let Some(bound) = pr {
        return &go["pr"] == bound;
    }
    !other_lane
}

/// Read one qualified key from an item field or an explicitly single-item batch field.
fn lane_item<'a>(field: &'a str, project: &str) -> Option<&'a str> {
    let key = if let Some(batch) = field.strip_prefix("Batch ") {
        let (number, item) = batch.strip_suffix(')')?.split_once(" (")?;
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        item
    } else {
        field
            .strip_prefix("lane item ")
            .or_else(|| field.strip_prefix("item "))
            .unwrap_or(field)
    };
    let (qualifier, item) = key.split_once(':')?;
    (qualifier == project
        && item.starts_with(|ch: char| ch.is_ascii_uppercase())
        && item
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b"._-".contains(&b)))
    .then_some(key)
}

/// Select a single literal grant from a newest-first committed log.
fn live<'a>(log: &'a str, project: &str, owner: &str, scope: Scope<'_>) -> Option<Grant<'a>> {
    if owner.is_empty() {
        return None;
    }
    let mut newer: Vec<&str> = Vec::new();
    let mut ids = HashSet::new();
    let mut lane_refs = HashSet::new();
    let mut found: Option<Grant<'_>> = None;
    for (id, _, decision) in rows(log).filter(|(_, name, _)| *name == project) {
        if !ids.insert(id) {
            return None;
        }
        if let Some(parts) = GRANT.captures(decision) {
            let field = |name| parts.name(name).map(|value| value.as_str());
            let reference = field("reference")?;
            let Some(item) = lane_item(field("lane")?, project) else {
                continue;
            };
            let tail = &decision[parts.get(0)?.end()..];
            if field("project") != Some(project)
                || !tail
                    .strip_prefix(SCOPE)
                    .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(['.', ';', ' ']))
            {
                continue;
            }
            let grant = Grant { reference, item };
            let related = match scope {
                Scope::Push {
                    reference: target, ..
                } => target == reference,
                Scope::Decision(target) => target == id,
            };
            if !lane_refs.insert(reference)
                && (related || found.as_ref().is_some_and(|g| g.reference == reference))
            {
                return None;
            }
            if related
                && field("owner") == Some(owner)
                && !newer.iter().any(|row| ended(row, id, &grant, field("pr")))
            {
                found = Some(grant);
            }
        }
        newer.push(decision);
    }
    found
}

#[cfg(test)]
mod tests;
