//! The command the launch adapter runs, and the question readiness asks it.
use super::{internal, LaunchAdapter};
use crate::errors::ToolError;
use std::{path::Path, process::Command, time::Duration};

impl LaunchAdapter {
    /// Whether a launch would start, asked without starting a run. The default adapter is sent
    /// an empty request, which only the imported launch module refuses as invalid; a configured
    /// program answers its help.
    pub(crate) fn answers(&self, state: &Path, timeout: Duration) -> bool {
        let Ok(mut command) = self.command(state) else {
            return false;
        };
        let configured = self.program.is_some();
        if configured {
            command.arg("--help");
        } else {
            command.env("PYTHONDONTWRITEBYTECODE", "1");
        }
        crate::adapter::run_command(command, timeout).is_ok_and(|(code, _, refusal)| {
            if configured {
                code == 0
            } else {
                code == 1 && refusal.starts_with("launch-spec failed: invalid request")
            }
        })
    }

    /// The command a launch runs.
    pub(super) fn command(&self, state: &Path) -> Result<Command, ToolError> {
        if let Some(program) = &self.program {
            if !Path::new(program).is_absolute() {
                return Err(internal("launch adapter could not start"));
            }
            return Ok(Command::new(program));
        }
        let mut cmd = Command::new(&self.python);
        cmd.args(["-m", "plangraph.spawner.cli", "--state"])
            .arg(state)
            .arg("launch-spec");
        Ok(cmd)
    }
}
