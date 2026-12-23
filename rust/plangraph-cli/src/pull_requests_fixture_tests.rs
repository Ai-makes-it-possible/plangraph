//! GitHub's answers and a home with stored reviews for the `pull-requests` tests.
use super::super::reviews::Store;
use super::super::*;
use super::{BASE, HEAD, SLUG};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// GitHub's recorded GraphQL answers; every request is logged and nothing else is answered.
#[derive(Clone, Default)]
pub(super) struct Recorded {
    pub(super) pulls: Vec<Value>,
    pub(super) queue: Vec<Value>,
    /// Replaces every answer of the merge queue query.
    pub(super) queue_answer: Option<Value>,
    /// Further check pages by head and cursor; a null page is a null alias.
    pub(super) further: BTreeMap<(String, String), Value>,
    /// The `errors` of every answer to a further check query.
    pub(super) further_errors: Option<Value>,
    pub(super) requests: Arc<Mutex<Vec<String>>>,
}

pub(super) fn connection(nodes: &[Value], after: Option<&str>, size: usize) -> Value {
    let start: usize = after.map_or(0, |cursor| cursor.parse().unwrap());
    let end = nodes.len().min(start + size);
    json!({"nodes":nodes[start..end],
        "pageInfo":{"hasNextPage":end < nodes.len(),"endCursor":end.to_string()}})
}

impl Github for Recorded {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        self.value(endpoint).map(|_| vec![])
    }
    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        self.pages(endpoint, field)
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        self.requests.lock().unwrap().push(endpoint.to_owned());
        Err(format!("REST read of {endpoint}"))
    }
    fn graphql(&mut self, query: &str, variables: &[(&str, &str)]) -> Result<Value, String> {
        assert_eq!(variables[..2], [("owner", "owner"), ("name", "name")]);
        let after = variables.get(2).map(|(_, cursor)| *cursor);
        self.requests.lock().unwrap().push(query.to_owned());
        let repository = if query.contains("mergeQueue(") {
            if let Some(answer) = &self.queue_answer {
                return Ok(answer.clone());
            }
            json!({"mergeQueue":{"entries":connection(&self.queue, after, 100)}})
        } else if query.contains("pullRequests(") {
            json!({"pullRequests":connection(&self.pulls, after, 25)})
        } else {
            let mut repository = json!({});
            for (alias, part) in query.split("object(oid:\"").skip(1).enumerate() {
                let oid = part.split('"').next().unwrap();
                let after = part.split("after:\"").nth(1).unwrap();
                let key = (oid.to_owned(), after.split('"').next().unwrap().to_owned());
                let contexts = self.further.get(&key).ok_or("no such page")?;
                repository[format!("c{alias}")] = if contexts.is_null() {
                    Value::Null
                } else {
                    json!({"statusCheckRollup":{"contexts":contexts}})
                };
            }
            if let Some(errors) = &self.further_errors {
                return Ok(json!({"data":{"repository":repository},"errors":errors}));
            }
            repository
        };
        Ok(json!({"data":{"repository":repository}}))
    }
    fn log(&mut self, _: u64) -> Result<String, String> {
        Err("unused".into())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        Err("unused".into())
    }
}

pub(super) fn run_report(id: u64, name: &str, status: &str, conclusion: Value) -> Value {
    json!({"__typename":"CheckRun","databaseId":id,"name":name,"status":status,
        "conclusion":conclusion,"startedAt":null,"completedAt":null})
}

pub(super) fn passed(id: u64, name: &str) -> Value {
    run_report(id, name, "COMPLETED", json!("SUCCESS"))
}

pub(super) fn failed(id: u64, name: &str) -> Value {
    run_report(id, name, "COMPLETED", json!("FAILURE"))
}

pub(super) fn contexts(nodes: Value, next: Option<&str>) -> Value {
    json!({"nodes":nodes,"pageInfo":{"hasNextPage":next.is_some(),"endCursor":next}})
}

pub(super) fn pull(number: u64, head: &str) -> Value {
    json!({"number":number,"title":"A change","url":format!("https://example.invalid/{number}"),
        "body":"","isDraft":false,"mergeable":"MERGEABLE","reviewDecision":null,
        "createdAt":"2026-12-01T00:00:00Z","updatedAt":"2026-12-02T00:00:00Z",
        "author":{"__typename":"User","login":"writer"},"labels":{"nodes":[]},
        "baseRefName":"main","baseRefOid":BASE,"headRefName":"codex/batch-x",
        "headRefOid":head,"headRepository":{"nameWithOwner":SLUG},
        "history":{"totalCount":1,"nodes":[{"commit":{"message":"Change\n\nPlan-Item: plangraph:ITEM-ONE\n"}}]},
        "head":{"nodes":[{"commit":{"oid":head,"statusCheckRollup":
            {"contexts":contexts(json!([passed(1, "ci-gate")]), None)}}}]}})
}

/// A pull request with green checks, mergeable, outside the queue.
pub(super) struct World {
    pub(super) home: tempfile::TempDir,
    pub(super) github: Recorded,
}

impl World {
    pub(super) fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".local/state/plangraph/runs")).unwrap();
        let mut world = Self {
            home,
            github: Recorded::default(),
        };
        world.open(1, HEAD);
        world
    }
    pub(super) fn open(&mut self, number: u64, head: &str) {
        self.github.pulls.push(pull(number, head));
    }
    pub(super) fn set(&mut self, field: &str, value: Value) {
        self.github.pulls[0][field] = value;
    }
    pub(super) fn rollup(&mut self, index: usize, contexts: Value) {
        self.github.pulls[index]["head"]["nodes"][0]["commit"]["statusCheckRollup"] =
            json!({ "contexts": contexts });
    }
    pub(super) fn checks(&mut self, checks: Value) {
        self.rollup(0, contexts(checks, None));
    }
    pub(super) fn record(&self, run: &str, record: Value) {
        self.raw_record(run, &record.to_string());
    }
    pub(super) fn raw_record(&self, run: &str, text: &str) {
        let dir = self
            .home
            .path()
            .join(".local/state/plangraph/runs")
            .join(run);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), text).unwrap();
    }
    pub(super) fn accept(&self, head: &str) {
        self.record(
            &format!("run-{head}"),
            json!({"repo":SLUG,"reviews":[{"head":head,"verdict":"ACCEPT","head_acceptance":
                {"head":head,"seat_runs":["run-seat"],"accepted_at":1}}]}),
        );
    }
    pub(super) fn listing(&self) -> Listing {
        let env = BTreeMap::new();
        let store = Store {
            home: self.home.path(),
            repo: self.home.path(),
            env: &env,
        };
        let mut github = self.github.clone();
        collect(&mut github, SLUG, self.home.path(), |pulls| {
            store.read(SLUG, pulls)
        })
        .unwrap()
    }
    pub(super) fn rows(&self) -> Vec<Value> {
        self.listing().rows
    }
    pub(super) fn waits(&self) -> (String, Value) {
        let row = self.rows().remove(0);
        (
            row["waits_for"].as_str().unwrap().to_owned(),
            row["detail"].clone(),
        )
    }
}

pub(super) fn expect(world: &World, code: &str, detail: Value) {
    assert_eq!(world.waits(), (code.to_owned(), detail));
}
