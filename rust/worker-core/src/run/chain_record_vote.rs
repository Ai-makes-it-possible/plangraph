//! Binding and serving provenance of a batch review vote.
use super::*;

pub const VOTE_TOO_LARGE: &str = "review_vote_too_large";

pub(super) fn same_owner(host: &str, source: &str) -> bool {
    host == source
        || crate::hosts::HostRegistry::load(&crate::writer_hooks::host_registry()).is_ok_and(
            |registry| {
                registry
                    .resolve(host)
                    .zip(registry.resolve(source))
                    .is_some_and(|(host, source)| host.id == source.id)
            },
        )
}

impl Receipt<Vote> {
    /// Reserve provenance and the largest attempt and time before saving for replay.
    pub fn bound_vote(&mut self, owner: &str) -> io::Result<()> {
        let reserve = serde_json::to_vec(owner)?.len().max(65) + 64;
        let fits = |vote: &Self| -> io::Result<bool> {
            Ok((serde_json::to_vec(vote)?.len() + reserve) as u64 <= MAX_BYTES)
        };
        if !fits(self)? {
            for reason in self
                .common
                .reason
                .iter_mut()
                .chain(self.detail.waiting.iter_mut().map(|seat| &mut seat.reason))
            {
                reason.truncate(reason.floor_char_boundary(80));
            }
        }
        if !fits(self)? {
            // The refusal carries no partial seat roster.
            self.common.state = "refused".into();
            self.common.reason = Some(VOTE_TOO_LARGE.into());
            self.detail.seats.clear();
            self.detail.waiting.clear();
            self.detail.witnesses.clear();
        }
        validate(self, &self.common.writer_run_id)?;
        if !fits(self)? {
            return Err(io::Error::other(VOTE_TOO_LARGE));
        }
        Ok(())
    }
}

/// Serving evidence accepted by the checked review result loader.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Witness {
    Witnessed,
    CliReported,
}

impl Witness {
    pub fn from_source(kind: &Value) -> Option<Self> {
        match kind.as_str()? {
            "response-side-gateway-call-log" | "native_harness" => Some(Self::Witnessed),
            "cli_reported" => Some(Self::CliReported),
            _ => None,
        }
    }
}

/// Recognize guarded-path declarations without retaining surrounding review prose.
pub fn vote_coverage(line: &str) -> bool {
    let line = line.trim().trim_start_matches(['-', '*', ' ']);
    let paths = if let Some(value) = line.strip_prefix("NO-CHECK-WEAKENED:") {
        value
    } else if let Some((_, paths)) = line
        .strip_prefix("PLANNED-ADDITION:")
        .and_then(|value| value.trim().split_once(char::is_whitespace))
        .filter(|(item, _)| record::valid_item_key(item))
    {
        paths
    } else {
        return false;
    };
    let mut paths = paths
        .split([',', ';'])
        .flat_map(str::split_whitespace)
        .peekable();
    paths.peek().is_some()
        && paths.all(|path| {
            let path = path.trim_matches(['`', '*']).trim_end_matches('.');
            crate::review_split::valid_diff_path(path)
                && path
                    .replace("::", "")
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-/".contains(&byte))
        })
}

