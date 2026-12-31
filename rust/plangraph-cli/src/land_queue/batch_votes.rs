//! One independent batch approval for a head that the ordinary review records do not cover. The
//! vote is the compact chain record of the batch writer; the review it names is read back from
//! the run folder that holds it and has to match the vote byte for byte.
use super::{votes, Ctx};
use pg_worker_core::{
    review_split::{digest, parse_test_gaming_text, TestGaming},
    run::{
        chain_record::{self, Receipt, Vote},
        record::valid_run_id,
    },
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// The largest review artifact that is read back.
const ARTIFACT_LIMIT: u64 = 4 << 20;

struct Found {
    root: PathBuf,
    run: String,
    vote: Receipt<Vote>,
}

/// Accepted compact votes per head, and the heads a mirrored review rates HIGH.
#[derive(Default)]
pub(super) struct Index {
    found: BTreeMap<String, Vec<Found>>,
    vetoed: BTreeSet<String>,
}

/// The run folder of the mirror of other computers, when the Keeper configuration names one.
/// A configuration that cannot be read, or a mirror that cannot be resolved, is an error.
pub(super) fn mirror_root(
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Result<Option<PathBuf>, String> {
    let path = env.get("PG_CONFIG").map_or_else(
        || home.join(".local/share/plangraph/keeper.json"),
        PathBuf::from,
    );
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("keeper configuration: {}", error.kind())),
    };
    let config: Value =
        serde_json::from_slice(&bytes).map_err(|_| "keeper configuration: invalid JSON")?;
    let Some(root) = config["spawner_records_dir"]
        .as_str()
        .filter(|root| !root.is_empty())
    else {
        return Ok(None);
    };
    let root = root
        .strip_prefix("~/")
        .map_or_else(|| PathBuf::from(root), |rel| home.join(rel));
    fs::canonicalize(&root)
        .map(Some)
        .map_err(|error| format!("run mirror: {}", error.kind()))
}

/// Every run folder root: this computer, then one per computer of the mirror.
fn roots(ctx: &Ctx<'_>) -> Result<Vec<(PathBuf, bool)>, String> {
    let mut roots = vec![(ctx.home.join(".local/state/plangraph/runs"), false)];
    if let Some(mirror) = ctx.mirror.clone()? {
        let hosts =
            fs::read_dir(&mirror).map_err(|error| format!("run mirror: {}", error.kind()))?;
        for host in hosts {
            let host = host.map_err(|error| format!("run mirror: {}", error.kind()))?;
            let kind = host
                .file_type()
                .map_err(|error| format!("run mirror: {}", error.kind()))?;
            if kind.is_dir() {
                roots.push((host.path(), true));
            }
        }
    }
    Ok(roots)
}

/// Read the accepted votes of every root once per tick. An unreadable root is an unread source.
pub(super) fn read(ctx: &Ctx<'_>) -> Result<Index, String> {
    read_roots(roots(ctx)?)
}

pub(super) fn read_roots(roots: Vec<(PathBuf, bool)>) -> Result<Index, String> {
    let mut index = Index::default();
    for (root, mirrored) in roots {
        if mirrored {
            index.vetoed.extend(votes::read_runs(&root)?.high_heads());
        }
        let runs = match fs::read_dir(&root) {
            Ok(runs) => runs,
            // The run-records source of this computer names its own absence.
            Err(error) if !mirrored && error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("run records: {}", error.kind())),
        };
        for run in runs {
            let run = run.map_err(|error| format!("run records: {}", error.kind()))?;
            let Some(id) = run.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !valid_run_id(&id) {
                continue;
            }
            // A chain file that does not validate is no vote.
            let Ok(Some(vote)) = chain_record::read_in::<Vote>(&root, &id) else {
                continue;
            };
            if vote.common.state == "accepted" && vote.detail.summary.is_some() {
                index
                    .found
                    .entry(vote.detail.head.clone())
                    .or_default()
                    .push(Found {
                        root: root.clone(),
                        run: id,
                        vote,
                    });
            }
        }
    }
    Ok(index)
}

impl Index {
    /// Some review of the head in the mirror rates it HIGH.
    pub(super) fn vetoed(&self, head: &str) -> bool {
        self.vetoed.contains(head)
    }

    /// Whether an accepted vote of a family outside `writers` covers `head` as a whole: the
    /// range from `merge_base`, every seat accepting, none with a HIGH or with test gaming.
    pub(super) fn approved(
        &self,
        slug: &str,
        head: &str,
        merge_base: &str,
        writers: &BTreeSet<String>,
    ) -> bool {
        self.found.get(head).is_some_and(|found| {
            found
                .iter()
                .any(|found| covers(found, slug, head, merge_base, writers))
        })
    }
}

fn covers(
    found: &Found,
    slug: &str,
    head: &str,
    merge_base: &str,
    writers: &BTreeSet<String>,
) -> bool {
    let (common, detail) = (&found.vote.common, &found.vote.detail);
    let Some(summary) = detail.summary.as_ref() else {
        return false;
    };
    let basis = &detail.basis;
    if !common.repository.eq_ignore_ascii_case(slug)
        || detail.head != head
        || basis["head"] != head
        || basis["base"] != merge_base
        // A review of only the changes since an earlier round is no vote for the whole head.
        || basis["diff_base"] != basis["base"]
        || summary
            .reader_families
            .values()
            .any(|family| family.high > 0)
        || !summary.reader_families.iter().any(|(name, family)| {
            name != "unknown" && !writers.contains(name) && family.accepted > 0
        })
    {
        return false;
    }
    let Some(review) = summary
        .review_run_id
        .as_deref()
        .filter(|id| valid_run_id(id))
    else {
        return false;
    };
    let artifact = found
        .root
        .join(&found.run)
        .join("reviews")
        .join(format!("vote-{}.json", summary.review_sha256));
    let Some(bytes) = read_regular(&artifact) else {
        return false;
    };
    if digest(&bytes) != summary.review_sha256 {
        return false;
    }
    let Ok(result) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let seats = result["seats"]
        .as_array()
        .map_or(std::slice::from_ref(&result), Vec::as_slice);
    result["head"] == head
        && result["run_id"] == review
        && !seats.is_empty()
        && seats.iter().all(|seat| {
            seat["head"].as_str().is_none_or(|seat| seat == head)
                && seat["verdict"] == "ACCEPT"
                && seat["text"].as_str().is_some_and(|text| {
                    !votes::names_high(text) && parse_test_gaming_text(text) == TestGaming::No
                })
        })
}

/// The bytes of a regular file below the limit, never through a link.
fn read_regular(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(ARTIFACT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= ARTIFACT_LIMIT).then_some(bytes)
}
