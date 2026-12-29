//! Binding and serving provenance of a batch review vote.
use super::*;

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
                "waiting" => {
                    !self.waiting.is_empty()
                        && self
                            .waiting
                            .iter()
                            .all(|seat| nonblank(&seat.seat) && nonblank(&seat.reason))
                }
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
    let owner = if super::super::review_signal::is_origin_copy(writer) {
        Some(
            writer["host"]
                .as_str()
                .filter(|host| nonblank(host))
                .ok_or_else(|| io::Error::other("writer run owner is missing"))?,
        )
    } else {
        None
    };
    let file = open_vote(runs_dir, run);
    let vote: Option<Receipt<Vote>> = decode_receipt(file, run, Some(owner))?;
    let vote = vote.filter(|vote| !vote.detail.writer_families.is_empty());
    let head = writer["final_head"]
        .as_str()
        .or(writer["head_sha"].as_str());
    if vote.as_ref().is_some_and(|vote| match head {
        Some(head) => vote.detail.head != head,
        None => owner.is_none(),
    }) {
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
