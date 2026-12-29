#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_ready_executable;
use std::{fs, path::Path, process::Output};

const OLD: &str = "2001-01-01T00:00:00Z";

/// Run a fixed, whitespace-delimited Git fixture command.
fn git(repo: &Path, args: &str, date: &str) -> String {
    let out = pg_worker_core::git_test_support::command(repo)
        .args(["-c", "commit.gpgsign=false"])
        .env("GIT_COMMITTER_DATE", date)
        .args(args.split_ascii_whitespace())
        .output()
        .unwrap();
    assert!(out.status.success(), "{args}: {:?}", out.stderr);
    String::from_utf8(out.stdout).unwrap().trim().into()
}

/// Make an offline checkout with one published commit.
fn fixture(base: &Path) -> String {
    fs::create_dir(base.join("state")).unwrap();
    fs::create_dir(base.join("trees")).unwrap();
    fs::write(base.join("pins.json"), "[]").unwrap();
    git(base, "init -b main", OLD);
    git(base, "init --bare origin.git", OLD);
    git(base, "remote add origin origin.git", OLD);
    git(base, "commit --allow-empty -m published", OLD);
    git(base, "push origin main", OLD);
    git(
        base,
        "remote set-url origin https://example.invalid/fixture/sweep.git",
        OLD,
    );
    fs::create_dir(base.join("bin")).unwrap();
    write_ready_executable(
        base.join("bin/git"),
        r#"#!/bin/sh
export PATH="$FIXTURE_PATH"
case " $* " in
    *" fetch "*) exec git -c url.origin.git.insteadOf=https://example.invalid/fixture/sweep.git "$@" ;;
esac
exec git "$@"
"#,
    );
    write_ready_executable(
        base.join("bin/gh"),
        r#"#!/bin/sh
while [ "$#" -gt 0 ]; do
    if [ "$1" = --head ]; then
        case "$2" in
            no-pr) printf '[]'; exit 0 ;;
            open) state=OPEN ;;
            *) state=MERGED ;;
        esac
        printf '[{"number":7,"state":"%s","headRefOid":"%s","isCrossRepository":false}]' "$state" "$FIXTURE_HEAD"
        exit 0
    fi
    shift
done
printf '[]'
"#,
    );
    git(base, "rev-parse HEAD", OLD)
}

/// Invoke the same pass as the daily service.
fn sweep(base: &Path, flags: &[&str], claims: &str) -> Output {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"));
    pg_worker_core::git_test_support::configure(&mut cmd, base);
    let fixture_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(base.join("bin")).chain(std::env::split_paths(&fixture_path)),
    )
    .unwrap();
    let args = "--repo . --root trees --pins pins.json --state state --reap --daily";
    cmd.env_remove("HOST_LINK_ID");
    let unit = include_str!("../../../deploy/systemd/pg-worktree-sweep.service");
    for line in unit
        .lines()
        .filter_map(|line| line.strip_prefix("EnvironmentFile=-%h/"))
    {
        if let Ok(settings) = fs::read_to_string(base.join(line)) {
            for (key, value) in settings.lines().filter_map(|line| line.split_once('=')) {
                cmd.env(key, value);
            }
        }
    }
    cmd.args(args.split_ascii_whitespace())
        .args(flags)
        .args(["--claims-reader", claims])
        .env("PATH", path)
        .env("FIXTURE_PATH", fixture_path)
        .env("FIXTURE_HEAD", git(base, "rev-parse main", OLD))
        .output()
        .unwrap()
}

const CLAIMS: &str = r#"printf '%s' '{"paths":[],"branches":["claimed"]}'"#;

