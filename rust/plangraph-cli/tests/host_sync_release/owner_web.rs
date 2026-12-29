use pg_worker_core::executable_test_support::{spawn, write_executable};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Output, Stdio},
};

pub(super) const MANIFEST: &str = r#"
[[unit]]
name = "pg-owner-web"
files = ["pg-owner-web.service"]
not_deployed = "provisioned separately"

[[unit]]
name = "plangraph-keeper"
files = ["plangraph-keeper.service"]
not_deployed = "provisioned separately"

[[binary]]
package = "plangraph-cli"
bin = "plangraph"
hosts = ["all"]
first_run = "fixture starts"
"#;

/// A release checks both live units and makes a failed owner-web restart fail the install.
#[test]
fn owner_web_restart_and_live_release_check() {
    super::release_install_fixture(false, MANIFEST);
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Publish a native stand-in whose executable identity is visible through procfs.
pub(super) fn write_process_fixture(path: &Path) {
    write_executable(path, fs::read("/bin/sh").unwrap());
}

/// Keep the fixture process alive on its own executable until the test drops it.
fn start_process(path: &Path) -> Running {
    Running(
        spawn(
            Command::new(path)
                .args(["-c", "read -r line"])
                .stdin(Stdio::piped()),
        )
        .unwrap(),
    )
}

/// Run the CLI with a fake manager and a real deleted process, without touching host units.
pub(super) fn verify(
    home: &Path,
    tools: &Path,
    install: impl Fn() -> Output,
    check: impl Fn() -> Output,
) {
    let dir = home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    for unit in ["pg-owner-web.service", "plangraph-keeper.service"] {
        fs::write(dir.join(unit), "").unwrap();
    }
    let old = home.join("plangraph");
    write_process_fixture(&old);
    let child = start_process(&old);
    fs::remove_file(old).unwrap();
    fs::write(home.join("old-pid"), child.0.id().to_string()).unwrap();
    let keeper_bin = home.join("keeper/plangraph");
    fs::create_dir(keeper_bin.parent().unwrap()).unwrap();
    write_process_fixture(&keeper_bin);
    let keeper = start_process(&keeper_bin);
    fs::write(home.join("keeper-pid"), keeper.0.id().to_string()).unwrap();

    write_executable(
        tools.join("systemctl"),
        r#"#!/bin/sh
case "$2" in
  list-units)
    if [ ! -f "$HOME/stopped" ]; then printf 'pg-owner-web.service loaded active running\n'; fi
    printf 'plangraph-keeper.service loaded active running\n' ;;
  show)
    case "$3" in
      plangraph-keeper.service) file=keeper-pid ;;
      *) file=old-pid
         if [ -f "$HOME/restart-ready" ] && [ -f "$HOME/restarted" ]; then file=restart-ready; fi ;;
    esac
    printf 'MainPID=%s\n' "$(cat "$HOME/$file")" ;;
  is-enabled)
    if [ -f "$HOME/disabled" ]; then printf 'disabled\n'; exit 1; fi
    printf 'enabled\n' ;;
  try-restart|restart)
    printf '%s\n' "$*" >> "$HOME/restarts"
    if [ -f "$HOME/restart-ready" ] || [ -f "$HOME/restart-inactive" ]; then
      : > "$HOME/restarted"
      exit 0
    fi
    exit 1 ;;
  is-active)
    if [ -f "$HOME/restart-inactive" ]; then printf 'failed\n'; exit 3; fi
    printf 'active\n' ;;
esac
"#,
    );
    let result = check();
    let detail = String::from_utf8_lossy(&result.stderr);
    assert!(
        detail.contains("pg-owner-web.service: runs a deleted plangraph"),
        "{result:?}"
    );
    assert!(
        detail.contains("plangraph-keeper.service: runs another plangraph"),
        "{result:?}"
    );
    fs::write(home.join("stopped"), "").unwrap();
    assert!(install().status.success());
    fs::remove_file(home.join("stopped")).unwrap();
    fs::write(home.join("disabled"), "").unwrap();
    assert!(install().status.success());
    fs::remove_file(home.join("disabled")).unwrap();
    assert!(!home.join("restarts").exists());

    let failed = install();
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("pg-owner-web.service"),
        "{failed:?}"
    );
    assert_eq!(
        fs::read_to_string(home.join("restarts")).unwrap(),
        "--user try-restart -- pg-owner-web.service\n"
    );

    fs::write(home.join("restart-inactive"), "").unwrap();
    let inactive = install();
    assert_eq!(inactive.status.code(), Some(1), "{inactive:?}");
    assert!(
        String::from_utf8_lossy(&inactive.stderr).contains("pg-owner-web.service"),
        "{inactive:?}"
    );
    fs::remove_file(home.join("restart-inactive")).unwrap();
    fs::remove_file(home.join("restarted")).unwrap();

    let current = start_process(&home.join(".local/bin/plangraph"));
    fs::write(home.join("restart-ready"), current.0.id().to_string()).unwrap();
    let ready = install();
    assert!(ready.status.success(), "{ready:?}");
    assert!(
        String::from_utf8_lossy(&ready.stdout).contains("RESTARTED pg-owner-web.service"),
        "{ready:?}"
    );
}
