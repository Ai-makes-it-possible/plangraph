//! Present the feeder's project findings in the existing Now view.
mod sources;

use crate::feeder::no_progress::{record, Alarm};
use crate::feeder::Env;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write as _, path::Path};

const ROOT: &str = r#"<div id="root">"#;

/// Sample the existing page inputs and update the private no-progress record.
pub(crate) fn publish(state: &Path, env: &Env, files: &mut BTreeMap<String, Vec<u8>>) {
    let now = chrono::Utc::now().timestamp();
    let decode = |name| {
        files
            .get(name)
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
    };
    let plan = decode("plan.json");
    let groups = decode("groups.json");
    let agents = decode("agents.json");
    let sources::Projects {
        readings,
        visible,
        mut unread,
    } = sources::read(env, plan.as_ref(), groups.as_ref(), agents.as_ref(), now);
    let mut alarms = match record(state, now, &readings) {
        Ok(alarms) => alarms,
        Err(_) => {
            unread.insert("project standstill record".into());
            Vec::new()
        }
    };
    // Only projects already exposed by this release can appear on its page.
    alarms.retain(|alarm| visible.contains(&alarm.project));
    if let Some(index) = files.get_mut("index.html") {
        if let Some(revised) = embed(index, &alarms, unread.iter().map(String::as_str)) {
            *index = revised;
        }
    }
}

/// Render one accessible list and attach it to the shell's existing Now navigation state.
fn embed<'a>(
    index: &[u8],
    alarms: &[Alarm],
    unread: impl Iterator<Item = &'a str>,
) -> Option<Vec<u8>> {
    let mut entries = String::new();
    for alarm in alarms {
        let since = chrono::DateTime::from_timestamp(alarm.since, 0)?.to_rfc3339();
        let _ = write!(
            entries,
            "<li data-finding=\"no_progress\"><strong>{}</strong> — {}. Idle since <time datetime=\"{since}\">{since}</time>.</li>",
            escape(&alarm.project),
            alarm.cause.words()
        );
    }
    for source in unread {
        let _ = write!(entries, "<li>{} could not be read.</li>", escape(source));
    }
    if entries.is_empty() {
        return None;
    }
    let page = std::str::from_utf8(index).ok()?;
    let section = format!(
        r##"<style>
#project-progress {{ display: none; }}
body:has(a[href="#/now"][aria-current="page"]) {{ display: flex; flex-direction: column; height: 100dvh; }}
body:has(a[href="#/now"][aria-current="page"]) #root {{ flex: 1; min-height: 0; }}
body:has(a[href="#/now"][aria-current="page"]) #root > div {{ height: 100%; }}
body:has(a[href="#/now"][aria-current="page"]) #project-progress {{ display: block; padding: .5rem 1rem; border-bottom: 1px solid currentColor; max-height: 25dvh; overflow: auto; }}
</style><section id="project-progress" aria-label="Project progress"><ul>{entries}</ul></section>{ROOT}"##
    );
    page.contains(ROOT)
        .then(|| page.replacen(ROOT, &section, 1).into_bytes())
}

/// Escape every character that can alter the surrounding HTML.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests;
