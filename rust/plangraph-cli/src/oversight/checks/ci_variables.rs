use super::{Context, Observation, Severity, Signal};
use crate::ci_watch::github;
use crate::runner::queue::{
    expired_offer_age, publisher_configured, variable_list_args, variables, POOL_LABEL_SETTING,
    POOL_VARIABLE,
};
use serde_json::json;
use std::collections::BTreeMap;

pub(super) const ID: &str = "ci.variables";
const VARIABLES: [&str; 3] = ["LAND_CREATOR_ID", "CI_SELF_HOSTED", "CI_SELF_HOSTED_WIN"];

/// Check repository variable presence and the age of the enabled merge-queue runner offer.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let origin = ctx.probe.run("git", &["remote", "get-url", "origin"])?;
    if origin.code != Some(0) {
        return Err("cannot resolve Git origin".into());
    }
    let repo = github::repository(&origin.stdout)?;
    let listing = ctx
        .probe
        .run("gh", &variable_list_args(&repo))
        .map_err(|error| format!("cannot list GitHub repository variable names: {error}"))?;
    if listing.code != Some(0) {
        return Err("cannot list GitHub repository variable names".into());
    }
    let values = variables(listing.stdout.as_bytes())?;
    let mut observation = observe(&values);
    observation.signals.extend(pool_signal(ctx, &values));
    Ok(observation)
}

/// Record presence for the three expected names.
fn observe(values: &BTreeMap<String, String>) -> Observation {
    let mut signals = Vec::new();
    let mut presence = serde_json::Map::new();
    for name in VARIABLES {
        let present = values.contains_key(name);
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
    Observation {
        signals,
        data: serde_json::Value::Object(presence),
        complete: true,
        blind: None,
    }
}

/// Use one subject for an expired or missing offer so it clears when the offer recovers.
fn pool_signal(ctx: &Context<'_>, values: &BTreeMap<String, String>) -> Option<Signal> {
    let get = |name: &str| {
        values
            .get(name)
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
    };
    if get("CI_SELF_HOSTED") != Some("1") {
        return None;
    }
    let (age, summary) = match get(POOL_VARIABLE) {
        Some(raw) => {
            let age = expired_offer_age(raw, ctx.now)?;
            (
                Some(age),
                format!("{POOL_VARIABLE} expired (offer is {age}s old)"),
            )
        }
        None if get(POOL_LABEL_SETTING).is_some() || local_publisher(ctx) => (
            None,
            format!("{POOL_VARIABLE} is missing (offer age unknown)"),
        ),
        None => return None,
    };
    let mut signal = Signal::new(POOL_VARIABLE, Severity::Warn, &summary);
    signal.evidence = json!({"variable": POOL_VARIABLE, "age_seconds": age});
    Some(signal)
}

/// The keeper's oversight unit reads the opt-in settings of the separate landing tick.
fn local_publisher(ctx: &Context<'_>) -> bool {
    let file = ctx.home.join(".config/plangraph/land-queue.env");
    let settings = ctx
        .probe
        .read_file(&file)
        .ok()
        .flatten()
        .and_then(|bytes| crate::env::parse(std::str::from_utf8(&bytes).ok()?).ok())
        .unwrap_or_default();
    publisher_configured(|key| {
        settings
            .get(key)
            .or_else(|| ctx.env.get(key))
            .map(String::as_str)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oversight::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
    };
    use serde_json::Value;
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
                        "gh variable list --repo demo/project --json name,value".into(),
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
        let observed =
            observe(&variables(br#"[{"name":"CI_SELF_HOSTED","value":"ignored"}]"#).unwrap());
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

        let observed = observe(&variables(
            br#"[{"name":"LAND_CREATOR_ID"},{"name":"CI_SELF_HOSTED"},{"name":"CI_SELF_HOSTED_WIN"}]"#,
        ).unwrap());
        assert!(observed.complete);
        assert!(observed.signals.is_empty());
    }

    #[test]
    fn ci_variables_distinguish_an_empty_listing_from_an_unreadable_listing() {
        assert_eq!(
            observe(&variables(b"[]").unwrap()).signals.len(),
            VARIABLES.len()
        );
        assert!(variables(br#"{"message":"unavailable"}"#).is_err());
        assert!(variables(br#"[{"value":"ignored"}]"#).is_err());
    }

    /// The oversight check reports one old or missing offer only where applicable.
    #[test]
    fn pool_refresh_finds_expired_and_missing_offers_when_enabled() {
        let config = Config::parse(BUILTIN).unwrap();
        let pool =
            json!({"canary_version": 2, "repository_id": 1, "label": "plangraph-queue-fixture",
            "observed_at": 100, "expires_at": 1000, "runners": []})
            .to_string();
        for (enabled, offer, now, publisher, expected) in [
            ("1", Some(&pool), 1000, false, Some(json!(900))),
            ("1", Some(&pool), 999, true, None),
            ("0", Some(&pool), 1000, true, None),
            ("1", None, 1000, true, Some(Value::Null)),
            ("0", None, 1000, true, None),
            ("1", None, 1000, false, None),
        ] {
            let mut variables = vec![
                json!({"name": "CI_SELF_HOSTED", "value": enabled}),
                json!({"name": "CI_SELF_HOSTED_WIN", "value": "0"}),
                json!({"name": "LAND_CREATOR_ID", "value": "1"}),
            ];
            if let Some(offer) = offer {
                variables.push(json!({"name": "CI_QUEUE_LINUX_POOL", "value": offer}));
            }
            let listing = serde_json::to_string(&variables).unwrap();
            let mut probe = FakeProbe {
                commands: [
                    (
                        "git remote get-url origin".into(),
                        (0, "demo/project.git\n".into()),
                    ),
                    (
                        "gh variable list --repo demo/project --json name,value".into(),
                        (0, listing),
                    ),
                ]
                .into(),
                ..Default::default()
            };
            let home = Path::new("/fixture");
            if publisher {
                probe.file(
                    home.join(".config/plangraph/land-queue.env"),
                    1,
                    0,
                    concat!(
                        "CI_QUEUE_POOL_LABEL=plangraph-queue-fixture\n",
                        "CI_QUEUE_CANARY_LABELS='{\"one\":\"plangraph-linux-dell\"}'\n",
                        "CI_QUEUE_CANARY_RUNS=[]\n",
                    ),
                );
            }
            let ctx = Context {
                check: config.check.iter().find(|check| check.id == ID).unwrap(),
                config: &config,
                probe: &probe,
                env: &Default::default(),
                home,
                host: "fixture",
                roles: &Default::default(),
                prior: Value::Null,
                now,
                heartbeat_age: None,
            };
            let observed = super::super::evaluate(&ctx).unwrap();
            assert_eq!(observed.signals.len(), usize::from(expected.is_some()));
            if let Some(age) = expected {
                let signal = &observed.signals[0];
                assert_eq!(signal.subject, "CI_QUEUE_LINUX_POOL");
                assert_eq!(signal.evidence["age_seconds"], age);
            }
        }
    }
}
