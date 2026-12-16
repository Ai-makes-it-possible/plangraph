//! Read-only validation of a JSON definition batch by Keeper.

use crate::ci_watch::keeper;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

const USAGE: &str =
    "usage: plangraph keeper define --check --file FILE [--tier standard|high|none] [--json]";

struct Preview<'a> {
    path: &'a Path,
    tier: Option<&'a str>,
    url: Option<&'a str>,
    json: bool,
}

impl<'a> Preview<'a> {
    /// Parse the same preview options for the native command and the pg bridge.
    fn parse(args: &'a [String]) -> Result<Self, String> {
        let mut path = None;
        let mut tier = None;
        let mut url = None;
        let mut json = false;
        let mut check = false;
        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            let (flag, inline) = arg
                .split_once('=')
                .map_or((arg, None), |(flag, value)| (flag, Some(value)));
            let mut value = || inline.or_else(|| args.next()).ok_or(USAGE);
            match flag {
                "--file" if path.is_none() => path = Some(Path::new(value()?)),
                "--tier" if tier.is_none() => {
                    let value = value()?;
                    if !matches!(value, "standard" | "high" | "none") {
                        return Err(USAGE.into());
                    }
                    tier = Some(value);
                }
                "--url" if url.is_none() => url = Some(value()?),
                "--json" if !json && inline.is_none() => json = true,
                "--check" if !check && inline.is_none() => check = true,
                "--edit" => {
                    return Err(
                        "--check validates creates and cannot be combined with --edit".into(),
                    )
                }
                _ => return Err(USAGE.into()),
            }
        }
        let path = path.filter(|_| check).ok_or(USAGE)?;
        Ok(Self {
            path,
            tier,
            url,
            json,
        })
    }

    /// Read the definition envelope and send the normalized create batch to Keeper.
    fn validate(&self, env: &BTreeMap<String, String>) -> Result<Vec<String>, String> {
        let input = if self.path == Path::new("-") {
            std::io::read_to_string(std::io::stdin())
        } else {
            std::fs::read_to_string(self.path)
        }
        .map_err(|error| format!("read definitions: {error}"))?;
        let mut payload: Value =
            serde_json::from_str(&input).map_err(|error| format!("parse definitions: {error}"))?;
        let parent = payload
            .get("parent")
            .filter(|value| !value.is_null())
            .cloned();
        if let Some(envelope) = payload.as_object_mut() {
            payload = envelope.remove("items").unwrap_or(Value::Null);
        }
        let items = payload
            .as_array_mut()
            .ok_or("definitions must be an array or an object containing an items array")?;
        let slices = self
            .path
            .file_name()
            .is_some_and(|name| name == "slices.json");
        for (index, item) in items.iter_mut().enumerate() {
            normalize(item, parent.as_ref(), self.tier, slices)
                .map_err(|error| format!("item {}: {error}", index + 1))?;
        }
        let mut env = env.clone();
        if let Some(url) = self.url {
            env.insert("PG_URL".into(), url.into());
        }
        keeper::http(&env)?.check_items(items)
    }
}

/// Apply the same attachment and review-tier fields the create client submits.
fn normalize(
    item: &mut Value,
    parent: Option<&Value>,
    tier: Option<&str>,
    slices: bool,
) -> Result<(), &'static str> {
    let Some(fields) = item.as_object_mut() else {
        return Ok(());
    };
    if let Some(parent) = fields.remove("parent").filter(|value| !value.is_null()) {
        if fields.get("under").is_some_and(|under| under != &parent) {
            return Err("parent and under disagree");
        }
        fields.insert("under".into(), parent);
    } else if let Some(parent) = parent {
        fields.entry("under").or_insert_with(|| parent.clone());
    }
    if slices && fields.get("slice_parent").is_none_or(Value::is_null) {
        return Err("slices.json entries require slice_parent");
    }
    if let Some(tier) = tier {
        fields.insert("review_tier".into(), tier.into());
    }
    Ok(())
}

/// Validate a create batch and render the Keeper's checked keys or their count.
pub fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    let result = Preview::parse(args).and_then(|preview| {
        let keys = preview.validate(env)?;
        Ok((keys, preview.json))
    });
    match result {
        Ok((keys, true)) => {
            println!("{}", serde_json::json!({"checked": keys}));
            0
        }
        Ok((keys, false)) => {
            println!("checked {} item(s)", keys.len());
            0
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Null item parents are absent, leaving the item's own or envelope attachment in force.
    #[test]
    fn null_parent_preserves_item_and_envelope_attachment() {
        let envelope = json!("demo:envelope");
        for (mut item, want) in [
            (
                json!({"parent": null, "under": "demo:explicit"}),
                "demo:explicit",
            ),
            (json!({"parent": null}), "demo:envelope"),
        ] {
            normalize(&mut item, Some(&envelope), None, false).unwrap();
            assert_eq!(item["under"], want);
            assert!(item.get("parent").is_none());
        }
    }
}
