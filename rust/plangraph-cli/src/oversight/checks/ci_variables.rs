use super::{Observation, Severity, Signal};
use crate::ci_watch::open_heads;
use pg_worker_core::host_command;
use serde::Deserialize;
use serde_json::json;
use std::{process::Command, time::Duration};

pub(super) const ID: &str = "ci.variables";
const VARIABLES: [&str; 3] = ["LAND_CREATOR_ID", "CI_SELF_HOSTED", "CI_SELF_HOSTED_WIN"];

#[derive(Deserialize)]
struct Variable {
    name: String,
}

/// List the repository's Actions variable names and report any expected names that are absent.
pub(super) fn evaluate() -> Result<Observation, String> {
    let repo = open_heads::github()?.repo;
    let mut command = Command::new("gh");
    command.args(["variable", "list", "--repo", &repo, "--json", "name"]);
    let bytes = host_command::output(&mut command, Duration::from_secs(15))
        .map_err(|error| format!("cannot list GitHub repository variable names: {error}"))?;
    observe(&bytes)
}

/// Record presence for the three expected names and reject an unreadable listing.
fn observe(bytes: &[u8]) -> Result<Observation, String> {
    let names: Vec<Variable> =
        serde_json::from_slice(bytes).map_err(|_| "invalid GitHub repository variable list")?;
    let mut signals = Vec::new();
    let mut presence = serde_json::Map::new();
    for name in VARIABLES {
        let present = names.iter().any(|variable| variable.name == name);
        presence.insert(name.into(), present.into());
        if !present {
            let mut signal = Signal::new(
                name,
                Severity::Warn,
                &format!("GitHub repository variable {name} is missing"),
            );
            signal.evidence = json!({"variable": name});
            signals.push(signal);
        }
    }
    Ok(Observation {
        signals,
        data: serde_json::Value::Object(presence),
        complete: true,
        blind: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_variables_report_each_missing_name_and_clear_when_all_are_present() {
        let observed = observe(br#"[{"name":"CI_SELF_HOSTED","value":"ignored"}]"#).unwrap();
        let missing: Vec<_> = observed
            .signals
            .iter()
            .map(|signal| signal.subject.as_str())
            .collect();
        assert_eq!(missing, ["LAND_CREATOR_ID", "CI_SELF_HOSTED_WIN"]);
        assert_eq!(
            observed.data,
            json!({
                "LAND_CREATOR_ID": false,
                "CI_SELF_HOSTED": true,
                "CI_SELF_HOSTED_WIN": false
            })
        );
        assert!(observed.complete);

        let observed = observe(
            br#"[{"name":"LAND_CREATOR_ID"},{"name":"CI_SELF_HOSTED"},{"name":"CI_SELF_HOSTED_WIN"}]"#,
        )
        .unwrap();
        assert!(observed.complete);
        assert!(observed.signals.is_empty());
    }

    #[test]
    fn ci_variables_distinguish_an_empty_listing_from_an_unreadable_listing() {
        assert_eq!(observe(b"[]").unwrap().signals.len(), VARIABLES.len());
        assert!(observe(br#"{"message":"unavailable"}"#).is_err());
        assert!(observe(br#"[{"value":"ignored"}]"#).is_err());
    }
}
