use super::*;
use pg_worker_core::executable_test_support::write_executable;
use std::process::Child;

/// A long-running program started from the install directory, stopped when the test ends.
pub(super) struct Running(pub(super) Child);

impl Running {
    /// Start a copy of `sleep` under `name` in the fixture's install directory.
    pub(super) fn start(fixture: &Fixture, name: &str) -> Self {
        let bin = fixture.home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        if !bin.join(name).exists() {
            write_executable(bin.join(name), fs::read("/usr/bin/sleep").unwrap());
        }
        Self(
            pg_worker_core::stall::spawn_retrying_with(
                || Command::new(bin.join(name)).arg("120").spawn(),
                &mut std::thread::sleep,
            )
            .unwrap(),
        )
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The Keeper and the feeder are only named when they run a replaced program.
#[test]
fn a_keeper_and_feeder_on_a_replaced_program_are_reported_not_live() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    // The install replaces `fixture-bin` under the first two processes and not under the third.
    let keeper = Running::start(&fixture, "fixture-bin");
    let feeder = Running::start(&fixture, "fixture-bin");
    let fine = Running::start(&fixture, "current");
    write_executable(
        fixture.tools.join("systemctl"),
        format!(
            r#"#!/bin/sh
if [ "$2" = list-units ] && [ "$3" = --type=service ]; then
  printf '%s loaded active running unit\n' plangraph-keeper.service pg-feeder.service fine.service
elif [ "$2" = show ]; then
  printf 'Id=plangraph-keeper.service\nMainPID={}\n\nId=pg-feeder.service\nMainPID={}\n\nId=fine.service\nMainPID={}\n'
elif [ "$2" = restart ]; then
  echo "$*" >> "$HOME/restarts"
fi
"#,
            keeper.0.id(),
            feeder.0.id(),
            fine.0.id()
        ),
    );

    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("NOT LIVE plangraph-keeper.service"),
        "{stderr}"
    );
    assert!(stderr.contains("NOT LIVE pg-feeder.service"), "{stderr}");
    assert!(!stderr.contains("fine.service"), "{stderr}");
    assert!(!fixture.home.join("restarts").exists());
    // The release itself stays installed and receipted.
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
    assert!(fixture
        .shared
        .join("example~fixture")
        .join(format!("{}.first.good", fixture.tip))
        .is_file());
}
