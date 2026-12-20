//! Isolated Cargo target paths for ordinary reviews.
use serde::Deserialize;
use std::{io, path::PathBuf};

#[derive(Deserialize)]
struct Request {
    role: String,
    probe_owned: bool,
    job_id: String,
    scratch: PathBuf,
    target: Option<PathBuf>,
}

/// Reply with a Cargo target for the review or null to keep the existing shared lease path.
pub fn project(input: impl io::Read) -> Result<String, String> {
    let request: Request =
        serde_json::from_reader(input).map_err(|_| "invalid review Cargo target request")?;
    let target = request.target()?;
    serde_json::to_string(&target).map_err(|error| error.to_string())
}

impl Request {
    /// Put the generated target under the launch temporary directory and never create it here.
    fn target(self) -> Result<Option<PathBuf>, &'static str> {
        if self.role != "review" || self.probe_owned {
            return Ok(None);
        }
        if let Some(target) = self.target.filter(|path| !path.as_os_str().is_empty()) {
            return Ok(Some(target));
        }
        if !self.scratch.is_absolute()
            || self.job_id.is_empty()
            || !self
                .job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err("invalid review Cargo scratch path or job ID");
        }
        Ok(Some(
            self.scratch.join(format!("{}-cargo-target", self.job_id)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// Read the same JSON reply consumed by the runner.
    fn reply(request: Value) -> Value {
        serde_json::from_str(&project(request.to_string().as_bytes()).unwrap()).unwrap()
    }

    /// Give two review jobs separate target paths, preserving the harness's explicit target.
    #[test]
    fn reviews_use_the_given_target_or_a_job_specific_path() {
        let scratch = tempfile::tempdir().unwrap();
        let request = |job_id, target| {
            json!({"role": "review", "probe_owned": false, "job_id": job_id,
                   "scratch": scratch.path(), "target": target})
        };
        let first = scratch.path().join("job-first-cargo-target");
        let second = scratch.path().join("job-second-cargo-target");
        assert_eq!(reply(request("job-first", None)), json!(first));
        assert_eq!(reply(request("job-second", Some(""))), json!(second));
        let explicit = scratch.path().join("given");
        assert_eq!(
            reply(request("job-first", explicit.to_str())),
            json!(explicit)
        );
        assert!(!first.exists());
    }

    /// Writers, fixers, and probe-owned reviews keep the shared lease, even with a target input.
    #[test]
    fn writers_fixers_and_owned_probes_keep_the_shared_lease() {
        for (role, probe_owned) in [("implement", false), ("fix", false), ("review", true)] {
            let request = json!({"role": role, "probe_owned": probe_owned, "job_id": "job-shared",
                                 "scratch": std::env::temp_dir(), "target": "explicit"});
            assert!(reply(request).is_null());
        }
    }

    /// Reject job IDs that could put a generated target outside launch scratch.
    #[test]
    fn generated_targets_reject_path_components_in_job_ids() {
        let request = json!({"role": "review", "probe_owned": false, "job_id": "../outside",
                             "scratch": std::env::temp_dir()});
        assert_eq!(
            project(request.to_string().as_bytes()).unwrap_err(),
            "invalid review Cargo scratch path or job ID"
        );
    }
}
