use pg_worker_core::executable_test_support::{spawn, write_executable};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::Duration,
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

#[test]
fn owner_web_waits_outside_the_protected_minutes_and_checks_pinned_services() {
    super::release_install_fixture(
        false,
        Some(|home, repo, tools, install, check| {
            verify(home, repo, tools, install, check, Case::Window);
        }),
    );
}

#[test]
fn owner_web_restart_waits_for_the_socket_to_answer() {
    super::release_install_fixture(
        false,
        Some(|home, repo, tools, install, check| {
            verify(home, repo, tools, install, check, Case::Readiness);
        }),
    );
}

#[test]
fn owner_web_recovery_restarts_a_stopped_unit_and_waits_for_its_answer() {
    super::release_install_fixture(
        false,
        Some(|home, repo, tools, install, check| {
            verify(home, repo, tools, install, check, Case::Recovery);
        }),
    );
}

#[derive(Clone, Copy)]
enum Case {
    Window,
    Readiness,
    Recovery,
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

/// The installed fixture answers as the owner web does when the peer is not the proxy.
#[test]
#[ignore = "run as the installed fixture subprocess"]
fn serve_fixture() {
    let home = std::path::PathBuf::from(std::env::var_os("FIXTURE_HOME").unwrap());
    let listener = UnixListener::bind(home.join("owner.sock")).unwrap();
    println!("fixture socket bound");
    for connection in listener.incoming() {
        let accepted = connection.unwrap();
        // Being bound and running still leaves the client's readiness probe waiting.
        std::thread::sleep(Duration::from_millis(400));
        fs::write(home.join("answered"), "").unwrap();
        drop(accepted);
    }
}

/// Run the CLI with a fake manager and a real deleted process, without touching host units.
fn verify(
    home: &Path,
    repo: &Path,
    tools: &Path,
    install: &dyn Fn() -> Output,
    check: &dyn Fn() -> Output,
    case: Case,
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
         if [ -f "$HOME/stopped" ]; then file=/dev/null; fi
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
  is-failed)
    if [ -f "$HOME/restart-inactive" ]; then printf 'failed\n'; exit 0; fi
    printf 'active\n'; exit 1 ;;
  is-active)
    if [ -f "$HOME/restart-inactive" ]; then printf 'failed\n'; exit 3; fi
    printf 'active\n' ;;
esac
"#,
    );
    let token = home.join("fixture.token");
    fs::write(&token, "fixture").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    // SAFETY: getuid has no preconditions.
    let proxy_uid = if unsafe { libc::getuid() } == 0 { 1 } else { 0 };
    fs::write(
        home.join(".config/plangraph/owner-web.toml"),
        format!(
            r#"owner_login = "fixture"
origin = "https://example.invalid"
socket = {:?}
proxy_uid = {proxy_uid}
keeper_url = "http://127.0.0.1:1"
token_file = {token:?}
start_order = ["demo"]
default_receiver = "fixture"
"#,
            home.join("owner.sock"),
        ),
    )
    .unwrap();
    write_executable(
        tools.join("date"),
        "#!/bin/sh\n[ \"$*\" = '+%M' ] || exit 2\ncat \"$HOME/minute\"\n",
    );
    if matches!(case, Case::Window) {
        verify_window(home, repo, install, check);
        return;
    }
    fs::write(home.join("minute"), "06").unwrap();

    let mut current = Running(
        spawn(
            Command::new(home.join(".local/bin/plangraph"))
                .args([
                    "--ignored",
                    "--exact",
                    "owner_web::serve_fixture",
                    "--nocapture",
                ])
                .env("FIXTURE_HOME", home)
                .stdout(Stdio::piped()),
        )
        .unwrap(),
    );
    let fixture_started = BufReader::new(current.0.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap() == "fixture socket bound");
    assert!(
        fixture_started,
        "owner-web fixture could not bind its socket"
    );
    fs::write(home.join("restart-ready"), current.0.id().to_string()).unwrap();
    if matches!(case, Case::Readiness) {
        let active = install();
        assert!(active.status.success(), "{active:?}");
        assert!(home.join("answered").is_file(), "{active:?}");
        assert!(String::from_utf8_lossy(&active.stdout).contains("RESTARTED pg-owner-web.service"));
        return;
    }

    fs::write(home.join("restart-inactive"), "").unwrap();
    let inactive = install();
    assert_eq!(inactive.status.code(), Some(1), "{inactive:?}");
    assert!(
        String::from_utf8_lossy(&inactive.stderr).contains("pg-owner-web.service"),
        "{inactive:?}"
    );
    fs::remove_file(home.join("restart-inactive")).unwrap();
    fs::remove_file(home.join("restarted")).unwrap();
    fs::write(home.join("stopped"), "").unwrap();
    fs::write(home.join("minute"), "57").unwrap();
    let ready = install();
    assert!(ready.status.success(), "{ready:?}");
    assert!(home.join("answered").is_file(), "{ready:?}");
    assert_eq!(
        fs::read_to_string(home.join("restarts")).unwrap(),
        "--user try-restart -- pg-owner-web.service\n--user restart -- pg-owner-web.service\n"
    );
    assert!(!home
        .join(".local/state/plangraph/owner-web-restart.json")
        .exists());
}

fn verify_window(
    home: &Path,
    repo: &Path,
    install: &dyn Fn() -> Output,
    check: &dyn Fn() -> Output,
) {
    for minute in ["58", "59", "00", "05"] {
        fs::write(home.join("minute"), minute).unwrap();
        let held = install();
        assert_eq!(held.status.code(), Some(1), "{held:?}");
        let detail = String::from_utf8_lossy(&held.stderr);
        assert!(
            detail.contains("NOT LIVE pg-owner-web.service: restart deferred"),
            "{held:?}"
        );
        assert!(!home.join("restarts").exists());
    }
    // A local edit cannot hide either service from a pinned release readback.
    let manifest = repo.join("deploy/manifest.toml");
    let committed = fs::read(&manifest).unwrap();
    fs::write(&manifest, "").unwrap();
    let result = check();
    fs::write(&manifest, committed).unwrap();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let detail = String::from_utf8_lossy(&result.stderr);
    assert!(
        detail.contains("pg-owner-web.service: runs a deleted plangraph"),
        "{result:?}"
    );
    assert!(
        detail.contains("plangraph-keeper.service: runs another plangraph"),
        "{result:?}"
    );
    fs::write(home.join("minute"), "06").unwrap();
    fs::write(home.join("stopped"), "").unwrap();
    assert!(install().status.success());
    fs::remove_file(home.join("stopped")).unwrap();
    fs::write(home.join("disabled"), "").unwrap();
    let disabled = install();
    assert_eq!(disabled.status.code(), Some(1), "{disabled:?}");
    assert!(
        String::from_utf8_lossy(&disabled.stderr).contains("NOT LIVE pg-owner-web.service"),
        "{disabled:?}"
    );
    fs::remove_file(home.join("disabled")).unwrap();
    assert!(!home.join("restarts").exists());
}
