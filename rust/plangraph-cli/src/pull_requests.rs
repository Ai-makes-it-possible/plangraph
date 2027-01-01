//! `plangraph pull-requests`: every open pull request with the one reason it waits for.
use crate::{
    atomic,
    ci_watch::github::{self, Gh, Github},
};
use chrono::{SecondsFormat, Utc};
use pg_worker_core::{
    redact::redact,
    run::record::{normalize_item_key, valid_item_key},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "pull_requests_github.rs"]
pub(crate) mod listing;
pub(crate) use listing::merge_queue_commits;
#[path = "pull_requests_reviews.rs"]
mod reviews;
use listing::Pull;
pub(crate) use reviews::head_sha as record_head;
use reviews::{Reviews, Store};

const USAGE: &str = "usage: plangraph pull-requests [--json] [--out PATH]";
/// All GitHub calls of one collection share this limit.
const TIME_LIMIT: Duration = Duration::from_secs(60);

type Env = BTreeMap<String, String>;

#[derive(Debug, PartialEq, Eq)]
struct Wait {
    code: &'static str,
    detail: Option<String>,
}

fn wait(code: &'static str, detail: impl Into<Option<String>>) -> Wait {
    Wait {
        code,
        detail: detail.into(),
    }
}

/// The first reason that holds; `Err` names the query whose failure leaves it open.
fn reason(
    pull: &Pull,
    number: u64,
    queue: &Result<BTreeMap<u64, u64>, String>,
    reviews: &Result<Reviews, String>,
) -> Result<Wait, &'static str> {
    if let Ok(queue) = queue {
        if let Some(place) = queue.get(&number) {
            return Ok(wait("in_queue", place.to_string()));
        }
    }
    if pull.rest["draft"] == true {
        return Ok(wait("draft", None));
    }
    if queue.is_err() {
        return Err("merge queue");
    }
    if pull.mergeable == Some(false) {
        return Ok(wait("conflict", None));
    }
    let checks = pull.checks.as_ref().ok_or("check runs")?;
    let failed: Vec<_> = checks
        .iter()
        .filter(|(_, report)| report.failed() == Some(true))
        .map(|(name, _)| name.as_str())
        .take(5)
        .collect();
    if !failed.is_empty() {
        return Ok(wait("check_failed", failed.join(", ")));
    }
    let head = pull.rest["head"]["sha"]
        .as_str()
        .ok_or("pull request head")?;
    let reviews = reviews.as_ref().map_err(|_| "review records")?;
    if !reviews.accepted.contains(head) {
        if reviews.unreadable.contains(head) {
            return Err("review records");
        }
        if let Some(open) = reviews.changes.get(head) {
            return Ok(wait("finding_open", open.map(|count| count.to_string())));
        }
        if !reviews.covered.contains(head) {
            return Ok(wait("review_missing", None));
        }
    }
    let done = checks
        .values()
        .filter(|report| report.failed().is_some())
        .count();
    if checks.is_empty() || done < checks.len() {
        let total = checks.len();
        return Ok(wait("checks_running", format!("{done} of {total}")));
    }
    Ok(wait("decision_missing", None))
}

/// The token as a normalized, valid plan item key.
fn key(token: &str) -> Option<String> {
    let key = normalize_item_key(token.trim_end_matches(['.', ':']));
    valid_item_key(&key).then_some(key)
}

/// Add the keys of the `text` lines that begin with one of `trailers`.
fn trailers(text: &str, names: &[&str], keys: &mut BTreeSet<String>) {
    for line in text.lines() {
        let Some(value) = names.iter().find_map(|name| line.strip_prefix(name)) else {
            continue;
        };
        keys.extend(key(value.split_whitespace().next().unwrap_or_default()));
    }
}

/// The keys of the commits' trailers, else of those lines in the body.
fn from_trailers(messages: &[String], body: &str, names: &[&str]) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for message in messages {
        trailers(message, names, &mut keys);
    }
    if keys.is_empty() {
        trailers(body, names, &mut keys);
    }
    keys
}

/// Keys of `Plan-Item:` and `Plan-Item-Part:` lines; a free mention does not count.
pub(crate) fn trailer_items(messages: &[String], body: &str) -> Vec<String> {
    from_trailers(messages, body, &["Plan-Item:", "Plan-Item-Part:"])
        .into_iter()
        .collect()
}

/// Keys of `Plan-Item:` lines only, without any key that a `Plan-Item-Part:` line also names: the items a
/// pull request finishes, not the parts it delivers.
pub(crate) fn full_items(messages: &[String], body: &str) -> Vec<String> {
    let parts = from_trailers(messages, body, &["Plan-Item-Part:"]);
    from_trailers(messages, body, &["Plan-Item:"])
        .into_iter()
        .filter(|key| !parts.contains(key))
        .collect()
}

