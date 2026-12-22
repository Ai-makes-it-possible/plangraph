//! `plangraph pull-requests`: every open pull request with the one reason it waits for.
use crate::{
    atomic,
    ci_watch::github::{self, Gh, Github},
    oversight::checks::ready,
    review::{gate, part_report},
    wait_ci::rollup::FAILED,
};
use chrono::{SecondsFormat, Utc};
use pg_worker_core::{
    redact::redact,
    review_split::SeatVerdict,
    review_text,
    run::record::{normalize_item_key, valid_item_key},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

const USAGE: &str = "usage: plangraph pull-requests [--json] [--out PATH]";
/// All GitHub calls of one collection share this limit.
const TIME_LIMIT: Duration = Duration::from_secs(60);
const WORKERS: usize = 8;
const QUEUE: &str = "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){\
mergeQueue(branch:\"main\"){entries(first:100){nodes{position pullRequest{number}}}}}}";

type Env = BTreeMap<String, String>;
type Client<'a> = dyn Fn() -> Box<dyn Github> + Sync + 'a;

/// What the stored reviews say about the heads of the listed pull requests.
#[derive(Default)]
struct Reviews {
    /// Heads accepted on exactly that commit.
    accepted: BTreeSet<String>,
    /// Heads a stored approval of an ancestor still covers.
    covered: BTreeSet<String>,
    /// Heads a review asked to change, with the number of open HIGH and MED when it is known.
    changes: BTreeMap<String, Option<usize>>,
}

/// Where the stored reviews live and which accept gate counts them.
struct Store<'a> {
    home: &'a Path,
    repo: &'a Path,
    env: &'a Env,
}

impl Store<'_> {
    fn read(&self, slug: &str, pulls: &[Value]) -> Result<Reviews, String> {
        let accept_dir = self.env.get("PG_LAND_ACCEPT_DIR").map(Path::new);
        let single = self.env.get("PG_LAND_SINGLE_SEAT").map(String::as_str);
        let mut reviews = Reviews {
            accepted: ready::accepted_heads(self.home, slug, pulls, accept_dir, single)?,
            ..Reviews::default()
        };
        let mut heads = BTreeSet::new();
        for pull in pulls {
            let Some(head) = pull["head"]["sha"].as_str() else {
                continue;
            };
            heads.insert(head);
            let base = pull["base"]["sha"].as_str().unwrap_or_default();
            match gate::approved(self.repo, head, base) {
                Some(reviewed) if reviewed == head => reviews.accepted.insert(reviewed),
                Some(_) => reviews.covered.insert(head.to_owned()),
                None => false,
            };
        }
        self.changes(&heads, &mut reviews.changes)?;
        Ok(reviews)
    }

    /// REQUEST_CHANGES answers of review seats, and the rounds a native writer recorded.
    fn changes(
        &self,
        heads: &BTreeSet<&str>,
        changes: &mut BTreeMap<String, Option<usize>>,
    ) -> Result<(), String> {
        let root = self.home.join(".local/state/plangraph/runs");
        let runs = fs::read_dir(root).map_err(|_| "run records unavailable")?;
        let mut findings = BTreeMap::<String, BTreeSet<String>>::new();
        for run in runs.flatten() {
            let Some(record) = read_json(&run.path().join("record.json")) else {
                continue;
            };
            for round in record["reviews"].as_array().into_iter().flatten() {
                let head = round["head"].as_str().unwrap_or_default();
                if round["verdict"] == "REQUEST_CHANGES" && heads.contains(head) {
                    changes.entry(head.to_owned()).or_default();
                }
            }
            let head = record["head_sha"].as_str().unwrap_or_default();
            if record["role"] != "review" || !heads.contains(head) {
                continue;
            }
            let answer = review_text::record_answer(&record).unwrap_or_default();
            let verdict =
                review_text::completed_seat_verdict(&record, &answer).map(|d| d.verdict());
            if verdict != Some(SeatVerdict::RequestChanges) {
                continue;
            }
            changes.entry(head.to_owned()).or_default();
            findings.entry(head.to_owned()).or_default().extend(
                part_report::findings(&record)
                    .into_iter()
                    .filter(|(level, _)| level != "LOW")
                    .map(|(_, line)| line),
            );
        }
        for (head, lines) in findings {
            if !lines.is_empty() {
                changes.insert(head, Some(lines.len()));
            }
        }
        Ok(())
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// The merge queue of main: pull request number to its place.
fn merge_queue(gh: &mut dyn Github, slug: &str) -> Result<BTreeMap<u64, u64>, String> {
    let (owner, name) = slug.split_once('/').ok_or("invalid repository")?;
    let reply = gh.graphql(QUEUE, &[("owner", owner), ("name", name)])?;
    let repository = &reply["data"]["repository"];
    if !reply["errors"].is_null() || !repository.is_object() {
        return Err("merge queue unavailable".into());
    }
    repository["mergeQueue"]["entries"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|node| {
            node["pullRequest"]["number"]
                .as_u64()
                .zip(node["position"].as_u64())
                .ok_or_else(|| "invalid merge queue entry".into())
        })
        .collect()
}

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

/// The checks of one head: the failed names, how many are done and how many there are.
fn checks(gh: &mut dyn Github, head: &str) -> Result<(Vec<String>, usize, usize), &'static str> {
    let runs = gh
        .pages(
            &format!("commits/{head}/check-runs?filter=latest&per_page=100"),
            Some("check_runs"),
        )
        .map_err(|_| "check runs")?;
    let statuses = gh
        .pages(&format!("commits/{head}/statuses?per_page=100"), None)
        .map_err(|_| "commit statuses")?;
    // Per name: the newest report decides. `None` is still running.
    let mut newest = BTreeMap::<&str, (u64, Option<bool>)>::new();
    for run in &runs {
        let name = run["name"].as_str().unwrap_or("?");
        let id = run["id"].as_u64().unwrap_or_default();
        let failed = (run["status"] == "completed").then(|| {
            run["conclusion"]
                .as_str()
                .is_some_and(|conclusion| FAILED.contains(&conclusion))
        });
        if newest.get(name).is_none_or(|(seen, _)| *seen <= id) {
            newest.insert(name, (id, failed));
        }
    }
    // The status list is newest first.
    for status in &statuses {
        let failed = match status["state"].as_str() {
            Some("success") => Some(false),
            Some("failure" | "error") => Some(true),
            _ => None,
        };
        newest
            .entry(status["context"].as_str().unwrap_or("?"))
            .or_insert((0, failed));
    }
    let failed = newest
        .iter()
        .filter(|(_, (_, failed))| *failed == Some(true))
        .map(|(name, _)| (*name).to_owned())
        .collect();
    let done = newest
        .values()
        .filter(|(_, failed)| failed.is_some())
        .count();
    Ok((failed, done, newest.len()))
}

