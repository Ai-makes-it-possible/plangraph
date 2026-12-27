//! Project the publisher’s forge observations into the owner-only settings file.
use super::{Config, Files, Web};
use crate::fleet_msg::Failure;
use crate::owner_web::settings::publication;
use std::{collections::BTreeMap, path::Path};

const TOKEN_FILE: &str = "PLANGRAPH_SETTINGS_TOKEN_FILE";
const PROPOSALS_UNREADABLE: &str = "settings.json: settings proposals could not be read";

/// A disabled publisher reports why it skipped reconciliation and whether it was opted in.
pub(in crate::live_page) enum SettingsPublication {
    Disabled { reason: String, opted_in: bool },
    Active(Result<serde_json::Value, Failure>),
}

/// The existing publisher uses the same operation as `live-page publish-settings`.
pub(in crate::live_page) fn sync_settings(
    cfg: &Config,
    env: &BTreeMap<String, String>,
) -> SettingsPublication {
    let opted_in = env.get(publication::ENABLED).map(String::as_str) == Some("1");
    let token = if opted_in {
        settings_token(cfg, env)
    } else {
        Err("PLANGRAPH_WEB_SETTINGS_WRITE is not set to 1")
    };
    let token = match token {
        Ok(token) => token,
        Err(reason) => {
            return SettingsPublication::Disabled {
                reason: format!("Settings publication is switched off. {reason}."),
                opted_in,
            };
        }
    };
    SettingsPublication::Active(publication::run(
        &cfg.repo,
        env,
        &token,
        &cfg.state.with_file_name("settings-forge.json"),
    ))
}

/// Read the dedicated credential and reject reuse of the check-reading token.
fn settings_token(cfg: &Config, env: &BTreeMap<String, String>) -> Result<String, &'static str> {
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

/// Add forge statuses to the owner-only settings data and alarm on opted-in failures.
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
        SettingsPublication::Disabled { reason, opted_in } => {
            if opted_in {
                faults.push(format!("{PROPOSALS_UNREADABLE}: {reason}"));
            }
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
            faults.push(PROPOSALS_UNREADABLE.into());
            settings["changes_unreadable"] = true.into();
        }
    }
    *bytes = settings.to_string().into_bytes();
}
