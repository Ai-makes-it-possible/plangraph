//! Select review seats from admitted legs and account for coverage by family.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Select two independent canonical families in the admitted route order.
pub fn required_seats(
    families: &[String],
    writers: &[String],
    canonical: &HashMap<String, String>,
) -> Result<Vec<usize>, String> {
    if families
        .iter()
        .chain(writers)
        .any(|name| !canonical.contains_key(name))
    {
        return Err("refused: incomplete keeper family table".into());
    }
    let mut seen: HashSet<&str> = writers
        .iter()
        .map(|name| canonical[name].as_str())
        .collect();
    let picked: Vec<_> = families
        .iter()
        .enumerate()
        .filter_map(|(index, name)| {
            let family = canonical[name].as_str();
            (!matches!(family, "" | "unknown") && seen.insert(family)).then_some(index)
        })
        .take(2)
        .collect();
    Ok(if picked.len() == 2 {
        picked
    } else {
        Vec::new()
    })
}

#[derive(Deserialize)]
pub struct CoverageRequest {
    pub writers: Vec<String>,
    pub seats: Vec<String>,
    pub need: usize,
    pub sensitive: bool,
}

/// Return the writer families that lack enough independent seat families.
pub fn uncovered(
    writers: &[String],
    seats: &[String],
    need: usize,
    sensitive: bool,
) -> Vec<String> {
    let names = |values: &[String]| {
        values
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
    };
    let seats = names(seats);
    names(writers)
        .into_iter()
        .filter(|writer| {
            let others = seats.iter().filter(|seat| *seat != writer);
            others.clone().count() < need
                || (sensitive && !others.clone().any(|seat| seat != "anthropic"))
        })
        .collect()
}

#[derive(Deserialize)]
pub struct WeakPair {
    pub legs: Vec<String>,
    pub weak_slots: Vec<Vec<String>>,
}

/// Return the preferred seat for each slot, or an empty list for an unfilled slot.
pub fn weak_pair(legs: &[String], slots: &[Vec<String>]) -> Vec<usize> {
    let by_id = leg_index(legs.iter().map(String::as_str));
    slots
        .iter()
        .map(|slot| pick_slot(slot, &by_id))
        .collect::<Option<_>>()
        .unwrap_or_default()
}

#[derive(Deserialize)]
pub struct NativePolicy {
    smart_first: bool,
    preferred_anthropic_writer: String,
    claude_priority: Vec<String>,
    smart_order: Vec<String>,
    weak_slots: Vec<Vec<String>>,
}

#[derive(Deserialize)]
pub struct ReviewRequest {
    /// Leg ID and family in existing route order.
    legs: Vec<(String, String)>,
    writers: Vec<String>,
    high: bool,
    native: Option<NativePolicy>,
    canonical: HashMap<String, String>,
}

#[derive(Serialize)]
pub struct Selection {
    order: Vec<usize>,
    seats: Vec<usize>,
    coverage: Vec<Coverage>,
    open_parts: Vec<String>,
    policy: Option<&'static str>,
}

#[derive(Serialize)]
struct Coverage {
    leg: String,
    covers: Vec<String>,
}

/// Resolve each ID to the last row, as the route's seat lookup does.
fn leg_index<'a>(ids: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, usize> {
    ids.enumerate().map(|(index, id)| (id, index)).collect()
}

/// Pick the first admitted ID in the slot's preference order.
fn pick_slot(slot: &[String], by_id: &BTreeMap<&str, usize>) -> Option<usize> {
    slot.iter().find_map(|id| by_id.get(id.as_str()).copied())
}

/// Preserve order while removing repeated positions.
fn unique(positions: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    positions.filter(|index| seen.insert(*index)).collect()
}

