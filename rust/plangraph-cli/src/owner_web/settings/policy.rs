//! The source and allowed values of repository settings the owner can change.
use crate::feeder::Policy;
use crate::settings_page::list::{Edit, List};
use std::{collections::BTreeMap, sync::OnceLock};
use toml_edit::{ImDocument, Item};

pub(super) const FILE: &str = "deploy/feeder/policy.toml";
const CATALOGUE: &str = include_str!("../../../../../configuration/settings-page.toml");
const SOURCE: &str = include_str!("../../../../../deploy/feeder/policy.toml");

pub(super) struct Target<'a> {
    key: &'a str,
    edit: Edit,
}

/// The allowed settings compiled into this deployment. Wildcards cover existing source keys.
pub(super) fn editable() -> &'static BTreeMap<String, Edit> {
    static EDITABLE: OnceLock<BTreeMap<String, Edit>> = OnceLock::new();
    EDITABLE.get_or_init(|| {
        let Ok(list) = List::parse(CATALOGUE) else {
            return BTreeMap::new();
        };
        let Some(source) = list.source.iter().find(|source| source.file == FILE) else {
            return BTreeMap::new();
        };
        let Ok(document) = SOURCE.parse::<toml::Table>() else {
            return BTreeMap::new();
        };
        let mut allowed = BTreeMap::new();
        for (key, value) in document {
            let keys: Vec<Vec<String>> = match value.as_table() {
                Some(table) => table
                    .keys()
                    .map(|leaf| vec![key.clone(), leaf.clone()])
                    .collect(),
                None => vec![vec![key]],
            };
            for key in keys {
                if let Some(entry) = source
                    .entry(&key)
                    .filter(|entry| !entry.hidden && !entry.presence_only)
                {
                    if let Some(edit) = entry.edit {
                        allowed.insert(format!("{FILE}#{}", key.join(".")), edit);
                    }
                }
            }
        }
        allowed
    })
}

/// A request names an exact, currently editable setting.
pub(super) fn target(id: &str) -> Result<Target<'_>, String> {
    let edit = editable().get(id).ok_or("this setting is read-only")?;
    let (_, key) = id.split_once('#').ok_or("this setting is read-only")?;
    Ok(Target { key, edit: *edit })
}

impl Target<'_> {
    /// Validate against the editor bounds and the feeder's own policy admission check.
    pub(super) fn validate(&self, value: u64) -> Result<(), String> {
        let Edit { min, max } = self.edit;
        if !(min..=max).contains(&value) {
            return Err(format!("use an integer from {min} to {max}"));
        }
        let before = self
            .current(SOURCE)?
            .ok_or("the setting has no integer source line")?;
        self.change(SOURCE, before, value).map(|_| ())
    }

    /// Read the integer at the exact source key, distinguishing a missing line from invalid TOML.
    pub(super) fn current(&self, source: &str) -> Result<Option<u64>, String> {
        let document = ImDocument::parse(source).map_err(|_| "the feeder policy is unreadable")?;
        Ok(self
            .locate(document.as_item())
            .and_then(Item::as_integer)
            .and_then(|value| u64::try_from(value).ok()))
    }

    /// Change only the original value token and check the resulting policy before writing.
    pub(super) fn change(&self, source: &str, before: u64, value: u64) -> Result<String, String> {
        let document = ImDocument::parse(source).map_err(|_| "the feeder policy is unreadable")?;
        let item = self
            .locate(document.as_item())
            .ok_or("the setting has no source line")?;
        if item.as_integer().and_then(|old| u64::try_from(old).ok()) != Some(before) {
            return Err("the setting has changed since it was shown".into());
        }
        let span = item.span().ok_or("the setting has no source line")?;
        let mut changed = source.to_owned();
        changed.replace_range(span, &value.to_string());
        let policy = Policy::parse(&changed)?;
        if !policy.valid_limits() {
            return Err("the feeder refuses this policy".into());
        }
        Ok(changed)
    }

    /// Locate the original TOML token without changing any formatting.
    fn locate<'a>(&self, document: &'a Item) -> Option<&'a Item> {
        match self.key.strip_prefix("max_writers.") {
            Some(computer) => document.get("max_writers")?.get(computer),
            None => document.get(self.key),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service's validator rejects a read-only key and numbers outside the actual feeder bounds.
    #[test]
    fn the_settings_editor_takes_only_listed_feeder_limits() {
        let batch = target("deploy/feeder/policy.toml#batch_max_items").unwrap();
        assert_eq!(batch.edit.max as usize, crate::feeder::MAX_BATCH_ITEMS);
        assert!(batch.validate(3).is_ok());
        assert_eq!(
            batch.validate(0).unwrap_err(),
            "use an integer from 1 to 20"
        );
        assert_eq!(
            batch.validate(21).unwrap_err(),
            "use an integer from 1 to 20"
        );
        for key in [
            "deploy/feeder/policy.toml#live_host",
            "deploy/feeder/policy.toml#max_writers.unknown-computer",
        ] {
            assert_eq!(
                target(key).err().as_deref(),
                Some("this setting is read-only")
            );
        }

        let example_path = "deploy/systemd/owner-web.toml.example";
        let example = include_str!("../../../../../deploy/systemd/owner-web.toml.example")
            .parse::<toml::Table>()
            .unwrap();
        assert!(example.contains_key("owner_login"));
        for key in example.keys() {
            let setting = format!("{example_path}#{key}");
            assert_eq!(
                target(&setting).err().as_deref(),
                Some("this setting is read-only"),
                "{setting}"
            );
        }
    }

    /// A wildcard writer ID keeps its literal dots when locating its TOML token.
    #[test]
    fn a_quoted_computer_key_keeps_its_dots() {
        let target = Target {
            key: "max_writers.fixture.example",
            edit: Edit { min: 0, max: 20 },
        };
        let source = "[max_writers]\n\"fixture.example\" = 2 # keep\n";
        assert_eq!(target.current(source).unwrap(), Some(2));
        assert_eq!(
            target.change(source, 2, 3).unwrap(),
            source.replace("= 2", "= 3")
        );
    }
}