#[test]
/// Keep protected names and use the recovery list to restore one removed ref.
fn daily_sweep_keeps_protected_names_and_can_restore_one() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let sha = fixture(base);
    for name in "old alpha beta pinned checked broken-log no-log no-pr open claimed reset bisect"
        .split_whitespace()
    {
        git(base, &format!("branch {name}"), OLD);
    }
    git(base, "push origin.git old", OLD);
    let now = chrono::Utc::now().to_rfc3339();
    git(base, "branch recent", &now);
    git(base, "worktree add trees/checked checked", OLD);
    git(
        base,
        "symbolic-ref refs/heads/checked-alias refs/heads/checked",
        OLD,
    );
    git(
        base,
        "-C trees/checked symbolic-ref HEAD refs/heads/checked-alias",
        OLD,
    );
    fs::write(base.join("state/local-branch-pins.txt"), "pinned\n").unwrap();
    fs::write(base.join(".git/logs/refs/heads/broken-log"), "bad\n").unwrap();
    git(base, "reflog expire --expire=all refs/heads/no-log", OLD);
    git(base, "switch -c unmerged", OLD);
    for message in ["one", "two", "three"] {
        git(base, &format!("commit --allow-empty -m {message}"), OLD);
    }
    let unmerged = git(base, "rev-parse HEAD", OLD);
    git(base, "switch main", OLD);
    git(base, &format!("branch -f reset {unmerged}"), OLD);
    git(base, "branch -f reset main", OLD);
    git(base, "worktree add bisect-tree bisect", OLD);
    git(
        base,
        &format!("-C bisect-tree bisect start {unmerged} {sha}"),
        OLD,
    );
    assert_eq!(
        git(base, "-C bisect-tree rev-parse --abbrev-ref HEAD", OLD),
        "HEAD"
    );
    git(base, "pack-refs --all", OLD);
    for flags in [&[][..], &["--dry-run"][..]] {
        let preview = sweep(base, flags, CLAIMS);
        let report = String::from_utf8_lossy(&preview.stdout);
        assert!(
            preview.status.success() && report.contains("would-remove refs/heads/old"),
            "{preview:?}"
        );
        assert!(
            !report.contains("would-remove refs/heads/reset"),
            "{report}"
        );
        assert!(
            !report.contains("would-remove refs/heads/bisect"),
            "{report}"
        );
        assert!(
            report.contains("no-pr: no")
                && report.contains("open: open")
                && report.contains("claimed: claimed"),
            "{report}"
        );
        assert!(!base.join("state/sweep").exists());
        assert_eq!(git(base, "rev-parse refs/heads/old", OLD), sha);
    }
    let unavailable = sweep(base, &["--apply"], "exit 1");
    assert!(String::from_utf8_lossy(&unavailable.stdout).contains("kept refs/heads/old:"));
    assert_eq!(git(base, "rev-parse refs/heads/old", OLD), sha);

    let state = base.join("state");
    let writable = fs::metadata(&state).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&state, read_only).unwrap();
    let blocked = sweep(base, &["--apply"], CLAIMS);
    fs::set_permissions(&state, writable).unwrap();
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stdout).contains("total=16 removed=0 stay=16"));

    let out = sweep(base, &["--apply"], CLAIMS);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("total=16 removed=2 stay=14"));
    let names = "for-each-ref --format=%(refname:short) refs/heads";
    let kept = "alpha\nbeta\nbisect\nbroken-log\nchecked\nchecked-alias\nclaimed\nmain\nno-pr\nopen\npinned\nrecent\nreset\nunmerged";
    assert_eq!(git(base, names, OLD), kept);
    let remote = "--git-dir=origin.git rev-parse refs/heads/old";
    assert_eq!(git(base, remote, OLD), sha);
    assert!(base.join("trees/checked").is_dir());
    let mut files = fs::read_dir(state.join("sweep")).unwrap().flatten();
    let list = files
        .find(|row| row.file_name().to_string_lossy().ends_with(".tsv"))
        .unwrap();
    let saved = fs::read_to_string(list.path()).unwrap();
    let repo = base.canonicalize().unwrap();
    let expected = format!("repo\tpath\tbranch\tsha\tPR\n{0}\t-\trefs/heads/no-log\t{sha}\t7\n{0}\t-\trefs/heads/old\t{sha}\t7\n", repo.display());
    assert_eq!(saved, expected);
    let row: Vec<_> = saved.lines().last().unwrap().split('\t').collect();
    let (reference, commit) = (row[2], row[3]);
    let restore = "git branch -- \"${ref#refs/heads/}\" \"$commit\"";
    assert!(include_str!("../../../docs/pg-reap.md").contains(restore));
    let short = reference.strip_prefix("refs/heads/").unwrap();
    git(base, &format!("branch -- {short} {commit}"), &now);
    assert_eq!(git(base, "rev-parse refs/heads/old", OLD), sha);
    assert!(!state.join("watchdog/outbox").exists());
}

