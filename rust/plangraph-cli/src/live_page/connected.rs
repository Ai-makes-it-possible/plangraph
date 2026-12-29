//! Anonymous outside-in checks of the published interface.

mod agents;
mod http;
#[cfg(test)]
mod tests;

use http::{libraries, refused, require, Site};
use std::{collections::BTreeSet, path::PathBuf};
use url::Url;

#[cfg(test)]
const CONNECTED: &str = include_str!("../../../../docs/ui/CONNECTED.md");
const VIEWS: &str = include_str!("../../../../docs/ui/VIEWS.md");
const DAY: i64 = 86400;
const FLEET_AGE: i64 = 900;
const CHECKS: &[(&str, &str)] = &[
    ("start", ""),
    ("libraries", ""),
    ("build", ""),
    ("container", ""),
    ("plan", "plan.json"),
    ("groups", "groups.json"),
    ("agents", "agents.json"),
    ("pulls", "pull-requests.json"),
    ("settings", "settings.json"),
    ("telemetry", "telemetry.json"),
    ("history", "resource-history.json"),
    ("batches", super::web_batches::FILE),
    ("knowledge", "kg-export.json"),
    ("state", "GET"),
    ("answer-history", "GET"),
    ("answer", "POST"),
    ("order", "POST"),
    ("undo", "POST"),
    ("later", "POST"),
    ("more", "POST"),
    ("profile", "POST"),
    ("old-root", "/"),
    ("old-page", "/plan-cdn.html"),
    ("project-links", ""),
    ("fleet", ""),
    ("session-end", ""),
    ("alarm", ""),
    ("live-updates", ""),
    ("phone", ""),
];

/// Read the inventory's pipe-delimited Markdown rows, skipping its headers and separators.
fn table(doc: &str) -> impl Iterator<Item = Vec<&str>> {
    doc.lines().filter_map(|line| {
        let row: Vec<_> = line
            .strip_prefix("| ")?
            .strip_suffix(" |")?
            .split(" | ")
            .collect();
        (row.first()? != &"Connection" && row.first()? != &"Old view" && row.first()? != &"---")
            .then_some(row)
    })
}

/// The removal check fails closed if any row is unmapped or any connection is unresolved.
fn retirement(views: &str, all_ok: bool) -> Result<(), String> {
    let pending: Vec<_> = table(views)
        .filter(|row| row.len() != 4 || row.iter().any(|v| v.is_empty() || v.contains("missing")))
        .map(|row| row[0])
        .collect();
    if !pending.is_empty() {
        return Err(format!("missing view parity: {}", pending.join(", ")));
    }
    if table(views).next().is_none() {
        return Err("view parity table is empty".into());
    }
    if !all_ok {
        return Err("connections are not all ok".into());
    }
    Ok(())
}

/// Parse an HTTP(S) address without embedded credentials or query credentials.
fn address(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|_| "invalid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("use an HTTP(S) URL without username, password, query or fragment".into());
    }
    Ok(url)
}

struct Audit {
    base: Url,
    commit: String,
    links: Vec<Url>,
    data_dir: Option<PathBuf>,
    batches_off: bool,
    observed: BTreeSet<String>,
    retire: bool,
}

/// Validate the command arguments before performing any requests.
fn parse(args: &[String]) -> Result<Audit, String> {
    let [base, commit, options @ ..] = args else {
        return Err("usage: plangraph live-page connected URL COMMIT [--link URL] [--data-dir DIR] [--batches-off] [--observe NAME] [--retire-old]".into());
    };
    let base = address(base)?;
    if base.path() != "/next/"
        || commit.len() < 10
        || !commit.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(
            "use the /next/ URL and a Git commit of at least ten hexadecimal characters".into(),
        );
    }
    let mut links = Vec::new();
    let mut data_dir = None;
    let mut batches_off = false;
    let mut observed = BTreeSet::new();
    let mut retire = false;
    let mut remaining = options.iter();
    while let Some(flag) = remaining.next() {
        match flag.as_str() {
            "--link" => links.push(address(
                remaining.next().ok_or("missing linking page URL")?,
            )?),
            "--data-dir" if data_dir.is_none() => {
                data_dir = Some(PathBuf::from(
                    remaining.next().ok_or("missing signed-in data directory")?,
                ));
            }
            "--batches-off" if !batches_off => batches_off = true,
            "--observe" => {
                let item = remaining.next().ok_or("missing observed connection name")?;
                if observation(item).is_none() || !observed.insert(item.clone()) {
                    return Err("invalid or duplicate operator observation".into());
                }
            }
            "--retire-old" if !retire => retire = true,
            _ => return Err("unknown or duplicate connected flag".into()),
        }
    }
    Ok(Audit {
        base,
        commit: commit[..10].to_ascii_lowercase(),
        links,
        data_dir,
        batches_off,
        observed,
        retire,
    })
}

/// Run the anonymous checks and return the CLI status.
pub(super) fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(parsed) => parsed,
        Err(reason) => {
            eprintln!("live-page connected: {reason}");
            return 2;
        }
    };
    match audit(parsed, |line| println!("{line}")) {
        Ok(ok) => i32::from(!ok),
        Err(reason) => {
            eprintln!("live-page connected: {reason}");
            1
        }
    }
}

