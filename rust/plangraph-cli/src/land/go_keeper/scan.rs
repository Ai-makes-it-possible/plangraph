use super::{go_statement, part, scope_proof, PartProof, ScopeBatch};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct Request {
    #[serde(flatten)]
    batch: ScopeBatch,
    heads: Vec<String>,
    dated: BTreeMap<String, bool>,
    #[serde(default)]
    repo: part::Repository,
}

#[derive(Deserialize)]
pub(super) struct Single {
    #[serde(flatten)]
    batch: ScopeBatch,
    decision_id: String,
    #[serde(default)]
    repo: part::Repository,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum KeeperRequest {
    Text(String),
    Projection((Operation, Value)),
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Operation {
    ScanScopes,
    ScopeResolve,
}

/// The optional parser channel also carries structured Keeper requests.
pub(super) fn keeper_request(request: KeeperRequest) -> serde_json::Result<Value> {
    let response = match request {
        KeeperRequest::Text(cell) => json!(go_statement::statement(&cell)),
        KeeperRequest::Projection((Operation::ScanScopes, data)) => {
            json!(candidates(serde_json::from_value(data)?))
        }
        KeeperRequest::Projection((Operation::ScopeResolve, data)) => {
            json!(resolve(serde_json::from_value(data)?))
        }
    };
    Ok(json!({"statement": response}))
}

fn verify(
    (matched, proof): (bool, Option<PartProof<'_>>),
    verifier: &mut part::Verifier<'_>,
) -> (bool, Option<String>) {
    let part = proof.and_then(|proof| verifier.prove(proof));
    (matched || part.is_some(), part)
}

pub(super) fn resolve(query: Single) -> (bool, Option<String>) {
    let mut verifier = part::Verifier::new(&query.repo, &query.batch.scope.key);
    query
        .batch
        .rows
        .get(&query.decision_id)
        .map_or((false, None), |rows| {
            verify(scope_proof(rows, &query.batch.scope), &mut verifier)
        })
}

/// Pass only admissible rows to the live evidence verifier, in decision ID order.
pub(super) fn candidates(request: Request) -> Vec<String> {
    if request
        .heads
        .iter()
        .all(|head| request.dated.get(head) == Some(&true))
    {
        return Vec::new();
    }
    let mut verifier = part::Verifier::new(&request.repo, &request.batch.scope.key);
    request
        .batch
        .rows
        .iter()
        .filter(|(_, rows)| verify(scope_proof(rows, &request.batch.scope), &mut verifier).0)
        .map(|(id, _)| id.clone())
        .collect()
}
