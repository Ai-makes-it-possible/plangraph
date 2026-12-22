//! The confined command of one harness launch, in the harness's priority class.

use super::{Harness, HarnessRun, JailConfig};
use pg_worker_core::scope::{self, Jail, system_ro};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Strip the environment, wrap in the jail when one is given and lower the priority.
pub(super) fn confined_command(
    mut cmd: Command,
    h: &dyn Harness,
    run: &HarnessRun,
    home: &Path,
    jail: Option<&JailConfig>,
) -> std::io::Result<Command> {
    pg_worker_core::sandbox_env::confine_harness(&mut cmd, home);
    if let Some(j) = jail {
        cmd.env("TMPDIR", &j.tmp);
        let mut ro = system_ro();
        if let Some(binary) = h.binary() {
            ro.extend(scope::binary_ro(binary)?);
        }
        cmd = scope::wrap(
            cmd,
            &j.limits,
            &Jail {
                bin: &j.bin,
                rw: vec![
                    run.workdir.to_path_buf(),
                    home.to_path_buf(),
                    j.tmp.clone(),
                    PathBuf::from("/dev/null"),
                ],
                ro,
            },
        );
    }
    // After the wrap: it rebuilds the command.
    pg_worker_core::priority::apply(&mut cmd, h.class());
    Ok(cmd)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::*;

    /// Nice 19 and idle I/O come only from the launch hook, never from the test runner.
    #[test]
    fn run_harness_starts_its_child_in_the_harness_class() {
        struct Lowest;
        impl Harness for Lowest {
            fn name(&self) -> &str {
                "lowest"
            }
            fn class(&self) -> Class {
                Class {
                    nice: 19,
                    io_idle: true,
                }
            }
            fn command(&self, run: &HarnessRun) -> Command {
                let mut c = Command::new("sh");
                c.arg("-c")
                    .arg("cut -d' ' -f19 /proc/self/stat; ionice -p $$")
                    .current_dir(run.workdir);
                c
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let run = HarnessRun {
            workdir: dir.path(),
            model: "m",
            prompt: "p",
        };
        let r = run_harness(
            &Lowest,
            &run,
            home.path(),
            &Opts::default(),
            &|| false,
            None,
        )
        .unwrap();
        assert_eq!(String::from_utf8_lossy(&r.output).trim(), "19\nidle");
    }

    #[test]
    fn production_harnesses_pass_the_agent_class() {
        assert_eq!(Opencode::new().class(), Class::AGENT);
        assert_eq!(ClaudeCode::new().class(), Class::AGENT);
    }
}
