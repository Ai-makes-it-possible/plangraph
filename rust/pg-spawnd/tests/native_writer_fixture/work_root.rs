//! A native writer's checkout lies under the host's one work root, or the run is refused.
#![cfg(target_os = "linux")]

#[path = "../../../test_support/build_host.rs"]
mod build_host;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// A checkout, a bare origin and one work drive, with no real writer CLI in reach.
struct Fixture {
    dir: tempfile::TempDir,
    repo: PathBuf,
    mount: PathBuf,
    bin: PathBuf,
}

/// Run Git on a fixture repository and require success.
fn git(repo: &Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

impl Fixture {
    /// Build the repository the run writes to and the drive admission chooses from.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("demo");
        let remote = root.join("demo.git");
        fs::create_dir(&repo).unwrap();
        git(&root, &["init", "-q", "--bare", remote.to_str().unwrap()]);
        git(&repo, &["init", "-qb", "main"]);
        git(&repo, &["commit", "--allow-empty", "-qm", "base"]);
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(
            &repo,
            &["push", "-q", "origin", "main", "main:refs/heads/alpha-good"],
        );
        let mount = root.join("drive");
        fs::create_dir_all(mount.join("plangraph/worktrees")).unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        for tool in ["git", "sh", "env"] {
            std::os::unix::fs::symlink(Path::new("/usr/bin").join(tool), bin.join(tool)).unwrap();
        }
        for (name, script) in [("mountpoint", "exit 0"), ("codex", "exit 1")] {
            pg_worker_core::executable_test_support::write_executable(
                bin.join(name),
                format!("#!/bin/sh\n{script}\n"),
            );
        }
        Self {
            dir,
            repo,
            mount,
            bin,
        }
    }

    /// Launch the native writer entry point on `mounts` and return its saved record.
    fn launch(&self, id: &str, mounts: &Path) -> serde_json::Value {
        let root = self.dir.path().canonicalize().unwrap();
        let run = root.join("state/runs").join(id);
        fs::create_dir_all(&run).unwrap();
        let record = run.join("record.json");
        let request = run.join("native-request.json");
        fs::write(
            &request,
            serde_json::json!({"record_path": record, "prompt": "brief", "card": {},
                "record": {"repo": self.repo, "run_id": id, "run_kind": "native-codex",
                    "tool_path": self.bin}})
            .to_string(),
        )
        .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
        let build = root.join("build-drive");
        build_host::configure(&mut command, &root.join("host"), "here", Some(&build));
        super::writer_proc::idle(&mut command)
            .arg("native-writer")
            .arg(&request)
            .env("HOME", &root)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("PLANGRAPH_NATIVE_REVIEW_CLI", r#"["/bin/false"]"#)
            .env("PLANGRAPH_WORKTREE_MOUNTS", mounts);
        for name in [
            "PLANGRAPH_WORKTREE_DRIVE_POLICY",
            "PLANGRAPH_WORKTREE_MOUNT_SELECTION",
            "PLANGRAPH_DISK_MIN_FREE_PERCENT",
            "PLANGRAPH_BUILD_DRIVE_POLICY",
            "PLANGRAPH_WORK_COPY_DSN",
        ] {
            command.env_remove(name);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&fs::read(record).unwrap()).unwrap()
    }
}

#[test]
fn native_run_records_project_root_before_creating_checkout() {
    let fixture = Fixture::new();
    let row = fixture.launch("run-workroot0001", &fixture.mount);
    let expected = fixture
        .mount
        .join("plangraph/worktrees/demo/runs/run-workroot0001");
    assert_eq!(row["cwd"], serde_json::json!(expected), "{row}");
    assert!(expected.join(".git").is_file(), "{row}");

    let gone = fixture.dir.path().join("no-such-drive");
    let row = fixture.launch("run-workroot0002", &gone);
    assert_eq!(row["status"], "refused", "{row}");
    assert_eq!(row["exit_code"], 8, "{row}");
    assert!(
        row["reason"].as_str().unwrap().starts_with("disk_low:"),
        "{row}"
    );
    assert!(!gone.exists());
}