/// Check each connection once. An edge refusal leaves the signed-in checks for the owner.
fn audit(
    Audit {
        base,
        commit,
        links,
        data_dir,
        batches_off,
        observed,
        retire,
    }: Audit,
    mut emit: impl FnMut(String),
) -> Result<bool, String> {
    let site = Site::new(base);
    let start = site.get("", true).and_then(|reply| {
        if reply.protected() {
            return Ok(None);
        }
        require(&reply, "text/html")?;
        if !String::from_utf8_lossy(&reply.bytes).contains("id=\"root\"") {
            return Err("the React start page has no root element".into());
        }
        Ok(Some(reply.bytes))
    });
    let assets = start
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|body| body.as_ref().map(|body| libraries(&site, body)).transpose());
    let mut fleet_read = None;
    let mut bad = false;
    let mut all_ok = true;
    for &(id, target) in CHECKS {
        let result = match id {
            "start" => start
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|body| match body {
                    Some(_) => Err("the React start page is accessible without a login".into()),
                    None => Ok(None),
                }),
            "libraries" | "container" => assets.clone().and_then(needs_private),
            "build" => start
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|body| {
                    body.as_ref()
                        .map(|body| build_revision(body, &commit))
                        .transpose()
                })
                .and_then(needs_private),
            "old-root" | "old-page" => site.old(target),
            "project-links" if links.is_empty() => {
                all_ok = false;
                emit(format!(
                    "{id}: not testable from here (no referring pages supplied)"
                ));
                continue;
            }
            "project-links" => site.links(&links),
            "fleet" => fleet_read
                .take()
                .unwrap_or_else(|| Err("agents.json: no readable inventory".into())),
            _ if matches!(target, "GET" | "POST") => {
                let route = api_route(id);
                let url = site
                    .base
                    .join(&format!("api/{route}"))
                    .expect("fixed API address");
                site.read(&url, target, false)
                    .and_then(|reply| refused(reply.status))
                    .map(|()| Some(format!("{target} /next/api/{route} returned 401")))
            }
            "batches" if batches_off => site.batches_absent(data_dir.as_deref()),
            _ if target.ends_with(".json") => site.data(target, data_dir.as_deref()).map(|data| {
                if id == "agents" {
                    fleet_read = Some(
                        data.as_ref()
                            .map(|(value, _)| agents::fleet(value))
                            .transpose(),
                    );
                }
                data.map(|(_, reason)| reason)
            }),
            _ => Ok(None),
        };
        match result {
            Ok(Some(reason)) => emit(format!("{id}: ok ({reason})")),
            Ok(None) if observed.contains(id) => {
                emit(format!("{id}: ok (operator observation supplied)"));
            }
            Ok(None) => {
                all_ok = false;
                emit(format!(
                    "{id}: not testable from here ({})",
                    observation(id).expect("manual check reason")
                ));
            }
            Err(reason) => {
                bad = true;
                all_ok = false;
                emit(format!("{id}: bad ({})", reason.replace(['\r', '\n'], " ")));
            }
        }
    }
    if retire {
        retirement(
            VIEWS
                .split_once("<!-- old-view-inventory -->")
                .map_or("", |(_, rows)| rows),
            all_ok,
        )?;
        emit("old-page retirement: ok".into());
    }
    Ok(!bad)
}

/// An anonymous content check can explain an exposure but cannot pass it.
fn needs_private(checked: Option<String>) -> Result<Option<String>, String> {
    match checked {
        Some(detail) => Err(format!("accessible without a login ({detail})")),
        None => Ok(None),
    }
}

/// The API's history route has a distinct checklist name from resource history.
fn api_route(id: &str) -> &str {
    if id == "answer-history" {
        "history"
    } else {
        id
    }
}

/// Check the full ten-character stamp produced by the publisher's Vite build.
fn build_revision(body: &[u8], sha: &str) -> Result<String, String> {
    let wanted = format!(r#"<meta name="plangraph-build" content="{sha}">"#);
    String::from_utf8_lossy(body)
        .contains(&wanted)
        .then(|| format!("commit {sha}"))
        .ok_or_else(|| format!("build stamp absent or differs from {sha}"))
}

/// The signed-in evidence required after the edge denies the anonymous read.
fn observation(id: &str) -> Option<&'static str> {
    Some(match id {
        "start" | "libraries" | "build" | "container" => "requires a signed-in release inspection",
        "plan" | "groups" | "agents" | "pulls" | "settings" | "telemetry" | "history"
        | "batches" | "knowledge" => "requires a signed-in data inspection",
        "old-root" | "old-page" => "requires a signed-in bookmark check",
        "project-links" => "requires signing in to inspect a referring page",
        "fleet" => "requires a signed-in agents snapshot and a local spawner inventory",
        "session-end" => "requires a signed-in owner session",
        "alarm" => "requires publisher alarm records",
        "live-updates" => "requires an owner session and an event source",
        "phone" => "requires the signed-in page at phone and desktop widths",
        _ => return None,
    })
}