impl ReviewRequest {
    /// Select seats and preserve the route order except where native smart-review policy promotes seats.
    pub fn select(&self) -> Result<Selection, String> {
        let family = |name: &str| {
            self.canonical
                .get(name)
                .cloned()
                .ok_or_else(|| "incomplete keeper family table".to_owned())
        };
        let families = self
            .legs
            .iter()
            .map(|(_, name)| family(name))
            .collect::<Result<Vec<_>, _>>()?;
        let writers = self
            .writers
            .iter()
            .filter(|name| !name.is_empty())
            .map(|name| family(name))
            .collect::<Result<BTreeSet<_>, _>>()?
            .into_iter()
            .collect::<Vec<_>>();
        if let Some(selection) = self
            .native
            .as_ref()
            .filter(|native| native.smart_first)
            .and_then(|native| self.smart(native))
        {
            return Ok(selection);
        }
        let need = if self.high { 2 } else { 1 };
        let mut seats = Vec::new();
        let mut selected_families = Vec::new();
        let mut open_parts = uncovered(&writers, &selected_families, need, self.high);
        for (index, name) in families.iter().enumerate() {
            if selected_families.contains(name)
                || (!writers.is_empty() && writers.iter().all(|part| part == name))
            {
                continue;
            }
            if seats.len() >= 2 && !open_parts.iter().any(|part| part != name) {
                continue;
            }
            seats.push(index);
            selected_families.push(name.clone());
            open_parts = uncovered(&writers, &selected_families, need, self.high);
            if seats.len() >= 2 && open_parts.is_empty() {
                break;
            }
        }
        let mut coverage = self.coverage(&seats, &writers, Some(&families));
        if let Some(native) = &self.native {
            let ids = self
                .legs
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            let required = weak_pair(&ids, &native.weak_slots);
            let added = (0..ids.len())
                .filter(|&index| {
                    required.iter().any(|&seat| ids[seat] == ids[index])
                        && !seats.contains(&index)
                        && !selected_families.contains(&families[index])
                })
                .collect::<Vec<_>>();
            coverage.extend(self.coverage(&added, &self.writer_labels(), Some(&families)));
            seats.extend(added);
        }
        Ok(Selection {
            order: (0..self.legs.len()).collect(),
            seats,
            coverage,
            open_parts,
            policy: None,
        })
    }

    /// Select the configured smart primary, or keep the complete weak pair when the primary is unavailable.
    fn smart(&self, native: &NativePolicy) -> Option<Selection> {
        let by_id = leg_index(self.legs.iter().map(|(id, _)| id.as_str()));
        let primary = if self.writers.iter().any(|writer| writer == "anthropic") {
            by_id
                .get(native.preferred_anthropic_writer.as_str())
                .copied()
        } else {
            pick_slot(&native.claude_priority, &by_id)
        };
        let smart = unique(
            primary.into_iter().chain(
                native
                    .smart_order
                    .iter()
                    .filter_map(|id| by_id.get(id.as_str()).copied()),
            ),
        );
        let pair: Option<Vec<_>> = native
            .weak_slots
            .iter()
            .map(|slot| pick_slot(slot, &by_id))
            .collect();
        let pair = pair.unwrap_or_default();
        let seats = if primary.is_some() || pair.is_empty() {
            let first = *smart.first()?;
            let muse = native
                .weak_slots
                .first()
                .and_then(|slot| pick_slot(slot, &by_id));
            std::iter::once(first).chain(muse).collect()
        } else {
            pair.clone()
        };
        let policy = if seats == pair {
            "smart_review_weak_pair"
        } else if seats.len() == 1 {
            "smart_review_seat"
        } else {
            "smart_review_muse_seat"
        };
        let order = unique(
            seats
                .iter()
                .copied()
                .chain(smart)
                .chain(self.legs.iter().map(|(id, _)| by_id[id.as_str()])),
        );
        let coverage = self.coverage(&seats, &self.writer_labels(), None);
        Some(Selection {
            order,
            seats,
            coverage,
            open_parts: vec![],
            policy: Some(policy),
        })
    }

    /// Retain the writer labels on the smart policy's coverage evidence.
    fn writer_labels(&self) -> Vec<String> {
        self.writers
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Report which writer parts each chosen seat covers.
    fn coverage(
        &self,
        seats: &[usize],
        writers: &[String],
        families: Option<&[String]>,
    ) -> Vec<Coverage> {
        seats
            .iter()
            .map(|&index| Coverage {
                leg: self.legs[index].0.clone(),
                covers: writers
                    .iter()
                    .filter(|&writer| families.is_none_or(|names| writer != &names[index]))
                    .cloned()
                    .collect(),
            })
            .collect()
    }
}
