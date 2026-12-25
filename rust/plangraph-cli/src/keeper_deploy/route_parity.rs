//! The routes the running Keeper serves, compared with the route tables of main.
//!
//! No request carries a token: the Keeper decides whether it has a route before it authenticates.
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock};

#[cfg(test)]
#[path = "route_parity_tests.rs"]
pub(crate) mod tests;

/// The files of main that name the routes, in the order `parse` takes them.
pub(crate) const SOURCES: [&str; 4] = [
    "src/plangraph/keeper/api_routes.py",
    "src/plangraph/keeper/api.py",
    "src/plangraph/inbox/routes.py",
    "rust/plangraph-cli/src/keeper_deploy/native_routes.txt",
];

/// The verbs served per method.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Routes {
    pub(crate) get: BTreeSet<String>,
    pub(crate) post: BTreeSet<String>,
}

impl Routes {
    fn of(&mut self, write: bool) -> &mut BTreeSet<String> {
        if write {
            &mut self.post
        } else {
            &mut self.get
        }
    }
}

/// Read the route tables. A statement about a table that this does not know is an error.
pub(crate) fn parse(sources: &[String; 4]) -> Result<Routes, String> {
    let [api_routes, api, inbox, native] = sources;
    let inbox = table(inbox, &Routes::default())?;
    let mut routes = table(api_routes, &inbox)?;
    if [&routes.get, &routes.post, &inbox.get, &inbox.post]
        .iter()
        .any(|table| table.is_empty())
    {
        return Err("a route table of main is empty".into());
    }
    let added = table(api, &inbox)?;
    routes.get.extend(added.get);
    routes.post.extend(added.post);
    for line in native.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        match line.split_whitespace().collect::<Vec<_>>()[..] {
            [] => {}
            ["GET", name] => {
                routes.get.insert(name.to_owned());
            }
            ["POST", name] => {
                routes.post.insert(name.to_owned());
            }
            _ => return Err(format!("unreadable native route line: {line}")),
        }
    }
    Ok(routes)
}

/// The statements of one Python file that build `READ_VERBS` and `WRITE_VERBS`.
fn table(source: &str, inbox: &Routes) -> Result<Routes, String> {
    static BUILD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^_?(READ|WRITE)_VERBS(?:\s*:[^=]+)?(\s*\|?=\s*|\.add\()(.*)$").unwrap()
    });
    static CHANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b_?(READ|WRITE)_VERBS\s*(\.(add|update|discard|remove|clear|pop|",
            r"difference_update|intersection_update|symmetric_difference_update)\b|",
            r"(\||-|&|\^)?=($|[^=]))",
            // An annotation that `BUILD` did not take.
            r"|^\s*_?(READ|WRITE)_VERBS\s*:"
        ))
        .unwrap()
    });
    let mut routes = Routes::default();
    let mut lines = source
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim_end());
    while let Some(line) = lines.next() {
        let Some(found) = BUILD.captures(line) else {
            if CHANGE.is_match(line) {
                return Err(format!("unreadable route statement: {}", line.trim()));
            }
            continue;
        };
        let write = &found[1] == "WRITE";
        let mut value = found[3].trim().to_owned();
        if found[2].starts_with(".add") {
            let name = value.strip_suffix(')').and_then(quoted);
            let name = name.ok_or_else(|| format!("unreadable route statement: {line}"))?;
            routes.of(write).insert(name.to_owned());
        } else if value == format!("_inbox.{}_VERBS", &found[1]) {
            let names = if write { &inbox.post } else { &inbox.get };
            routes.of(write).extend(names.iter().cloned());
        } else {
            while value.starts_with('{') && !value.ends_with('}') {
                let next = lines.next().ok_or("a route set does not end")?;
                value.push_str(next.trim());
            }
            let body = value.strip_prefix('{').and_then(|v| v.strip_suffix('}'));
            let body = body.ok_or_else(|| format!("unreadable route statement: {line}"))?;
            for entry in body.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                let name = quoted(entry).ok_or_else(|| format!("unreadable route: {entry}"))?;
                routes.of(write).insert(name.to_owned());
            }
        }
    }
    Ok(routes)
}

/// The route named by one Python string literal.
fn quoted(text: &str) -> Option<&str> {
    let text = text.trim();
    let name = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            text.strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })?;
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    (!name.is_empty() && name.chars().all(word)).then_some(name)
}

/// Send `(method, path)` without a token and return the status with the body.
pub(crate) type Ask<'a> = dyn FnMut(&str, &str) -> Result<(u16, String), String> + 'a;

/// The routes of `routes` that the Keeper behind `ask` does not serve. Any answer
/// that does not settle a route is an error: it is never counted as served.
pub(crate) fn missing(routes: &Routes, ask: &mut Ask<'_>) -> Result<Vec<String>, String> {
    let (status, body) = ask("GET", "v1/health")?;
    let health = serde_json::from_str::<Value>(&body).unwrap_or_default();
    if status != 200 || health["status"] != "ok" {
        return Err(format!("the running keeper answers health with {status}"));
    }
    let mut missing = Vec::new();
    for name in routes.get.union(&routes.post) {
        let path = format!("v1/{name}");
        let both = routes.get.contains(name) && routes.post.contains(name);
        for (method, other, listed) in [("GET", "POST", &routes.get), ("POST", "GET", &routes.post)]
        {
            if !listed.contains(name) {
                continue;
            }
            // The other method of a one-method route answers without an audit row.
            if !both {
                let (status, body) = ask(other, &path)?;
                match status {
                    405 => continue,
                    404 if body.contains("no route") => {
                        missing.push(format!("{method} /{name}"));
                        continue;
                    }
                    401 | 403 => {}
                    _ => return Err(format!("{other} /{name} answered {status}")),
                }
            }
            let (status, body) = ask(method, &path)?;
            match status {
                401 | 403 => {}
                405 => missing.push(format!("{method} /{name}")),
                404 if body.contains("no route") => missing.push(format!("{method} /{name}")),
                _ => return Err(format!("{method} /{name} answered {status}")),
            }
        }
    }
    Ok(missing)
}
