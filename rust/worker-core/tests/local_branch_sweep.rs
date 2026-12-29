#![cfg(target_os = "linux")]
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
    git(base, "rev-parse HEAD", OLD)
}

/// Invoke the same pass as the daily service.
fn sweep(base: &Path) -> Output {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"));
    pg_worker_core::git_test_support::configure(&mut cmd, base);
    let args = "--repo . --root trees --pins pins.json --state state --reap --daily";
    cmd.args(args.split_ascii_whitespace())
        .env("HOST_LINK_ID", "fixture")
        .output()
        .unwrap()
}

#[test]
/// Keep protected names and use the recovery list to restore one removed ref.
fn daily_sweep_keeps_protected_names_and_can_restore_one() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let sha = fixture(base);
    for name in "old alpha beta pinned checked broken-log no-log".split_whitespace() {
        git(base, &format!("branch {name}"), OLD);
    }
    git(base, "push origin old", OLD);
    let now = chrono::Utc::now().to_rfc3339();
    git(base, "branch recent", &now);
    git(base, "worktree add trees/checked checked", OLD);
    fs::write(base.join("state/local-branch-pins.txt"), "pinned\n").unwrap();
    fs::write(base.join(".git/logs/refs/heads/broken-log"), "bad\n").unwrap();
    git(base, "reflog expire --expire=all refs/heads/no-log", OLD);
    git(base, "switch -c unmerged", OLD);
    git(base, "commit --allow-empty -m unmerged", OLD);
    git(base, "switch main", OLD);
    git(base, "pack-refs --all", OLD);

    let state = base.join("state");
    let writable = fs::metadata(&state).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&state, read_only).unwrap();
    let blocked = sweep(base);
    fs::set_permissions(&state, writable).unwrap();
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stdout).contains("total=10 removed=0 stay=10"));

    let out = sweep(base);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("total=10 removed=2 stay=8"));
    let names = "for-each-ref --format=%(refname:short) refs/heads";
    let kept = "alpha\nbeta\nbroken-log\nchecked\nmain\npinned\nrecent\nunmerged";
    assert_eq!(git(base, names, OLD), kept);
    let remote = "--git-dir=origin.git rev-parse refs/heads/old";
    assert_eq!(git(base, remote, OLD), sha);
    assert!(base.join("trees/checked").is_dir());
    let mut files = fs::read_dir(&state).unwrap().flatten();
    let list = files
        .find(|row| row.file_name().to_string_lossy().ends_with(".tsv"))
        .unwrap();
    let saved = fs::read_to_string(list.path()).unwrap();
    let expected = format!("refs/heads/no-log\t{sha}\nrefs/heads/old\t{sha}\n");
    assert_eq!(saved, expected);
    let (reference, commit) = saved.lines().last().unwrap().split_once('\t').unwrap();
    let restore = "git branch -- \"${ref#refs/heads/}\" \"$commit\"";
    assert!(include_str!("../../../docs/pg-reap.md").contains(restore));
    let short = reference.strip_prefix("refs/heads/").unwrap();
    git(base, &format!("branch -- {short} {commit}"), &now);
    assert_eq!(git(base, "rev-parse refs/heads/old", OLD), sha);

    let outbox = state.join("watchdog/outbox");
    assert!(!outbox.exists());
    let unmerged = git(base, "rev-parse unmerged", OLD);
    let refs = base.join(".git/refs/heads");
    for n in 0..4_491 {
        fs::write(refs.join(format!("z-fixture-{n:04}")), &unmerged).unwrap();
    }
    git(base, "branch old-again", OLD);
    let out = sweep(base);
    assert!(out.status.success(), "{out:?}");
    let summary = String::from_utf8_lossy(&out.stdout);
    let counts = "total=4501 removed=1 stay=4500";
    assert!(summary.contains(counts), "{summary}");
    let event = fs::read_dir(outbox).unwrap().flatten().next().unwrap();
    let event: serde_json::Value =
        serde_json::from_reader(fs::File::open(event.path()).unwrap()).unwrap();
    assert_eq!(event["rule"], "local-branch-pressure");
    assert_eq!(event["stay"], 4500);
}