/// The first reason that holds; `Err` names the query whose failure leaves it open.
fn reason(
    gh: &mut dyn Github,
    pull: &Value,
    number: u64,
    queue: &Result<BTreeMap<u64, u64>, String>,
    reviews: &Result<Reviews, String>,
) -> Result<Wait, &'static str> {
    if let Ok(queue) = queue {
        if let Some(place) = queue.get(&number) {
            return Ok(wait("in_queue", place.to_string()));
        }
    }
    if pull["draft"] == true {
        return Ok(wait("draft", None));
    }
    if queue.is_err() {
        return Err("merge queue");
    }
    let detail = gh
        .value(&format!("pulls/{number}"))
        .map_err(|_| "pull request")?;
    if detail["mergeable"] == false {
        return Ok(wait("conflict", None));
    }
    let head = pull["head"]["sha"].as_str().ok_or("pull request head")?;
    let (failed, done, total) = checks(gh, head)?;
    if !failed.is_empty() {
        let names: Vec<_> = failed.into_iter().take(5).collect();
        return Ok(wait("check_failed", names.join(", ")));
    }
    let reviews = reviews.as_ref().map_err(|_| "review records")?;
    if !reviews.accepted.contains(head) {
        if let Some(open) = reviews.changes.get(head) {
            return Ok(wait("finding_open", open.map(|count| count.to_string())));
        }
        if !reviews.covered.contains(head) {
            return Ok(wait("review_missing", None));
        }
    }
    if total == 0 || done < total {
        return Ok(wait("checks_running", format!("{done} of {total}")));
    }
    if detail["mergeable"] != true {
        return Err("mergeability");
    }
    Ok(wait("decision_missing", None))
}

