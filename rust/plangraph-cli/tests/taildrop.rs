//! `plangraph taildrop-sort`: one bounded fetch, filing by name only, nothing overwritten.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_private_executable;
use plangraph_cli::atomic;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

struct Inbox {
    root: tempfile::TempDir,
}
impl Inbox {
    /// A `tailscale` that records each call and then runs `body` with the target as `$dir`.
    fn new(body: &str) -> Self {
        let inbox = Self {
            root: tempfile::tempdir().unwrap(),
        };
        inbox.tool("tailscale", body);
        inbox
    }
    fn tool(&self, name: &str, body: &str) {
        let bin = self.root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let path = bin.join(name);
        let script =
            format!("#!/bin/sh\nfor dir; do :; done\necho \"$*\" >> \"$HOME/calls\"\n{body}\n");
        write_private_executable(path, script);
    }
    fn drop_dir(&self) -> PathBuf {
        self.root.path().join("drop")
    }
    fn incoming(&self, name: &str) -> PathBuf {
        let dir = self.drop_dir().join("incoming");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, "opaque").unwrap();
        path
    }
    fn run(&self, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.root.path().join("bin").display());
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("HOME", self.root.path())
            .env("PATH", path)
            .env("PLANGRAPH_TAILDROP_ROOT", self.drop_dir())
            .arg("taildrop-sort")
            .args(args)
            .output()
            .unwrap()
    }
    fn calls(&self) -> usize {
        fs::read_to_string(self.root.path().join("calls")).map_or(0, |text| text.lines().count())
    }
}
fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}
fn gone(pid: &str) -> bool {
    let running = || {
        fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|stat| {
            stat.rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with(['Z', 'X']))
        })
    };
    let end = Instant::now() + Duration::from_secs(5);
    while running() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    !running()
}

#[test]
fn taildrop_fetch_sort_and_retry() {
    let inbox = Inbox::new(
        "[ -e \"$HOME/once\" ] || { : > \"$HOME/once\"; printf new > \"$dir/team__notes\"; }",
    );
    let drop = inbox.drop_dir();
    for (name, to) in [
        ("team-2__-rf", "team-2/_-rf"),
        ("team__..", "team/_.."),
        ("Team__x", "unsorted/Team__x"),
        ("a.b__x", "unsorted/a.b__x"),
        ("incoming__x", "unsorted/incoming__x"),
        ("a__", "unsorted/a__"),
        ("a__x\ty", "unsorted/a__x\ty"),
    ] {
        inbox.incoming(name);
        let out = inbox.run(&[]);
        assert!(out.status.success(), "{name}: {out:?}");
        assert!(drop.join(to).is_file(), "{name} to {to}");
    }
    let log = text(&drop.join("sort.log"));
    assert!(log.contains("a__x y") && !log.contains('\t'), "{log}");
    // The same name again, unreadable and clashing: filed beside the first, mode kept.
    fs::write(inbox.root.path().join("bin/tailscale"), "#!/bin/sh\n").unwrap();
    let sealed = inbox.incoming("team__notes");
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
    symlink("/missing", drop.join("incoming/link")).unwrap();
    assert!(inbox.run(&[]).status.success());
    assert_eq!(text(&drop.join("team/notes")), "new");
    let kept = fs::metadata(drop.join("team/notes.1")).unwrap();
    assert_eq!(kept.permissions().mode() & 0o777, 0);
    assert!(drop.join("incoming/link").symlink_metadata().is_ok());
    assert!(!sealed.exists());
}

#[test]
fn a_stalled_fetch_is_killed_nothing_is_sorted_and_the_next_run_retries() {
    let inbox = Inbox::new("sleep 60 & echo $! > \"$HOME/pid\"; wait");
    let waiting = inbox.incoming("team__x");
    let started = Instant::now();
    let out = inbox.run(&["--timeout-seconds", "1"]);
    assert!(out.status.success(), "{out:?}");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fetch unavailable"));
    assert!(waiting.is_file());
    assert!(gone(&text(&inbox.root.path().join("pid"))));
    inbox.tool("tailscale", "exit 0");
    assert!(inbox.run(&[]).status.success());
    assert!(inbox.drop_dir().join("team/x").is_file());
}

#[test]
fn a_second_fetcher_and_a_linked_destination_are_refused() {
    let inbox = Inbox::new("exit 0");
    let waiting = inbox.incoming("team__x");
    let held = atomic::lock(&inbox.drop_dir().join("fetcher")).unwrap();
    assert_eq!(inbox.run(&[]).status.code(), Some(3));
    assert_eq!(inbox.calls(), 0);
    drop(held);
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), inbox.drop_dir().join("team")).unwrap();
    assert_eq!(inbox.run(&[]).status.code(), Some(3));
    assert!(waiting.is_file());
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn a_move_cut_off_after_the_link_is_finished_without_a_duplicate() {
    let inbox = Inbox::new("exit 0");
    let waiting = inbox.incoming("team__x");
    let team = inbox.drop_dir().join("team");
    fs::create_dir_all(&team).unwrap();
    fs::hard_link(&waiting, team.join("x")).unwrap();
    assert!(inbox.run(&[]).status.success());
    assert!(!waiting.exists());
    assert!(!team.join("x.1").exists());
    assert_eq!(text(&team.join("x")), "opaque");
}

#[test]
fn a_dry_run_checks_the_tool_the_lock_and_the_queue_and_writes_nothing() {
    let inbox = Inbox::new("exit 0");
    let out = inbox.run(&["--dry-run"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!inbox.drop_dir().exists());
    inbox.incoming("team__x");
    let out = inbox.run(&["--dry-run"]);
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(
        report.contains("waiting=1 fetch=available lock=free"),
        "{report}"
    );
    assert!(!inbox.drop_dir().join("team").exists());
    let held = atomic::lock(&inbox.drop_dir().join("fetcher")).unwrap();
    let out = inbox.run(&["--dry-run"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("lock=held"));
    drop(held);
    fs::remove_file(inbox.root.path().join("bin/tailscale")).unwrap();
    let path = inbox.root.path().join("bin");
    let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env_clear()
        .env("HOME", inbox.root.path())
        .env("PATH", path)
        .env("PLANGRAPH_TAILDROP_ROOT", inbox.drop_dir())
        .args(["taildrop-sort", "--dry-run"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("fetch=missing"));
    assert_eq!(inbox.calls(), 0);
}

#[test]
fn breaker_and_taildrop_validate_invocation() {
    let inbox = Inbox::new("exit 0");
    for args in [
        &["--timeout-seconds", "0"][..],
        &["--timeout-seconds", "3601"],
        &["--timeout-seconds"],
        &["--nope"],
        &["--dry-run", "extra"],
    ] {
        let out = inbox.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("usage:"));
    }
    assert!(!inbox.drop_dir().exists());
    assert_eq!(inbox.calls(), 0);

    // `unit-breaker` and `migrate-breaker` hand over to the executable installed beside this one.
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let cli = bin.path().join("plangraph");
    fs::hard_link(env!("CARGO_BIN_EXE_plangraph"), &cli).unwrap();
    let breaker = bin.path().join("unit-breaker");
    write_private_executable(&breaker, "#!/bin/sh\necho \"$*\"\nexit 7\n");
    for (args, handed) in [
        (&["unit-breaker", "status"][..], "status\n"),
        (&["migrate-breaker", "--dry-run"], "migrate --dry-run\n"),
    ] {
        let out = Command::new(&cli).env_clear().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), handed);
    }
}
