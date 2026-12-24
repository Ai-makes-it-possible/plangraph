//! Persist attempt identities for an exact split review group.
use super::{stop::Answer, Attempt};
use crate::{errors::ToolError, placement::parameter};
use pg_worker_core::run::{record::valid_run_id, record_io::atomic_write_private};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub(super) struct Saved {
    pub(super) attempts: Vec<Vec<Attempt>>,
    /// Permanent answers in a row with one reason, so a resumed group counts them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) streak: Vec<Answer>,
}

impl Saved {
    pub(super) fn load(path: &Path, total: usize) -> Result<Self, ToolError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let saved: Self = serde_json::from_slice(&bytes)
                    .map_err(|_| parameter("review part state is unreadable"))?;
                if saved.attempts.len() != total
                    || !saved
                        .attempts
                        .iter()
                        .flatten()
                        .all(|attempt| valid_run_id(&attempt.id))
                {
                    return Err(parameter("review part state differs from manifest"));
                }
                Ok(saved)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                attempts: vec![vec![]; total],
                streak: vec![],
            }),
            Err(_) => Err(parameter("review part state is unavailable")),
        }
    }

    pub(super) fn save(&self, path: &Path) -> Result<(), ToolError> {
        atomic_write_private(
            path,
            &serde_json::to_vec(self).expect("review attempt state serializes"),
        )
        .map_err(|_| parameter("could not save review part attempts"))
    }

    /// Record a reserved attempt's launch failure before the executor returns or retries.
    pub(super) fn launch_failed(
        &mut self,
        path: &Path,
        index: usize,
        error: &rmcp::ErrorData,
    ) -> Result<bool, ToolError> {
        let attempt = self.attempts[index].last_mut().expect("attempt was saved");
        eprintln!(
            "review part {} attempt {}: {}",
            index + 1,
            attempt.id,
            error.message
        );
        attempt.failure = Some(error.message.to_string());
        attempt.parameter_refused = error.code == rmcp::model::ErrorCode::INVALID_PARAMS;
        let refused = attempt.parameter_refused;
        self.save(path)?;
        Ok(refused)
    }
}
