//! Inventory a pinned revision and read only its canonical regular spec blobs.

use super::{full_sha, key_parts, packet, prerequisites::Prerequisites, safe_stem};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Instant,
};

const PREFIX: &str = "docs/specs/";
const EXTENSIONS: [&str; 3] = ["md", "tree.tsv", "card.yaml"];

#[cfg(test)]
thread_local! {
    /// How long a test holds the open up, as a slow disk would.
    pub(crate) static OPEN_STALL: std::cell::Cell<std::time::Duration> = Default::default();
}

#[derive(Clone)]
pub(crate) enum Policy {
    Absent,
    Legacy,
    Verified(Prerequisites),
    Unverified,
    Unavailable,
}

impl Policy {
    /// Give each non-authoritative packet observation one notice.
    pub(crate) fn notice(&self) -> Option<&'static str> {
        match self {
            Self::Absent => Some("needs_spec"),
            Self::Legacy => Some("legacy_classification_needed"),
            Self::Unverified => Some("unverified_packet"),
            Self::Unavailable => Some("spec_preflight_unavailable"),
            Self::Verified(_) => None,
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Source {
    pub(crate) repo: PathBuf,
    pub(crate) reference: String,
}

impl Source {
    /// Resolve the configured local ref without fetching or consulting a checkout file.
    pub(crate) fn tip(&self) -> Result<String, String> {
        let repo = open(&self.repo)?;
        let mut reference = repo
            .find_reference(self.reference.as_str())
            .map_err(|_| "configured spec ref is unavailable")?;
        reference
            .peel_to_id()
            .map(|id| id.to_string())
            .map_err(|_| "configured spec ref is unavailable".into())
    }
}

pub(crate) struct Inventory {
    repo: gix::Repository,
    root: gix::ObjectId,
    paths: BTreeMap<String, [Option<String>; 3]>,
    deadline: Instant,
}

impl Inventory {
    /// Read a complete name and mode inventory at a full immutable revision.
    pub(crate) fn read(path: &Path, rev: &str, deadline: Instant) -> Result<Self, String> {
        if !full_sha(rev) {
            return Err("spec revision must be a full Git commit ID".into());
        }
        let repo = open(path)?;
        #[cfg(test)]
        std::thread::sleep(OPEN_STALL.get());
        // A slow open leaves no time for the commit and its tree.
        if Instant::now() >= deadline {
            return Err("spec tree inventory unavailable within read budget".into());
        }
        let id = object_id(rev)?;
        let (root, paths) = {
            let root = repo
                .find_commit(id)
                .map_err(|_| "pinned spec commit is unavailable")?
                .tree()
                .map_err(|_| "pinned spec tree is unavailable")?;
            let specs = child_tree(&root, "docs")?
                .map(|docs| child_tree(&docs, "specs"))
                .transpose()?
                .flatten();
            let mut paths = BTreeMap::<_, [Option<String>; 3]>::new();
            if let Some(specs) = specs {
                for entry in specs.iter() {
                    if Instant::now() >= deadline {
                        return Err("spec tree inventory unavailable within read budget".into());
                    }
                    let entry = entry.map_err(|_| "invalid spec tree entry")?;
                    let Ok(name) = std::str::from_utf8(entry.filename().as_ref()) else {
                        continue;
                    };
                    if let Some((slot, stem)) =
                        EXTENSIONS.iter().enumerate().find_map(|(slot, ext)| {
                            let stem = name.strip_suffix(ext)?.strip_suffix('.')?;
                            safe_stem(stem).then_some((slot, stem))
                        })
                    {
                        let blob = entry
                            .mode()
                            .is_blob()
                            .then(|| entry.object_id().to_string());
                        paths.entry(stem.to_owned()).or_default()[slot] =
                            Some(blob.unwrap_or_default());
                    }
                }
            }
            (root.id, paths)
        };
        Ok(Self {
            repo,
            root,
            paths,
            deadline,
        })
    }

    /// Read a candidate's Markdown and card using the shared tree inventory.
    pub(crate) fn spec_pair(&self, stem: &str) -> Result<(String, String), String> {
        let slots = self.paths.get(stem).ok_or("absent_packet")?;
        Ok((
            self.blob(slots[0].as_deref().unwrap_or_default())?,
            self.blob(slots[2].as_deref().unwrap_or_default())?,
        ))
    }

    /// Read a regular launch input from the same pinned tree.
    pub(crate) fn file(&self, path: &Path) -> Result<String, String> {
        if Instant::now() >= self.deadline {
            return Err("inventory_budget_exhausted".into());
        }
        let entry = self
            .repo
            .find_tree(self.root)
            .map_err(|_| "pinned spec tree is unavailable")?
            .lookup_entry_by_path(path)
            .map_err(|_| "pinned file is unavailable")?
            .filter(|entry| entry.mode().is_blob())
            .ok_or("pinned file is unavailable")?;
        self.blob(&entry.object_id().to_string())
    }

    /// Enumerate every triplet stem including partial packets.
    pub(super) fn stems(&self) -> impl Iterator<Item = &str> {
        self.paths.keys().map(String::as_str)
    }

    /// The card of a stem whose three canonical paths are regular files (`Ok(Ok)`), else the
    /// first path that is not (`Ok(Err)`); an unreadable card is the outer error.
    pub(crate) fn whole_set_card(&self, stem: &str) -> Result<Result<String, String>, String> {
        let slots = self.paths.get(stem).cloned().unwrap_or_default();
        // Named in the order of the packet: text, card, tree.
        let missing = [0, 2, 1]
            .into_iter()
            .find(|&slot| slots[slot].as_deref().is_none_or(str::is_empty));
        if let Some(slot) = missing {
            let extension = EXTENSIONS[slot];
            return Ok(Err(format!("{PREFIX}{stem}.{extension} is not on main")));
        }
        self.blob(slots[2].as_deref().unwrap_or_default()).map(Ok)
    }

    /// Validate one stem, optionally binding the owner to the caller's project.
    pub(super) fn packet(
        &self,
        stem: &str,
        project: Option<&str>,
    ) -> Result<(String, Option<Prerequisites>), String> {
        let objects = self.paths.get(stem).ok_or("absent_packet")?;
        if objects.iter().any(Option::is_none) {
            return Err("incomplete_packet".into());
        }
        let [spec, tree, card] = objects
            .each_ref()
            .map(|object| self.blob(object.as_deref().unwrap_or_default()));
        let (spec, tree, card) = (spec?, tree?, card?);
        let verified = packet::validate(stem, project, &spec, &tree, &card, false)
            .map_err(|_| "invalid_packet")?;
        Ok((verified.key, verified.prerequisites))
    }

    /// Identify the card owner and legacy format without granting proof for a broken triplet.
    pub(super) fn card_owner(&self, stem: &str) -> Option<(String, bool)> {
        use saphyr::{LoadableYamlNode, Yaml};
        let id = self.paths.get(stem)?[2].as_deref()?;
        let card = self.blob(id).ok()?;
        let yaml = Yaml::load_from_str(&card).ok()?;
        let [document] = yaml.as_slice() else {
            return None;
        };
        document.as_mapping_get("cards")?.as_mapping_get(stem)?;
        let project = document.as_mapping_get("project")?.as_str()?;
        let key = format!("{project}:{stem}");
        key_parts(&key).ok()?;
        Some((key, document.as_mapping_get("prerequisites").is_none()))
    }

    /// Reject non-regular entries and bound individual object reads.
    fn blob(&self, id: &str) -> Result<String, String> {
        if Instant::now() >= self.deadline {
            return Err("inventory_budget_exhausted".into());
        }
        let id = object_id(id)?;
        let header = self.repo.find_header(id).map_err(|_| "unavailable_blob")?;
        if header.size() > 1024 * 1024 {
            return Err("oversized_blob".into());
        }
        let blob = self.repo.find_blob(id).map_err(|_| "unavailable_blob")?;
        std::str::from_utf8(&blob.data)
            .map(str::to_owned)
            .map_err(|_| "invalid_blob".into())
    }
}

/// Treat a missing directory as absence but refuse a symlink or other non-tree entry.
fn child_tree<'repo>(
    tree: &gix::Tree<'repo>,
    name: &str,
) -> Result<Option<gix::Tree<'repo>>, String> {
    let entry = tree
        .lookup_entry_by_path(name)
        .map_err(|_| "cannot read spec directory")?;
    entry
        .map(|entry| {
            if !entry.mode().is_tree() {
                return Err("spec directory is not a regular tree".into());
            }
            entry
                .object()
                .map_err(|_| "cannot read spec directory")?
                .try_into_tree()
                .map_err(|_| "spec directory is not a regular tree".into())
        })
        .transpose()
}