/// Count beyond the capture limit and derive the alert host from the timer environment.
#[test]
fn daily_preview_alerts_for_oversized_backlog() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    fixture(base);
    git(base, "switch -c unmerged", OLD);
    git(base, "commit --allow-empty -m unmerged", OLD);
    let unmerged = git(base, "rev-parse HEAD", OLD);
    git(base, "switch main", OLD);
    fs::create_dir_all(base.join(".config/plangraph")).unwrap();
    fs::write(
        base.join(".config/plangraph/host-link.env"),
        "HOST_LINK_ID=fixture\n",
    )
    .unwrap();
    let outbox = base.join("state/watchdog/outbox");
    let refs = base.join(".git/refs/heads");
    let padding = "x".repeat(231);
    for n in 0..4_498 {
        fs::write(refs.join(format!("z-fixture-{n:04}-{padding}")), &unmerged).unwrap();
    }
    let out = sweep(base, &[], CLAIMS);
    assert!(out.status.success(), "{out:?}");
    let summary = String::from_utf8_lossy(&out.stdout);
    let counts = "total=4500 removed=0 stay=4500";
    assert!(summary.contains(counts), "{summary}");
    let event = fs::read_dir(outbox).unwrap().flatten().next().unwrap();
    let event: serde_json::Value =
        serde_json::from_reader(fs::File::open(event.path()).unwrap()).unwrap();
    assert_eq!(event["rule"], "local-branch-pressure");
    assert_eq!(event["stay"], 4500);
    assert_eq!(event["host"], "fixture");
}

/// A locked ref makes apply incomplete while other eligible names still go.
#[test]
fn daily_apply_reports_failed_ref_transaction() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let sha = fixture(base);
    git(base, "branch blocked", OLD);
    git(base, "branch removable", OLD);
    fs::write(base.join(".git/refs/heads/blocked.lock"), "").unwrap();
    let out = sweep(base, &["--apply"], CLAIMS);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("total=3 removed=1 stay=2"),
        "{out:?}"
    );
    assert_eq!(git(base, "rev-parse refs/heads/blocked", OLD), sha);
}

/// Apply observes the legacy creator lock and blocks ordinary Git checkout during publication.
#[test]
fn daily_apply_uses_git_and_legacy_checkout_locks() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let sha = fixture(base);
    git(base, "branch topic", OLD);
    let lock = pg_worker_core::lockfile::try_lock(&base.join("trees/.lock"))
        .unwrap()
        .unwrap();
    let busy = sweep(base, &["--apply"], CLAIMS);
    assert!(!busy.status.success(), "{busy:?}");
    assert_eq!(git(base, "rev-parse refs/heads/topic", OLD), sha);
    drop(lock);
    write_ready_executable(
        base.join(".git/hooks/reference-transaction"),
        r#"#!/bin/sh
if [ "$1" = prepared ] && grep -q 'refs/heads/topic$'; then
    if git switch topic; then exit 1; fi
    printf 'protected' > checkout-probe
fi
"#,
    );
    let out = sweep(base, &["--apply"], CLAIMS);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        fs::read_to_string(base.join("checkout-probe")).unwrap(),
        "protected"
    );
    assert_eq!(git(base, "branch --show-current", OLD), "main");
}

/// Re-read claims between deletions with the creation lock available, and verify the planned tip.
#[test]
fn daily_apply_refreshes_authority_outside_the_creation_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let sha = fixture(base);
    git(base, "branch claim-late", OLD);
    git(base, "branch movable", OLD);
    git(base, "switch -c unpublished", OLD);
    git(base, "commit --allow-empty -m unpublished", OLD);
    let advanced = git(base, "rev-parse HEAD", OLD);
    git(base, "switch main", OLD);
    let claims = r#"
flock -n .git/plangraph-worktree.lock -c true || exit 1
if [ -e claims-read ]; then
    git update-ref refs/heads/movable "$(git rev-parse unpublished)" || exit 1
    printf '%s' '{"paths":[],"branches":["refs/heads/claim-late"]}'
else
    : > claims-read
    printf '%s' '{"paths":[],"branches":[]}'
fi"#;
    let out = sweep(base, &["--apply"], claims);
    assert!(!out.status.success(), "{out:?}");
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(
        report.contains("kept refs/heads/claim-late: claimed"),
        "{report}"
    );
    assert!(
        report.contains("kept refs/heads/movable: Git could not delete the exact ref"),
        "{report}"
    );
    assert_eq!(git(base, "rev-parse refs/heads/claim-late", OLD), sha);
    assert_eq!(git(base, "rev-parse refs/heads/movable", OLD), advanced);
}
