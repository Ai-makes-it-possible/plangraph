//! Project the publisher’s forge observations into the owner-only settings file.
use super::{Config, Files, Web};
use std::collections::BTreeMap;

/// The existing publisher uses the same operation as `live-page publish-settings`.
pub(in crate::live_page) fn sync_settings(
    cfg: &Config,
    env: &BTreeMap<String, String>,
) -> Result<serde_json::Value, crate::fleet_msg::Failure> {
    if !settings_write_enabled(env) {
        return Err(crate::fleet_msg::Failure::Refused(
            "settings publication is disabled".into(),
        ));
    }
    let token = super::super::read_token(&cfg.token_file);
    crate::owner_web::settings::publication::run(
        &cfg.repo,
        env,
        token.as_deref(),
        &cfg.state.with_file_name("settings-forge.json"),
    )
}

/// The publisher needs an explicit opt-in before it uses its forge login to write.
pub(super) fn settings_write_enabled(env: &BTreeMap<String, String>) -> bool {
    env.get(crate::owner_web::settings::publication::ENABLED)
        .is_some_and(|value| value == "1")
}

/// Add forge statuses to the owner-only settings data, preserving its service report.
pub(super) fn publish_settings(
    cfg: &Config,
    web: &Web,
    files: &mut Files,
    faults: &mut Vec<String>,
) {
    let Some(bytes) = files.get_mut("settings.json") else {
        return;
    };
    let Ok(mut settings) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return;
    };
    match sync_settings(cfg, &web.env) {
        Ok(mut statuses) => {
            if let Some(statuses) = statuses.as_object_mut() {
                statuses.retain(|id, _| {
                    settings["settings"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .any(|row| row["id"] == *id && row["hidden"] == false)
                    })
                });
            }
            settings["changes"] = statuses;
        }
        Err(crate::fleet_msg::Failure::Refused(_) | crate::fleet_msg::Failure::Transport(_)) => {
            faults.push("settings.json: settings proposals could not be read".into());
            settings["changes_unreadable"] = true.into();
        }
    }
    *bytes = settings.to_string().into_bytes();
}
