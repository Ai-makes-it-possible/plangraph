use super::{close_scope, scoped_parts, PartScope};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
pub(super) struct Request {
    key: String,
    project: String,
    rows: Vec<(String, Vec<String>)>,
    superseded: BTreeSet<String>,
    indexes: Vec<(String, Index)>,
}

#[derive(Deserialize)]
pub(super) struct Index {
    #[serde(default)]
    origin_stale: bool,
    #[serde(default)]
    revision_order: Vec<String>,
    #[serde(default)]
    merged_history: BTreeMap<String, (Vec<String>, Value)>,
}

#[derive(Deserialize)]
pub(super) struct Book {
    rows: BTreeMap<String, Vec<String>>,
    index: BTreeMap<String, Vec<String>>,
    superseded: BTreeMap<String, String>,
}

type Indexes = Vec<(String, Option<Index>)>;

pub(super) fn snapshot(
    (indexes, mut book, key, project_name): (Indexes, Book, String, String),
) -> Option<Value> {
    let rows = book
        .index
        .remove(&key)?
        .into_iter()
        .filter_map(|id| book.rows.remove(&id).map(|rows| (id, rows)))
        .collect();
    project(Request {
        key,
        project: project_name,
        rows,
        superseded: book.superseded.into_keys().collect(),
        indexes: indexes
            .into_iter()
            .filter_map(|(name, index)| Some((name, index?)))
            .collect(),
    })
}

impl Index {
    fn revision(&self, prefix: &str) -> Option<&str> {
        let offset = self
            .revision_order
            .partition_point(|sha| sha.as_str() < prefix);
        let sha = self.revision_order.get(offset)?.as_str();
        (sha.starts_with(prefix)
            && !self
                .revision_order
                .get(offset + 1)
                .is_some_and(|sha| sha.starts_with(prefix)))
        .then_some(sha)
    }

    fn commit(&self, sha: &str) -> Option<&Value> {
        self.merged_history
            .get(sha)
            .map(|(_, commit)| commit)
            .filter(|commit| commit.is_object())
    }

    /// Bind the unique part prefix to the same introducing merge as the GO head.
    fn part(&self, head: &str, prefix: &str, pr: u64) -> Option<&Value> {
        let sha = self.revision(prefix)?;
        if sha == head {
            return None;
        }
        let part = self.commit(sha)?;
        let merge = &self.commit(head)?["merge"];
        if merge["pr"] != pr || part["merge"] != *merge {
            return None;
        }
        let mut seen = BTreeSet::new();
        let mut pending = vec![head];
        while let Some(next) = pending.pop() {
            if next == sha {
                return Some(part);
            }
            if seen.insert(next) {
                if let Some((parents, _)) = self.merged_history.get(next) {
                    pending.extend(parents.iter().map(String::as_str));
                }
            }
        }
        None
    }
}

/// Select the delivery attested by the decision and the warmed repository history.
pub(super) fn project(mut request: Request) -> Option<Value> {
    request.rows.sort_by(|(left, _), (right, _)| {
        right.len().cmp(&left.len()).then_with(|| right.cmp(left))
    });
    for (id, rows) in request.rows {
        let [row] = rows.as_slice() else { continue };
        if request.superseded.contains(&id) {
            continue;
        }
        let mut cells = row.split('|').skip(2).map(str::trim);
        let (Some(project), Some(cell)) = (cells.next(), cells.next()) else {
            continue;
        };
        let indexes: Vec<_> = request
            .indexes
            .iter()
            .filter(|(name, index)| {
                !index.origin_stale && (project == request.project || project == name)
            })
            .map(|(_, index)| index)
            .collect();
        if indexes.is_empty() {
            continue;
        }
        if let Some(Some(sha)) = close_scope::closes([cell]).get(request.key.as_str()) {
            let sha = sha.to_ascii_lowercase();
            return indexes.iter().find_map(|index| {
                let sha = index.revision(&sha)?;
                let commit = index.commit(sha)?;
                (commit["merge"]["sha"] == sha)
                    .then(|| source(commit, format!("Close decision {id}")))
            });
        }
        let part = PartScope {
            cell: cell.into(),
            project: project.into(),
            key: request.key.clone(),
        };
        if let Some((pr, head, groups)) = scoped_parts(&part) {
            for group in groups {
                for index in &indexes {
                    if let Some(commit) =
                        group.iter().find_map(|token| index.part(&head, token, pr))
                    {
                        return Some(source(commit, format!("GO part {id}")));
                    }
                }
            }
        }
    }
    None
}

fn source(commit: &Value, origin: String) -> Value {
    let mut commit = commit.clone();
    commit["source"] = origin.into();
    commit
}