/// Keys of `Plan-Item:` lines, else the keys the body mentions.
fn items(messages: &[Value], body: &str) -> Vec<String> {
    fn trailers(text: &str, keys: &mut BTreeSet<String>) {
        for line in text.lines() {
            let Some(value) = line.strip_prefix("Plan-Item:") else {
                continue;
            };
            keys.extend(key(value.split_whitespace().next().unwrap_or_default()));
        }
    }
    fn key(token: &str) -> Option<String> {
        let key = normalize_item_key(token.trim_end_matches(['.', ':']));
        valid_item_key(&key).then_some(key)
    }
    let mut keys = BTreeSet::new();
    for commit in messages {
        trailers(
            commit["commit"]["message"].as_str().unwrap_or_default(),
            &mut keys,
        );
    }
    if keys.is_empty() {
        trailers(body, &mut keys);
    }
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

/// Text from GitHub without credential shapes or this host's home path.
fn public(text: &str, home: &Path) -> String {
    let text = redact(text);
    match home.to_str().filter(|home| home.len() > 1) {
        Some(home) => text.replace(home, "~"),
        None => text,
    }
}

fn row(
    gh: &mut dyn Github,
    pull: &Value,
    home: &Path,
    queue: &Result<BTreeMap<u64, u64>, String>,
    reviews: &Result<Reviews, String>,
) -> Value {
    let number = pull["number"].as_u64().unwrap_or_default();
    let commits = gh.pages(&format!("pulls/{number}/commits?per_page=100"), None);
    let found = items(
        commits.as_deref().unwrap_or(&[]),
        pull["body"].as_str().unwrap_or_default(),
    );
    let Wait { code, detail } = reason(gh, pull, number, queue, reviews)
        .unwrap_or_else(|query| wait("unknown", query.to_owned()));
    json!({
        "number": number,
        "title": public(pull["title"].as_str().unwrap_or_default(), home),
        "url": pull["html_url"],
        "author": pull["user"]["login"],
        "items": found,
        "head": pull["head"]["sha"],
        "base": pull["base"]["ref"],
        "opened_at": pull["created_at"],
        "updated_at": pull["updated_at"],
        "waits_for": code,
        "detail": detail.map(|detail| public(&detail, home)),
        "queue_position": queue.as_ref().ok().and_then(|queue| queue.get(&number)),
    })
}

/// All open pull requests, or why the list itself cannot be read.
fn collect(
    client: &Client<'_>,
    slug: &str,
    home: &Path,
    reviews: impl FnOnce(&[Value]) -> Result<Reviews, String>,
) -> Result<Vec<Value>, String> {
    let mut gh = client();
    let pulls = gh
        .pages("pulls?state=open&per_page=100", None)
        .map_err(|_| "pull request list unavailable")?;
    let queue = merge_queue(gh.as_mut(), slug);
    let reviews = reviews(&pulls);
    let next = AtomicUsize::new(0);
    let rows = Mutex::new(vec![Value::Null; pulls.len()]);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(pulls.len()) {
            scope.spawn(|| {
                let mut gh = client();
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(pull) = pulls.get(index) else {
                        break;
                    };
                    let row = row(gh.as_mut(), pull, home, &queue, &reviews);
                    rows.lock().unwrap_or_else(|e| e.into_inner())[index] = row;
                }
            });
        }
    });
    Ok(rows.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// A failed list keeps the last good one and says since when it was good.
fn document(
    listing: Result<Vec<Value>, String>,
    previous: Option<Value>,
    repository: &str,
    now: &str,
) -> Value {
    let previous = previous.unwrap_or(Value::Null);
    let (rows, last_good, error) = match listing {
        Ok(rows) => (json!(rows), json!(now), Value::Null),
        Err(error) => (
            previous["pull_requests"]
                .as_array()
                .map_or_else(|| json!([]), |rows| json!(rows)),
            previous["last_good_at"].clone(),
            json!(error),
        ),
    };
    json!({"schema":1,"generated_at":now,"repository":repository,"last_good_at":last_good,
        "error":error,"pull_requests":rows})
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

/// The token file of `render.env` provides `GH_TOKEN` to `gh`; it is never printed or stored.
fn load_token(env: &Env) {
    if env.contains_key("GH_TOKEN") {
        return;
    }
    let token = env
        .get("PLANGRAPH_GH_TOKEN_FILE")
        .and_then(|file| fs::read_to_string(file).ok())
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("GH_TOKEN=").map(str::to_owned))
        });
    if let Some(token) = token {
        std::env::set_var("GH_TOKEN", token);
    }
}

fn repository(env: &Env, repo: &Path) -> Result<String, String> {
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
    load_token(&env);
    let deadline = Instant::now() + TIME_LIMIT;
    let client = {
        let slug = slug.clone();
        move || -> Box<dyn Github> {
            github::set_deadline(deadline);
            Box::new(Gh { repo: slug.clone() })
        }
    };
    let store = Store {
        home: &home,
        repo,
        env: &env,
    };
    let listing = collect(&client, &slug, &home, |pulls| store.read(&slug, pulls));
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