impl Step for Vote {
    const FILE: &'static str = "vote.json";
    const GOOD: &'static [&'static str] = &["accepted"];

    fn valid(&self, common: &Common) -> bool {
        // Preserve older receipts for transport. The review reader requires the writer families.
        if self.writer_families.is_empty()
            && self.witnesses.is_empty()
            && self.seats.iter().all(|seat| seat.served_model.is_empty())
        {
            return true;
        }
        let exact_base = |base: &str| {
            commit_id(base)
                && base != self.head
                && (self.basis["base"] == base || self.basis["diff_base"] == base)
        };
        let mut ids = BTreeSet::new();
        commit_id(&self.head)
            && self.basis["head"] == self.head
            && self.basis["diff_base"]
                .as_str()
                .or_else(|| self.basis["base"].as_str())
                .is_some_and(exact_base)
            && !self.writer_families.is_empty()
            && self.writer_families.iter().all(|family| nonblank(family))
            && self.seats.iter().all(|seat| {
                nonblank(&seat.computer)
                    && record::valid_run_id(&seat.run_id)
                    && ids.insert(&seat.run_id)
                    && nonblank(&seat.served_family)
                    && nonblank(&seat.served_model)
                    && exact_base(&seat.from)
                    && seat.through == self.head
                    && seat.part.as_ref().is_none_or(|part| {
                        let digest = |text: &str| text.len() == 64 && commit_id(text);
                        self.basis["base"] == seat.from
                            && (1..=part.total).contains(&part.index)
                            && digest(&part.manifest_digest)
                            && digest(&part.patch_digest)
                    })
                    && match seat.verdict.as_str() {
                        "ACCEPT" | "REQUEST_CHANGES" => self.witnesses.contains_key(&seat.run_id),
                        "unwitnessed" => {
                            !self.witnesses.contains_key(&seat.run_id)
                                && (seat.high, seat.med, seat.low) == (0, 0, 0)
                                && seat.guarded_paths.is_empty()
                        }
                        _ => false,
                    }
                    && seat.guarded_paths.lines().all(vote_coverage)
            })
            && self.witnesses.keys().all(|id| ids.contains(id))
            && match common.state.as_str() {
                "accepted" => {
                    self.waiting.is_empty()
                        && !self.seats.is_empty()
                        && self.seats.iter().all(|seat| {
                            seat.verdict == "ACCEPT"
                                && seat.high == 0
                                && !self.writer_families.contains(&seat.served_family)
                        })
                }
                "refused" => self.waiting.is_empty(),
                "waiting" => self
                    .waiting
                    .iter()
                    .all(|seat| record::valid_run_id(&seat.seat) && nonblank(&seat.reason)),
                _ => false,
            }
    }
}

/// Read the exact-head vote through an owner-checked path and verify its lifecycle provenance.
pub fn trusted_review_vote(runs_dir: &Path, writer: &Value) -> io::Result<Option<Receipt<Vote>>> {
    if writer["role"] != "implement" {
        return Err(io::Error::other("chain vote requires a writer run"));
    }
    let run = writer["run_id"]
        .as_str()
        .filter(|run| record::valid_run_id(run))
        .ok_or_else(|| io::Error::other("writer run id is invalid"))?;
    let owner = writer["host"].as_str().filter(|host| nonblank(host));
    let origin = super::super::review_signal::is_origin_copy(writer);
    if origin && owner.is_none() {
        return Err(io::Error::other("writer run owner is missing"));
    }
    let head = writer["final_head"]
        .as_str()
        .or(writer["head_sha"].as_str())
        .filter(|head| commit_id(head))
        .ok_or_else(|| io::Error::other("writer run has no current head"))?;
    let file = open_vote(runs_dir, run);
    let vote: Option<Receipt<Vote>> = decode_receipt(file, run, Some(owner.filter(|_| origin)))?;
    let vote = vote.filter(|vote| !vote.detail.writer_families.is_empty());
    if vote.as_ref().is_some_and(|vote| vote.detail.head != head) {
        return Err(io::Error::other("chain vote names another head"));
    }
    Ok(vote)
}

#[cfg(target_os = "linux")]
fn open_vote(runs_dir: &Path, run: &str) -> io::Result<fs::File> {
    use crate::hand_writer_output::{descriptor_path, directory_at, open_owned_directory};
    use std::os::unix::fs::MetadataExt;
    let runs = open_owned_directory(runs_dir)?;
    let directory = directory_at(&runs, Path::new(run))?;
    let chain = directory_at(&directory, Path::new("chain"))?;
    for dir in [&runs, &directory, &chain] {
        if dir.metadata()?.mode() & 0o022 != 0 {
            return Err(io::Error::other("untrusted vote directory permissions"));
        }
    }
    let file = record_file::open_record(&descriptor_path(&chain).join(Vote::FILE))?;
    let metadata = file.metadata()?;
    if metadata.uid() != chain.metadata()?.uid() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::other("untrusted vote file owner or permissions"));
    }
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
fn open_vote(_: &Path, _: &str) -> io::Result<fs::File> {
    Err(io::ErrorKind::Unsupported.into())
}
