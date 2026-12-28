//! Bind Keeper's split-review dispatcher and publish the joined integration witness.
use crate::errors::ToolError;
use pg_worker_core::{
    host_command,
    review_split::{DISPATCHER_CREDENTIAL_ERROR, DISPATCHER_FILE_ID_ENV, RUN_BOUND_REVIEW_HOLDER},
    run::{
        private_credential::PrivateCredential, record::run_dir, record_io::atomic_write_private,
    },
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::OnceLock,
    time::{Duration, Instant},
};

pub(crate) const DISPATCHER_TOKEN_FILE: &str = "PG_PART_REVIEW_DISPATCHER_TOKEN_FILE";
static DISPATCHER_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Take the private setting before starting the runtime or any child process.
pub(crate) fn take_dispatcher_setting() {
    DISPATCHER_PATH.get_or_init(|| {
        let path = std::env::var_os(DISPATCHER_TOKEN_FILE).map(PathBuf::from);
        std::env::remove_var(DISPATCHER_TOKEN_FILE);
        std::env::remove_var(DISPATCHER_FILE_ID_ENV);
        path
    });
}

#[derive(Default)]
pub(crate) struct Dispatcher {
    token_file: Option<Box<(PathBuf, PrivateCredential)>>,
}

impl Dispatcher {
    /// Hold the selected file open so its identity cannot be reused between outbox calls.
    pub(crate) fn configured() -> Result<Self, String> {
        Self::from_setting(DISPATCHER_PATH.get().and_then(Option::as_deref))
    }

    /// Validate only the independent dispatcher's file on platforms with Unix modes.
    fn from_setting(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        if cfg!(not(unix)) {
            return Err(format!("{DISPATCHER_TOKEN_FILE} requires Unix file modes"));
        }
        let credential = PrivateCredential::open(path).ok_or_else(credential_refusal)?;
        Ok(Self {
            token_file: Some(Box::new((path.to_owned(), credential))),
        })
    }

    /// Set the file for the outbox child only; leases retain the supervisor's own login.
    pub(crate) fn invoke(
        &self,
        args: &[&str],
        deadline: Option<Instant>,
    ) -> Result<Output, String> {
        let mut command = Command::new("plangraph");
        command
            .arg("keeper-outbox")
            .args(args)
            .env_remove(DISPATCHER_FILE_ID_ENV);
        if let Some((path, credential)) = self.token_file.as_deref() {
            command
                .env("PG_TOKEN_FILE", path)
                .env(DISPATCHER_FILE_ID_ENV, credential.identity());
        }
        let timeout = Duration::from_secs(60);
        let result = if let Some(deadline) = deadline {
            host_command::capture_with_environment_until(
                &mut command,
                deadline.min(Instant::now() + timeout),
            )
        } else {
            host_command::capture_with_environment(&mut command, timeout)
        };
        result.map_err(|_| "Keeper part outbox unavailable".into())
    }

