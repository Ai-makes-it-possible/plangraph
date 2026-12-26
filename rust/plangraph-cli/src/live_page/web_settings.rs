//! Project the publisher’s forge observations into the owner-only settings file.
use super::{Config, Files, Web};
use crate::fleet_msg::Failure;
use crate::owner_web::settings::publication;
use std::{collections::BTreeMap, path::Path};

const TOKEN_FILE: &str = "PLANGRAPH_SETTINGS_TOKEN_FILE";

/// A disabled publisher reports its reason without attempting reconciliation.
pub(in crate::live_page) enum SettingsPublication {
    Disabled(String),
    Active(Result<serde_json::Value, Failure>),
}

/// The existing publisher uses the same operation as `live-page publish-settings`.
pub(in crate::live_page) fn sync_settings(
    cfg: &Config,
    env: &BTreeMap<String, String>,
) -> SettingsPublication {
    let token = match settings_token(cfg, env) {
        Ok(token) => token,
        Err(reason) => {
            return SettingsPublication::Disabled(format!(
                "Settings publication is switched off. {reason}."
            ));
        }
    };
    SettingsPublication::Active(publication::run(
        &cfg.repo,
        env,
        &token,
        &cfg.state.with_file_name("settings-forge.json"),
    ))
}

/// Require opt-in and a dedicated credential before contacting Keeper or the forge.
fn settings_token(cfg: &Config, env: &BTreeMap<String, String>) -> Result<String, &'static str> {
    if env.get(publication::ENABLED).map(String::as_str) != Some("1") {
        return Err("PLANGRAPH_WEB_SETTINGS_WRITE is not set to 1");
    }
    let path = env
        .get(TOKEN_FILE)
        .filter(|path| !path.is_empty())
        .ok_or("PLANGRAPH_SETTINGS_TOKEN_FILE is not set")?;
    let token = super::super::read_token(Path::new(path))
        .ok_or("PLANGRAPH_SETTINGS_TOKEN_FILE has no readable token")?;
    if super::super::read_token(&cfg.token_file).as_ref() == Some(&token) {
        return Err("the settings token matches the check-reading token");
    }
    Ok(token)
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
        SettingsPublication::Disabled(reason) => {
            if let Some(warnings) = settings["faults"].as_array_mut() {
                warnings.push(reason.into());
            }
        }
        SettingsPublication::Active(Ok(mut statuses)) => {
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
        SettingsPublication::Active(Err(_)) => {
            faults.push("settings.json: settings proposals could not be read".into());
            settings["changes_unreadable"] = true.into();
        }
    }
    *bytes = settings.to_string().into_bytes();
}