/// Observe the packet for one key using its registered repository inventory.
pub(crate) fn observe(key: &str, inventory: &Inventory) -> Policy {
    let Ok((project, stem)) = key_parts(key) else {
        return Policy::Absent;
    };
    match inventory.packet(stem, Some(project)) {
        Ok((_, req)) => req.map_or(Policy::Legacy, Policy::Verified),
        Err(reason) if matches!(reason.as_str(), "absent_packet" | "incomplete_packet") => {
            Policy::Absent
        }
        Err(reason)
            if matches!(
                reason.as_str(),
                "inventory_budget_exhausted" | "unavailable_blob"
            ) =>
        {
            Policy::Unavailable
        }
        Err(_) => Policy::Unverified,
    }
}

/// Bind a spec-backed lane to its own packet, leaving unrelated design references alone.
pub(crate) fn bind(key: &str, design_ref: Option<&str>, policy: &Policy) -> Policy {
    if matches!(policy, Policy::Verified(_)) && link_mismatch(key, design_ref) {
        Policy::Unverified
    } else {
        policy.clone()
    }
}

/// Only an explicit link to another packet disagrees with the canonical item.
pub(super) fn link_mismatch(key: &str, design_ref: Option<&str>) -> bool {
    design_ref.is_some_and(|path| {
        path.starts_with(PREFIX)
            && key_parts(key).is_ok_and(|(_, stem)| path != format!("{PREFIX}{stem}.md"))
    })
}

/// Open only the registered repository and use its own object database.
fn open(path: &Path) -> Result<gix::Repository, String> {
    gix::open_opts(
        path,
        gix::open::Options::isolated().config_overrides(["core.useReplaceRefs=false"]),
    )
    .map_err(|_| "cannot open spec repository".into())
}

/// Reject abbreviated or malformed object IDs.
fn object_id(id: &str) -> Result<gix::ObjectId, String> {
    if !full_sha(id) {
        return Err("invalid_spec_object".into());
    }
    gix::ObjectId::from_hex(id.as_bytes()).map_err(|_| "invalid_spec_object".into())
}
