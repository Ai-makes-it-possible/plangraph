//! Feeder lane names shared by launch cards and readers of work in progress.

use std::collections::BTreeSet;

const FEEDER: &str = "feeder-";

/// The legacy run name uses the lowercase unqualified item ID.
pub fn run_name(key: &str) -> String {
    format!("{FEEDER}{}", item_id(key).to_ascii_lowercase())
}

/// The first eight hex digits of a generated pick ID, after its `run-` prefix.
pub fn pick_suffix(id: &str) -> Option<&str> {
    id.strip_prefix("run-")?
        .get(..8)
        .filter(|suffix| short_hex(suffix))
}

/// The branch component of a local or origin-tracking lane.
pub fn lane_name(branch: &str) -> Option<&str> {
    let short = ["refs/heads/", "refs/remotes/origin/", "origin/"]
        .into_iter()
        .find_map(|prefix| branch.strip_prefix(prefix))
        .unwrap_or(branch);
    short.strip_prefix("lane/")
}

/// The item component of a feeder lane, including any pick suffix.
pub fn feeder_slug(branch: &str) -> Option<&str> {
    lane_name(branch)?
        .strip_prefix(FEEDER)
        .filter(|slug| !slug.is_empty() && !slug.contains('/'))
}

pub enum ItemMatch<'a> {
    Exact,
    Pick(&'a str),
}

/// An exact item match takes precedence over interpreting a suffix as a pick ID.
pub fn match_item<'a>(feeder_slug: &'a str, key: &str) -> Option<ItemMatch<'a>> {
    let id = item_id(key);
    if feeder_slug.eq_ignore_ascii_case(id) {
        return Some(ItemMatch::Exact);
    }
    let (stem, suffix) = feeder_slug.rsplit_once('-')?;
    (stem.eq_ignore_ascii_case(id) && short_hex(suffix)).then_some(ItemMatch::Pick(feeder_slug))
}

/// Compare the full project-qualified key when another item may own the legacy branch name.
pub fn matches_item(feeder_slug: &str, key: &str, known: &BTreeSet<String>) -> bool {
    match match_item(feeder_slug, key) {
        Some(ItemMatch::Exact) => true,
        Some(ItemMatch::Pick(full)) => {
            !known.contains(&qualified_key(key, full).to_ascii_lowercase())
        }
        None => false,
    }
}

/// Qualify a lane slug in the same project as the candidate item.
pub fn qualified_key(key: &str, slug: &str) -> String {
    key.rsplit_once(':').map_or_else(
        || slug.to_owned(),
        |(project, _)| format!("{project}:{slug}"),
    )
}

/// Discard the project namespace used by Keeper keys.
pub fn item_id(key: &str) -> &str {
    key.rsplit_once(':').map_or(key, |(_, id)| id)
}

/// Pick suffixes use exactly eight lowercase ASCII hexadecimal digits.
fn short_hex(suffix: &str) -> bool {
    suffix.len() == 8
        && suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