/// Keys of `Plan-Item:` lines, else the keys the body mentions.
fn items(messages: &[String], body: &str) -> Vec<String> {
    let mut keys = from_trailers(messages, body, &["Plan-Item:"]);
    if keys.is_empty() {
        let separate = |c: char| !(c.is_ascii_alphanumeric() || "._:-".contains(c));
        keys.extend(
            body.split(separate)
                .filter(|token| {
                    // A lower-case project and an upper-case id: not a URL or a time.
                    token.split_once(':').is_some_and(|(project, id)| {
                        project.starts_with(|c: char| c.is_ascii_lowercase())
                            && !project.contains(|c: char| c.is_ascii_uppercase())
                            && id.starts_with(|c: char| c.is_ascii_uppercase())
                            && id.contains('-')
                    })
                })
                .filter_map(key),
        );
    }
    keys.into_iter().collect()
}

/// Text without credential shapes or this host's home path.
pub(crate) fn public(text: &str, home: &Path) -> String {
    let text = redact(text);
    match home.to_str().filter(|home| home.len() > 1) {
        Some(home) => text.replace(home, "~"),
        None => text,
    }
}

/// The published row of one pull request.
fn row(
    pull: &Pull,
    home: &Path,
    queue: &Result<BTreeMap<u64, u64>, String>,
    reviews: &Result<Reviews, String>,
) -> Value {
    let rest = &pull.rest;
    let number = rest["number"].as_u64().unwrap_or_default();
    let body = rest["body"].as_str().unwrap_or_default();
    let mut found = items(&pull.messages, body);
    if pull.older_commits {
        // The older commits are not read: the body's items are added for them.
        found.extend(items(&[], body));
        found.sort();
        found.dedup();
    }
    let Wait { code, detail } = reason(pull, number, queue, reviews)
        .unwrap_or_else(|query| wait("unknown", query.to_owned()));
    let labels: Vec<_> = pull
        .labels
        .iter()
        .map(|label| public(label, home))
        .collect();
    json!({
        "number": number,
        "title": public(rest["title"].as_str().unwrap_or_default(), home),
        "url": rest["html_url"],
        "author": rest["user"]["login"],
        "items": found,
        "head": rest["head"]["sha"],
        "base": rest["base"]["ref"],
        "opened_at": rest["created_at"],
        "updated_at": rest["updated_at"],
        "mergeable": pull.mergeable,
        "labels": labels,
        "review_decision": pull.review_decision,
        "waits_for": code,
        "detail": detail.map(|detail| public(&detail, home)),
        "queue_position": queue.as_ref().ok().and_then(|queue| queue.get(&number)),
    })
}

/// The rows of one collection, how many run records it had to leave out and which pull
/// requests have more commits than were read for their items.
struct Listing {
    rows: Vec<Value>,
    skipped: usize,
    incomplete: Vec<u64>,
}

/// All open pull requests, or why the list itself cannot be read.
fn collect(
    gh: &mut dyn Github,
    slug: &str,
    home: &Path,
    reviews: impl FnOnce(&[Value]) -> Result<Reviews, String>,
) -> Result<Listing, String> {
    let pulls = listing::open_pulls(gh, slug)?;
    let queue = listing::merge_queue(gh, slug);
    let rest: Vec<_> = pulls.iter().map(|pull| pull.rest.clone()).collect();
    let reviews = reviews(&rest);
    Ok(Listing {
        rows: pulls
            .iter()
            .map(|pull| row(pull, home, &queue, &reviews))
            .collect(),
        skipped: reviews.map_or(0, |reviews| reviews.skipped.len()),
        incomplete: pulls
            .iter()
            .filter(|pull| pull.older_commits)
            .filter_map(|pull| pull.rest["number"].as_u64())
            .collect(),
    })
}