    /// Recognize a local credential refusal or Keeper's exact run-bound holder refusal.
    pub(crate) fn admission_refusal(&self, output: &Output) -> Option<String> {
        if output.status.success() {
            return None;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut reasons = stderr
            .lines()
            .filter_map(|line| line.strip_prefix("keeper outbox: "));
        match reasons.find(|reason| {
            matches!(
                *reason,
                DISPATCHER_CREDENTIAL_ERROR | RUN_BOUND_REVIEW_HOLDER
            )
        }) {
            Some(DISPATCHER_CREDENTIAL_ERROR) => return Some(credential_refusal()),
            Some(RUN_BOUND_REVIEW_HOLDER) => {}
            _ => return None,
        }
        let instruction = if self.token_file.is_some() {
            "selects the holder. Point it at an independent dispatcher's token file."
        } else {
            "is unset. Set it to an independent dispatcher's token file."
        };
        Some(format!(
            "Use a separate dispatcher login to deliver split reviews of this item. {DISPATCHER_TOKEN_FILE} {instruction}"
        ))
    }
}

/// The ordinary login bypasses the private-file requirement on non-Unix hosts.
#[cfg(all(test, not(unix)))]
#[test]
fn only_the_new_dispatcher_setting_requires_unix_modes() {
    assert!(Dispatcher::from_setting(None).unwrap().token_file.is_none());
    assert_eq!(
        Dispatcher::from_setting(Some(Path::new("dispatcher")))
            .err()
            .unwrap(),
        format!("{DISPATCHER_TOKEN_FILE} requires Unix file modes"),
    );
}

/// Describe a selected credential refusal without exposing the path or contents.
fn credential_refusal() -> String {
    format!("{DISPATCHER_TOKEN_FILE} must name a readable private token file that stays the same during review")
}

/// Release only the integration anchor, preserving its original review verdict and witness.
pub(crate) fn publish_anchor(state: &Path, group: &Value) -> Result<(), ToolError> {
    let fail = |message: &str| ToolError::Internal(message.into());
    let anchor = group["receipt_run_id"]
        .as_str()
        .ok_or_else(|| fail("joined approval has no integration anchor"))?;
    let run_ids: Vec<_> = group["seats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|seat| seat["run_id"].as_str())
        .collect();
    let mut record = crate::records::read_record(state, &json!(anchor))?;
    if record["review_group"]["name"] != "integration"
        || record["review_group"]["manifest_digest"] != group["manifest_digest"]
        || record["head_sha"] != group["manifest"]["head"]
        || record["run_id"] != anchor
    {
        return Err(fail(
            "integration anchor does not match the proven review manifest",
        ));
    }
    let fields = record
        .as_object_mut()
        .ok_or_else(|| fail("invalid integration seat record"))?;
    fields.remove("spawn_pin");
    fields.insert(
        "review_join".into(),
        json!({
            "head":group["manifest"]["head"],"manifest_digest":group["manifest_digest"],
            "seat_run_ids":run_ids,
        }),
    );
    let path = run_dir(state, anchor)
        .map_err(|_| fail("invalid integration anchor run"))?
        .join("record.json");
    atomic_write_private(&path, record.to_string().as_bytes())
        .map_err(|_| fail("could not publish integration witness"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use pg_worker_core::{
        executable_test_support::write_private_executable,
        run::{
            group::Confinement,
            supervise::Config,
            supervisor::{Supervisor, SupervisorCfg},
        },
    };
    use std::{fs, sync::Arc};

    /// Exercise each launch adapter and seat in an isolated supervisor environment.
    #[test]
    fn review_seats_do_not_inherit_the_dispatcher_setting() {
        const FIXTURE: &str = "PG_FIXTURE_SEAT_ENV";
        let Some(root) = std::env::var_os(FIXTURE) else {
            let root = tempfile::tempdir().unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("HOME", root.path())
                .env("XDG_CONFIG_HOME", root.path())
                .env(FIXTURE, root.path())
                .env(DISPATCHER_TOKEN_FILE, root.path().join("dispatcher"))
                .env("PG_SPAWND_LAUNCH_CMD", root.path().join("adapter"))
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        take_dispatcher_setting();
        let root = Path::new(&root);
        let probe = format!(
            "test -z \"${{{DISPATCHER_TOKEN_FILE}+set}}\" || exit 71\nif env | grep -Fq -- '{}/dispatcher'; then exit 72; fi\n",
            root.display(),
        );
        write_private_executable(
            root.join("adapter"),
            format!(
                "#!/bin/sh\ncat >/dev/null\n{probe}cat '{}/spec.json'\n",
                root.display(),
            ),
        );
        let state = root.join("state");
        let supervisor = Supervisor::new(SupervisorCfg::new(Config {
            state_dir: state.clone(),
            confinement: Confinement::Plain,
            ..Config::default()
        }))
        .unwrap();
        let runs = crate::runs::Runs::new(Arc::new(supervisor));
        let args = json!({"prompt":"review","card":{},"wait_seconds":5,"verbose":true});
        for (harness, family) in [
            ("opencode", "muse"),
            ("claude", "anthropic"),
            ("codex", "openai"),
        ] {
            let seat = root.join(harness);
            let marker = root.join(format!("{harness}-ran"));
            write_private_executable(
                &seat,
                format!("#!/bin/sh\n{probe}touch '{}'\n", marker.display()),
            );
            fs::write(
                root.join("spec.json"),
                json!({"argv":[seat],"cwd":root,"env":{},
                "stdin":"review","prompt":"review"})
                .to_string(),
            )
            .unwrap();
            let leg = json!({"id":harness,"harness":harness,"family":family,"model":"fixture-model",
                "tool_mode":"inline-only"});
            let plan = json!({"first_leg":leg,"legs":[leg],"skipped":[]});
            let record = runs
                .spawn(
                    &state,
                    args.as_object().unwrap(),
                    "fixture",
                    json!("review"),
                    plan,
                )
                .unwrap_or_else(|error| panic!("{harness}: {}", error.into_error_data().message));
            assert!(marker.is_file(), "{harness}: {record}");
        }
    }
}
