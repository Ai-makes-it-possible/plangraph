//! Anonymous outside-in checks of the published interface.

mod agents;
mod http;
#[cfg(test)]
mod tests;

use http::{libraries, refused, require, Site};
use std::{collections::BTreeSet, time::Duration};
use url::Url;

#[cfg(test)]
const CONNECTED: &str = include_str!("../../../../docs/ui/CONNECTED.md");
const VIEWS: &str = include_str!("../../../../docs/ui/VIEWS.md");
const DAY: i64 = 86400;
const FLEET_AGE: i64 = 900;
const HOSTS: [&str; 3] = ["tower-1", "ws-build", "dell-build"];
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

/// Markdown inventory rows with a pipe immediately followed by an ASCII letter.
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

/// Parse the read-only command and emit one line per connection.
pub(super) fn run(args: &[String]) -> Result<bool, String> {
    let [base, commit, options @ ..] = args else {
        return Err("usage: plangraph live-page connected URL COMMIT [--link URL] [--observe NAME] [--retire-old]".into());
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
    let mut observed = BTreeSet::new();
    let mut retire = false;
    let mut remaining = options.iter();
    while let Some(flag) = remaining.next() {
        match flag.as_str() {
            "--link" => links.push(address(
                remaining.next().ok_or("missing linking page URL")?,
            )?),
            "--observe" => {
                let item = remaining.next().ok_or("missing observed connection name")?;
                if manual(item).is_none() || !observed.insert(item.as_str()) {
                    return Err("invalid or duplicate operator observation".into());
                }
            }
            "--retire-old" if !retire => retire = true,
            _ => return Err("unknown or duplicate connected flag".into()),
        }
    }
    let site = Site {
        base,
        agent: ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into(),
    };
    let start = site.get("", true).and_then(|reply| {
        require(&reply, "text/html")?;
        if !String::from_utf8_lossy(&reply.bytes).contains("id=\"root\"") {
            return Err("the React start page has no root element".into());
        }
        Ok(reply.bytes)
    });
    let assets = start
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|body| libraries(&site, body));
    let mut fleet_read = None;
    let mut bad = false;
    let mut all_ok = true;
    for &(id, target) in CHECKS {
        let result = match id {
            "start" => start
                .as_ref()
                .map(|_| "/next/ serves the React start page".into())
                .map_err(Clone::clone),
            "libraries" | "container" => assets.clone(),
            "build" => start
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|body| build_revision(body, &commit[..10])),
            "old-root" | "old-page" => site.old(target),
            "project-links" if links.is_empty() => {
                all_ok = false;
                println!("{id}: not testable from here (no referring pages supplied)");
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
                    .map(|()| format!("{target} /next/api/{route} returned 401"))
            }
            _ if target.ends_with(".json") => site.data(target).map(|(value, reason)| {
                if id == "agents" {
                    fleet_read = Some(agents::fleet(&value));
                }
                reason
            }),
            _ if observed.contains(id) => Ok("operator observation supplied".into()),
            _ => {
                all_ok = false;
                println!(
                    "{id}: not testable from here ({})",
                    manual(id).expect("manual check reason")
                );
                continue;
            }
        };
        match result {
            Ok(reason) => println!("{id}: ok ({reason})"),
            Err(reason) => {
                bad = true;
                all_ok = false;
                println!("{id}: bad ({})", reason.replace(['\r', '\n'], " "));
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
        println!("old-page retirement: ok");
    }
    Ok(!bad)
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

/// Reasons that require an operator observation rather than an anonymous HTTP probe.
fn manual(id: &str) -> Option<&'static str> {
    Some(match id {
        "session-end" => "requires a signed-in owner session",
        "alarm" => "requires publisher alarm records",
        "live-updates" => "requires an owner session and an event source",
        "phone" => "requires the signed-in page at phone and desktop widths",
        _ => return None,
    })
}