/// The previously written output, when it is readable.
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// A failed list keeps the last good one and says since when it was good.
fn document(
    listing: Result<Listing, String>,
    previous: Option<Value>,
    repository: &str,
    now: &str,
) -> Value {
    let previous = previous.unwrap_or(Value::Null);
    let kept = |field: &str| {
        previous[field]
            .as_array()
            .map_or_else(|| json!([]), |list| json!(list))
    };
    let (rows, warnings, last_good, error) = match listing {
        Ok(Listing {
            rows,
            skipped,
            incomplete,
        }) => {
            let records =
                (skipped > 0).then(|| json!({"code":"unreadable_run_records","count":skipped}));
            let items = incomplete
                .into_iter()
                .map(|number| json!({"code":"incomplete_items","number":number}));
            let warnings = records.into_iter().chain(items).collect();
            (json!(rows), Value::Array(warnings), json!(now), Value::Null)
        }
        Err(error) => (
            kept("pull_requests"),
            kept("warnings"),
            previous["last_good_at"].clone(),
            json!(error),
        ),
    };
    json!({"schema":1,"generated_at":now,"repository":repository,"last_good_at":last_good,
        "error":error,"warnings":warnings,"pull_requests":rows})
}

/// Replace `path` by a complete file the web server may read, or leave it as it was.
fn replace(path: &Path, fill: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    atomic::regular(path)?;
    atomic::stage_replacement(path, |file| {
        fill(file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        Ok(())
    })
}

/// The token of `PLANGRAPH_GH_TOKEN_FILE`, when that is set. No error names the file's content.
pub(crate) fn token(env: &Env) -> Result<Option<String>, String> {
    let Some(file) = env.get("PLANGRAPH_GH_TOKEN_FILE") else {
        return Ok(None);
    };
    fs::read_to_string(file)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.trim().strip_prefix("GH_TOKEN="))
                .map(|token| token.trim_matches(['"', '\'']).to_owned())
        })
        .filter(|token| !token.is_empty())
        .map(Some)
        .ok_or_else(|| "token file unreadable".into())
}

/// Leave `gh` no other credential: with these set it reads neither another variable nor its
/// stored login, whichever host it addresses.
pub(crate) fn use_only(token: &str) {
    std::env::remove_var("GITHUB_TOKEN");
    std::env::remove_var("GITHUB_ENTERPRISE_TOKEN");
    std::env::set_var("GH_TOKEN", token);
    std::env::set_var("GH_ENTERPRISE_TOKEN", token);
}

pub(crate) fn repository(env: &Env, repo: &Path) -> Result<String, String> {
    match env.get("PLANGRAPH_REPO") {
        Some(name) => github::repository(name),
        None => github::repository(&crate::land::git::out(
            repo,
            &["remote", "get-url", "origin"],
        )?),
    }
}

fn execute(args: &[String]) -> Result<i32, String> {
    let (mut as_json, mut out) = (false, None::<PathBuf>);
    let mut input = args.iter();
    while let Some(arg) = input.next() {
        match arg.as_str() {
            "--json" if !as_json => as_json = true,
            "--out" if out.is_none() => out = Some(input.next().ok_or(USAGE)?.into()),
            _ => return Err(USAGE.into()),
        }
    }
    let env = crate::env::default_path()
        .and_then(|base| crate::env::load(&base, std::env::vars()))
        .unwrap_or_else(|_| std::env::vars().collect());
    let home = PathBuf::from(env.get("HOME").ok_or("missing home")?);
    let repo = Path::new(".");
    let slug = repository(&env, repo)?;
    let store = Store {
        home: &home,
        repo,
        env: &env,
    };
    let listing = token(&env).and_then(|token| {
        if let Some(token) = token {
            use_only(&token);
        }
        github::set_deadline(Instant::now() + TIME_LIMIT);
        let mut gh = Gh { repo: slug.clone() };
        collect(&mut gh, &slug, &home, |pulls| store.read(&slug, pulls))
    });
    let code = i32::from(listing.is_err());
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    // A bare file name has an empty parent, which the staging directory treats as `.`.
    let previous = out.as_deref().and_then(read_json);
    let document = document(listing, previous, &slug, &now);
    let text = format!("{document}\n");
    if let Some(path) = &out {
        replace(path, |file| file.write_all(text.as_bytes()))
            .map_err(|error| format!("cannot write the output file: {}", error.kind()))?;
    }
    if as_json {
        print!("{text}");
    } else {
        for row in document["pull_requests"].as_array().into_iter().flatten() {
            println!(
                "#{} {} {} {}",
                row["number"],
                row["waits_for"].as_str().unwrap_or_default(),
                row["detail"].as_str().unwrap_or("-"),
                row["title"].as_str().unwrap_or_default()
            );
        }
    }
    if let Some(error) = document["error"].as_str() {
        eprintln!("pull-requests: {error}");
    }
    Ok(code)
}

pub fn run(args: &[String]) -> i32 {
    execute(args).unwrap_or_else(|error| {
        eprintln!("pull-requests: {error}");
        2
    })
}

#[cfg(test)]
#[path = "pull_requests_tests.rs"]
mod tests;
