//! Whole-graph checks, one for each problem code of the reference `views.validate`.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::snapshot::Snapshot;
use crate::{query_result, Edges};

const STATES: [&str; 11] = [
    "open",
    "ready",
    "claimed",
    "in_review",
    "done",
    "cancelled",
    "running",
    "needs_input",
    "waiting",
    "failed",
    "parked",
];

/// The starts and everything they depend on, directly or through others.
pub(crate) fn ancestors<'a>(
    starts: impl Iterator<Item = &'a str>,
    parents: &'a Edges,
) -> BTreeSet<&'a str> {
    let mut seen: BTreeSet<&str> = starts.collect();
    let mut todo: Vec<&str> = seen.iter().copied().collect();
    while let Some(node) = todo.pop() {
        for parent in parents.get(node).into_iter().flatten() {
            if seen.insert(parent) {
                todo.push(parent);
            }
        }
    }
    seen
}

type Graph<'a> = BTreeMap<&'a str, Vec<&'a str>>;

/// Strongly connected components with more than one node (Tarjan, without recursion).
fn cycles<'a>(successors: &Graph<'a>) -> Vec<Vec<&'a str>> {
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    let mut low: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut stack, mut on_stack) = (Vec::new(), BTreeSet::new());
    let mut components = Vec::new();
    for &root in successors.keys() {
        if index.contains_key(root) {
            continue;
        }
        let mut calls = vec![(root, 0)];
        while let Some(&(node, next)) = calls.last() {
            if next == 0 && !index.contains_key(node) {
                let order = index.len();
                index.insert(node, order);
                low.insert(node, order);
                stack.push(node);
                on_stack.insert(node);
            }
            if let Some(&child) = successors[node].get(next) {
                if let Some(call) = calls.last_mut() {
                    call.1 += 1;
                }
                if !index.contains_key(child) {
                    calls.push((child, 0));
                } else if on_stack.contains(child) {
                    let order = index[child].min(low[node]);
                    low.insert(node, order);
                }
                continue;
            }
            calls.pop();
            if let Some(&(parent, _)) = calls.last() {
                let order = low[node].min(low[parent]);
                low.insert(parent, order);
            }
            if low[node] == index[node] {
                let mut component = BTreeSet::new();
                while let Some(member) = stack.pop() {
                    on_stack.remove(member);
                    component.insert(member);
                    if member == node {
                        break;
                    }
                }
                if component.len() > 1 {
                    components.push(component.into_iter().collect());
                }
            }
        }
    }
    components
}

/// The first simple cycle through the smallest key of a component, successors in key order.
fn representative<'a>(component: &[&'a str], successors: &Graph<'a>) -> Vec<&'a str> {
    let members: BTreeSet<&str> = component.iter().copied().collect();
    let start = component[0];
    let mut seen = BTreeSet::from([start]);
    let mut path = vec![(start, 0)];
    while let Some(&(node, next)) = path.last() {
        let Some(&child) = successors[node].get(next) else {
            path.pop();
            continue;
        };
        if let Some(step) = path.last_mut() {
            step.1 += 1;
        }
        if child == start {
            break;
        }
        if members.contains(child) && seen.insert(child) {
            path.push((child, 0));
        }
    }
    path.into_iter().map(|(node, _)| node).collect()
}

/// Every problem of the graph, sorted by code, key and message.
pub(crate) fn hygiene(snapshot: &Snapshot) -> Value {
    let items = &snapshot.items;
    let mut problems: BTreeSet<(&str, &str, String)> = BTreeSet::new();
    let deps = |key: &str| snapshot.parents.get(key).into_iter().flatten();
    for (key, count) in &snapshot.duplicates {
        problems.insert(("dup_key", key, format!("key appears {count} times")));
    }
    for (key, item) in items {
        let key = key.as_str();
        if !STATES.contains(&item.state.as_str()) {
            let message = format!("state '{}' is not allowed", item.state);
            problems.insert(("bad_state", key, message));
        }
        for dep in deps(key) {
            if dep == key {
                problems.insert(("self_dep", key, "depends on itself".into()));
            }
            match items.get(dep) {
                None => {
                    let message = format!("depends on unknown key {dep}");
                    problems.insert(("unknown_dep", key, message));
                }
                Some(target) if target.state == "cancelled" => {
                    let message = format!("depends on cancelled item {dep}");
                    problems.insert(("depends_on_cancelled", key, message));
                }
                Some(_) => {}
            }
        }
        if let Some(target) = snapshot.details[key]
            .corrects
            .as_deref()
            .filter(|target| !target.is_empty())
        {
            let message = match items.get(target) {
                None => Some(format!("corrects unknown key {target}")),
                Some(found) if found.state != "done" => {
                    Some(format!("corrects {target} which is {}", found.state))
                }
                Some(_) => None,
            };
            if let Some(message) = message {
                problems.insert(("corrects_not_done", key, message));
            }
        }
        if item.kind.as_deref() == Some("loop") && item.state != "cancelled" {
            let exits = items
                .iter()
                .filter(|(exit, other)| {
                    other.kind.as_deref() == Some("decision")
                        && other.state != "cancelled"
                        && deps(exit).any(|dep| dep == key)
                })
                .count();
            if exits == 0 {
                let message = "no exit decision depends on this loop".into();
                problems.insert(("loop_no_exit", key, message));
            } else if exits > 1 {
                let message = format!("loop has {exits} exit decisions, only one allowed");
                problems.insert(("loop_many_exits", key, message));
            }
        }
    }
    let goals: Vec<&str> = items
        .iter()
        .filter(|(_, item)| item.kind.as_deref() == Some("goal"))
        .map(|(key, _)| key.as_str())
        .collect();
    let live: Vec<&str> = items
        .iter()
        .filter(|(_, item)| !item.terminal())
        .map(|(key, _)| key.as_str())
        .collect();
    if !live.is_empty() && goals.is_empty() {
        let message = "no goal item exists while work remains".into();
        problems.insert(("no_goal", "", message));
    }
    if !live.is_empty() && !goals.is_empty() {
        let reached = ancestors(goals.into_iter(), &snapshot.parents);
        for key in live.into_iter().filter(|key| !reached.contains(key)) {
            problems.insert(("unreachable_goal", key, "no path to a goal".into()));
        }
    }
    let successors: Graph = items
        .keys()
        .map(|key| {
            let known = deps(key).filter(|dep| items.contains_key(*dep));
            (key.as_str(), known.map(String::as_str).collect())
        })
        .collect();
    let found: Vec<_> = cycles(&successors)
        .iter()
        .map(|component| representative(component, &successors))
        .collect();
    for cycle in &found {
        let mut names = cycle.clone();
        names.push(cycle[0]);
        let message = format!("cycle: {}", names.join(" -> "));
        problems.insert(("cycle", cycle[0], message));
    }
    let n = problems.len();
    let rows: Vec<_> = problems
        .into_iter()
        .map(|(code, key, msg)| json!({"code": code, "key": key, "msg": msg}))
        .collect();
    query_result(json!(rows), n, snapshot.unmatched, 0)
}
