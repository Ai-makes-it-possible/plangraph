//! Read branch-required checks for an exact GitHub commit.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Required = Vec<(String, Option<u64>)>;

/// Read the branch's required contexts and app restrictions.
pub fn required_checks(
    mut read: impl FnMut(&str) -> Result<Value, String>,
) -> Result<Required, String> {
    let settings = read("branches/main/protection/required_status_checks")?;
    let mut required: Required = settings["checks"]
        .as_array()
        .ok_or("main required checks unavailable")?
        .iter()
        .map(|row| {
            Ok((
                row["context"]
                    .as_str()
                    .ok_or("required check missing name")?
                    .into(),
                row["app_id"].as_u64(),
            ))
        })
        .collect::<Result<_, String>>()?;
    if let Some(contexts) = settings["contexts"].as_array() {
        for context in contexts {
            let name = context.as_str().ok_or("required context missing name")?;
            if !required.iter().any(|(listed, _)| listed == name) {
                required.push((name.into(), None));
            }
        }
    }
    Ok(required)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    Green(Option<i64>),
    Red(String),
    Pending,
}

/// A completed required observation on the queried commit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckEvidence {
    pub context: String,
    pub id: Option<u64>,
    pub conclusion: String,
    pub source: CheckSource,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckSource {
    CheckRun,
    CommitStatus,
}

impl CheckEvidence {
    pub fn from_observation(row: &Value) -> Option<Self> {
        let (context, conclusion, source) = if let Some(context) = row["context"].as_str() {
            (context, row["state"].as_str()?, CheckSource::CommitStatus)
        } else {
            (
                row["name"].as_str()?,
                row["conclusion"].as_str()?,
                CheckSource::CheckRun,
            )
        };
        Some(Self {
            context: context.into(),
            id: row["id"].as_u64(),
            conclusion: conclusion.into(),
            source,
        })
    }

    pub fn valid_for(&self, green: bool) -> bool {
        !self.context.trim().is_empty()
            && if green {
                self.conclusion == "success"
            } else {
                failed(self.source, &self.conclusion)
            }
    }
}

fn failed(source: CheckSource, conclusion: &str) -> bool {
    match source {
        CheckSource::CheckRun => matches!(
            conclusion,
            "failure" | "cancelled" | "timed_out" | "action_required" | "startup_failure"
        ),
        CheckSource::CommitStatus => matches!(conclusion, "error" | "failure"),
    }
}

/// Name a failing required context for the exact head even when another context is still pending.
pub fn gates(
    read: impl FnMut(&str, Option<&str>) -> Result<Vec<Value>, String>,
    head: &str,
    required: &[(String, Option<u64>)],
) -> Result<Gate, String> {
    gates_with_checks(read, head, required, |_| {})
}

/// Report the completed required check runs and commit statuses used to classify this head.
pub fn gates_with_checks(
    mut read: impl FnMut(&str, Option<&str>) -> Result<Vec<Value>, String>,
    head: &str,
    required: &[(String, Option<u64>)],
    mut evidence: impl FnMut(&Value),
) -> Result<Gate, String> {
    if required.is_empty() {
        return Ok(Gate::Pending);
    }
    let checks = read(
        &format!("commits/{head}/check-runs?filter=latest&per_page=100"),
        Some("check_runs"),
    )?;
    let statuses = if required.iter().any(|(_, app)| app.is_none()) {
        read(&format!("commits/{head}/statuses?per_page=100"), None)?
    } else {
        Vec::new()
    };
    let mut pending = false;
    let mut green_at = Some(i64::MIN);
    for (name, app) in required {
        let mut green = false;
        for check in checks.iter().filter(|check| {
            check["head_sha"] == head
                && check["name"] == name.as_str()
                && app.is_none_or(|id| check["app"]["id"] == id)
        }) {
            if check["status"] != "completed" {
                pending = true;
            } else if check["conclusion"]
                .as_str()
                .is_some_and(|state| failed(CheckSource::CheckRun, state))
            {
                evidence(check);
                return Ok(Gate::Red(name.clone()));
            } else if check["conclusion"] == "success" {
                evidence(check);
                green = true;
                green_at = latest_success(green_at, &check["completed_at"]);
            } else {
                pending = true;
            }
        }
        if app.is_none() {
            if let Some(status) = statuses
                .iter()
                .find(|status| status["context"] == name.as_str())
            {
                match status["state"].as_str() {
                    Some("success") => {
                        evidence(status);
                        green = true;
                        green_at = latest_success(green_at, &status["updated_at"]);
                    }
                    Some(state) if failed(CheckSource::CommitStatus, state) => {
                        evidence(status);
                        return Ok(Gate::Red(name.clone()));
                    }
                    _ => pending = true,
                }
            }
        }
        pending |= !green;
    }
    Ok(if pending {
        Gate::Pending
    } else {
        Gate::Green(green_at)
    })
}

/// A missing success timestamp leaves the green gate usable without proving its age.
fn latest_success(latest: Option<i64>, timestamp: &Value) -> Option<i64> {
    let completed = chrono::DateTime::parse_from_rfc3339(timestamp.as_str()?).ok()?;
    Some(latest?.max(completed.timestamp()))
}

/// Decode every page, requiring a response even when the result set is empty.
pub fn parse_pages(raw: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
    // --paginate emits successive JSON values, including on older gh releases
    // that do not support --slurp.
    if raw.trim().is_empty() {
        return Err("missing gh response".into());
    }
    let pages = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
    let mut result = Vec::new();
    for page in pages {
        let page = page.map_err(|_| "invalid gh JSON")?;
        let rows = field
            .map_or(&page, |f| &page[f])
            .as_array()
            .ok_or("missing gh rows")?;
        result.extend(rows.iter().cloned());
    }
    Ok(result)
}

#[cfg(test)]
#[test]
fn a_green_check_on_another_head_cannot_settle_the_pull_request() {
    use serde_json::json;

    let head = "1".repeat(40);
    let answer = gates(
        |endpoint, field| {
            assert!(endpoint.starts_with(&format!("commits/{head}/")));
            assert_eq!(field, Some("check_runs"));
            Ok(vec![json!({
                    "head_sha":"2".repeat(40),"name":"ci-gate","app":{"id":1},
                    "status":"completed","conclusion":"success"
            })])
        },
        &head,
        &[("ci-gate".into(), Some(1))],
    )
    .unwrap();
    assert_eq!(answer, Gate::Pending);
}

#[test]
fn a_failed_required_commit_status_supplies_its_evidence() {
    use serde_json::json;

    let status = json!({"id":17,"context":"ci-gate","state":"failure"});
    let mut evidence = Vec::new();
    let answer = gates_with_checks(
        |_, field| {
            Ok(if field.is_some() {
                vec![]
            } else {
                vec![status.clone()]
            })
        },
        &"1".repeat(40),
        &[("ci-gate".into(), None)],
        |row| evidence.push(row.clone()),
    )
    .unwrap();
    assert_eq!(answer, Gate::Red("ci-gate".into()));
    assert_eq!(evidence, [status]);
}
