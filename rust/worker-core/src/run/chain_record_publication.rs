//! Install watch evidence and its checked controller publication.
use super::*;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Install {
    pub entries: Vec<Activation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_digest: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub failures: BTreeSet<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Activation {
    pub computer: String,
    pub contains_merge_commit: bool,
    pub activation: String,
    pub revision: String,
    pub acceptance_digest: String,
    pub answers: BTreeMap<String, GoalAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity: Option<String>,
    pub watch_start: DateTime<Utc>,
    pub watch_end: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalAnswer {
    Passed,
    Failed,
    Unclear,
}

/// Save a controller install observation only while the selected local queue receipt still matches.
pub fn write_install_checked(
    state: &Path,
    receipt: &Receipt<Install>,
    selected: Option<&Receipt<LandingQueue>>,
) -> io::Result<()> {
    let run = &receipt.common.writer_run_id;
    write_receipt(state, receipt, false, None, &|| {
        let current = owned(state, run, true)
            .remove(LandingQueue::FILE)
            .map(serde_json::from_value::<Receipt<LandingQueue>>)
            .transpose()?;
        if current.as_ref() != selected {
            return Err(io::Error::other("selected landing receipt changed"));
        }
        if selected.is_some_and(|queue| !same_identity(&queue.common, &receipt.common)) {
            return Err(io::Error::other(
                "install receipt identity differs from landing",
            ));
        }
        if receipt.common.state != "pending"
            && !selected.is_some_and(|queue| queue.common.state == "merged")
        {
            return Err(io::Error::other("install proof requires a merged landing"));
        }
        if read::<Install>(state, run)?.is_some()
            && !owned(state, run, false).contains_key(Install::FILE)
        {
            return Err(io::Error::other(
                "install receipt belongs to another publisher",
            ));
        }
        Ok(())
    })
}

/// Immutable identity is shared by all steps and preserved across attempts.
pub(super) fn same_identity(left: &Common, right: &Common) -> bool {
    left.writer_run_id == right.writer_run_id
        && left.batch_id == right.batch_id
        && left.repository == right.repository
        && left.items == right.items
}
