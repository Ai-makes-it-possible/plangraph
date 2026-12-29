//! Surface the observations each producer actually recorded for its stage.

use super::{Milestone, Proof, Stage, Status, DATA_LINK};
use pg_worker_core::run::chain_record::{
    utc, Activation, Answer, ChainRecord, Evidence, State, ADMISSION_RELEASE_MERGED,
};
use std::collections::BTreeMap;

/// Convert the producer's states and safe link candidates into the shared page row.
pub(super) fn milestone(step: Stage, receipt: Option<&ChainRecord>) -> Milestone {
    let mut output = Milestone {
        step,
        state: Status::Missing,
        at: None,
        reason: None,
        link: None,
        proofs: vec![],
        incident: None,
    };
    let Some(receipt) = receipt else {
        return output;
    };
    let h = &receipt.header;
    output.state = match h.state {
        State::Done | State::Installed | State::Merged
            if step != Stage::Close || h.state == State::Done =>
        {
            Status::Done
        }
        State::Done | State::Installed | State::Merged | State::Running | State::HandedOver => {
            Status::Running
        }
        State::Waiting | State::Queued | State::ProofMissing => Status::Waiting,
        State::Released
            if step == Stage::Admission
                && h.reason.as_deref() == Some(ADMISSION_RELEASE_MERGED) =>
        {
            Status::Done
        }
        State::Broken | State::Refused | State::OpenAgain | State::Released => Status::Broken,
    };
    output.at = utc(&h.time);
    output.reason.clone_from(&h.reason);
    output.link = Some(DATA_LINK.into());
    match &receipt.evidence {
        Evidence::Pick(pick) => {
            output.link = Some(pick.wish.clone());
            if output.state == Status::Done {
                if let Some(reason) = &h.reason {
                    output.proofs.push(Proof {
                        line: reason.clone(),
                        link: None,
                    });
                }
            }
        }
        Evidence::Admission(admission) => output.link = commit_link(&h.repository, &admission.base),
        Evidence::Write(record) => {
            if let Some(head) = &record.head {
                output.link = commit_link(&h.repository, head).or(output.link);
            }
        }
        Evidence::Vote(record) => output.link = commit_link(&h.repository, &record.head),
        Evidence::Landing(landing) => {
            output.link = Some(format!(
                "https://github.com/{}/pull/{}",
                h.repository, landing.number
            ));
            if h.state == State::Merged {
                output.at = landing.merge_time.as_deref().and_then(utc);
            }
        }
        Evidence::Install(install) => {
            output.incident.clone_from(&install.incident);
            let latest = latest_activations(&install.entries);
            let newest = latest.values().max_by_key(|entry| utc(&entry.watch_start));
            if let Some(entry) = newest {
                output.link = commit_link(&h.repository, &entry.revision).or(output.link);
            }
            if output.state == Status::Done {
                if latest.values().any(|entry| {
                    !entry.merge_commit_contained
                        || entry
                            .answers
                            .values()
                            .any(|answer| *answer == Answer::Failed)
                }) {
                    output.state = Status::Broken;
                    output
                        .reason
                        .get_or_insert_with(|| "An installation or watch check failed.".into());
                } else if latest.values().any(|entry| {
                    entry.watch_end.as_deref().and_then(utc) > output.at
                        || entry.watch_end.is_none()
                        || entry
                            .answers
                            .values()
                            .any(|answer| *answer == Answer::Unclear)
                }) {
                    output.state = Status::Running;
                }
            }
        }
        Evidence::Outcome(outcome) => {
            output.incident.clone_from(&outcome.incident);
            for proof in outcome.proofs.values() {
                output.proofs.push(Proof {
                    line: proof.line.clone(),
                    link: Some(proof.reference.clone()),
                });
            }
            output.link = output
                .proofs
                .iter()
                .find_map(|proof| proof.link.clone())
                .or(output.link);
        }
    }
    output
}

/// A new activation supersedes earlier watch observations on the same computer.
fn latest_activations(entries: &[Activation]) -> BTreeMap<&str, &Activation> {
    let mut by_computer: BTreeMap<&str, &Activation> = BTreeMap::new();
    for entry in entries {
        let latest = by_computer.entry(&entry.computer).or_insert(entry);
        if utc(&entry.watch_start) >= utc(&latest.watch_start) {
            *latest = entry;
        }
    }
    by_computer
}

/// Build a GitHub commit link only for a full verified object ID.
fn commit_link(repo: &str, sha: &str) -> Option<String> {
    pg_worker_core::lane_delete::valid_sha(sha)
        .then(|| format!("https://github.com/{repo}/commit/{sha}"))
}
