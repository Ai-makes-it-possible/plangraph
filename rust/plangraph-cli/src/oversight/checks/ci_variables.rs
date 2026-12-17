use super::{Context, Observation, Severity, Signal};
use crate::ci_watch::github;
use serde::Deserialize;
use serde_json::json;

pub(super) const ID: &str = "ci.variables";
const VARIABLES: [&str; 3] = ["LAND_CREATOR_ID", "CI_SELF_HOSTED", "CI_SELF_HOSTED_WIN"];

#[derive(Deserialize)]
struct Variable {
    name: String,
}

/// List the repository's Actions variable names and report any expected names that are absent.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let origin = ctx.probe.run("git", &["remote", "get-url", "origin"])?;
    if origin.code != Some(0) {
        return Err("cannot resolve Git origin".into());
    }
    let repo = github::repository(&origin.stdout)?;
    let listing = ctx
        .probe
        .run(
            "gh",
            &["variable", "list", "--repo", &repo, "--json", "name"],
        )
        .map_err(|error| format!("cannot list GitHub repository variable names: {error}"))?;
    if listing.code != Some(0) {
        return Err("cannot list GitHub repository variable names".into());
    }
    observe(listing.stdout.as_bytes())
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
    use crate::oversight::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
    };
    use std::path::Path;

    /// Both the origin and its variable names come from the injected read-only probe.
    #[test]
    fn ci_variables_use_the_probe_and_report_an_unsuccessful_listing_as_unreadable() {
        let config = Config::parse(BUILTIN).unwrap();
        for code in [0, 1] {
            let probe = FakeProbe {
                commands: [
                    (
                        "git remote get-url origin".into(),
                        (0, "demo/project.git\n".into()),
                    ),
                    (
                        "gh variable list --repo demo/project --json name".into(),
                        (code, r#"[{"name":"CI_SELF_HOSTED"}]"#.into()),
                    ),
                ]
                .into(),
                ..Default::default()
            };
            let ctx = Context {
                check: config.check.iter().find(|check| check.id == ID).unwrap(),
                config: &config,
                probe: &probe,
                env: &Default::default(),
                home: Path::new("."),
                host: "fixture",
                roles: &Default::default(),
                prior: serde_json::Value::Null,
                now: 0,
                heartbeat_age: None,
            };
            let result = super::super::evaluate(&ctx);
            if code == 0 {
                let observed = result.unwrap();
                assert_eq!(observed.data["CI_SELF_HOSTED"], true);
                assert_eq!(observed.signals.len(), 2);
            } else {
                assert!(result
                    .err()
                    .unwrap()
                    .contains("cannot list GitHub repository variable names"));
            }
        }
    }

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
