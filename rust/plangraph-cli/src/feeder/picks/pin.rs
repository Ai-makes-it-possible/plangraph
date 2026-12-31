//! What a pick pins about one item and about the repository it is written against.

use super::Prerequisites;
use chrono::DateTime;
use pg_worker_core::run::chain_record_pick::Item;
use serde_json::Value;
use std::path::Path;

/// Require the authoritative open item and matching ready revision.
pub(super) fn pin_item(
    snapshot: &Prerequisites<'_>,
    row: &Value,
    ready: &Value,
) -> Result<Item, &'static str> {
    if matches!(
        row["state"].as_str(),
        Some("claimed" | "running" | "in_review")
    ) || row["claimed_by"]
        .as_str()
        .is_some_and(|name| !name.is_empty())
    {
        return Err("item_claimed");
    }
    if row["operator"] == true
        || row["operator"] == 1
        || row["waits_on_operator"] == true
        || !snapshot.parked(row).is_empty()
    {
        return Err("waits_for_owner");
    }
    let revision = row["updated_at"]
        .as_str()
        .filter(|rev| DateTime::parse_from_rfc3339(rev).is_ok())
        .ok_or("item_changed")?;
    if !matches!(row["state"].as_str(), Some("open" | "ready"))
        || ready["updated_at"] != revision
        || ready["epoch"] != row["epoch"]
    {
        return Err("item_changed");
    }
    Ok(Item {
        key: row["key"].as_str().ok_or("item_changed")?.into(),
        epoch: row["epoch"].as_u64().ok_or("item_changed")?,
        revision: revision.into(),
    })
}

/// Resolve the explicit link through the Keeper's owner-wish register.
pub(super) fn wish(inventory: &Prerequisites<'_>, row: &Value) -> Option<String> {
    let key = row["wish"]
        .as_str()
        .or_else(|| row["serves"].as_str())
        .or_else(|| {
            ["note", "description"].into_iter().find_map(|field| {
                row[field].as_str()?.lines().find_map(|line| {
                    let (name, value) = line.trim_start_matches([' ', '-']).split_once(": ")?;
                    matches!(name.to_ascii_lowercase().as_str(), "wish" | "serves")
                        .then_some(value.trim().trim_matches(['"', '`']))
                })
            })
        })?;
    let key = if key.contains(':') {
        key.to_owned()
    } else {
        format!("{}:{key}", row["project"].as_str()?)
    };
    let refs = inventory.member("plangraph:OWNER-WISHES")?["depends_on"].as_array()?;
    (refs.iter().any(|entry| entry == &key) && inventory.member(&key).is_some()).then_some(key)
}

/// Refuse login data before accepting any effective fetch or push address.
pub(super) fn validate_origin(address: &str) -> Result<(), &'static str> {
    if address.chars().any(char::is_control) {
        return Err("pick_origin_address_invalid");
    }
    if Path::new(address).is_absolute()
        || matches!(
            address.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'/' | b'\\', ..]
        )
    {
        return Ok(());
    }
    if let Some((_, rest)) = address.split_once("://") {
        let url = url::Url::parse(address).map_err(|_| "pick_origin_address_invalid")?;
        if rest
            .split('/')
            .next()
            .is_some_and(|authority| authority.contains('@'))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("touches_secrets");
        }
    } else if address
        .split_once(':')
        .is_some_and(|(authority, _)| !authority.contains(['/', '\\']) && authority.contains('@'))
    {
        return Err("touches_secrets");
    }
    Ok(())
}
