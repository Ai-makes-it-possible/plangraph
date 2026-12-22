//! Drive the composite's own step: the shared helper runs only when it matches the helper job's digest.
use super::one_build::{bash, script};
use super::{load, root, step_named, workflow};

/// The helper directory of one run, its digest from the helper job's own step, and a record of what ran.
struct Helper {
    dir: tempfile::TempDir,
    sha256: String,
}

impl Helper {
    fn new(tree: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("fleet-helper");
        std::fs::create_dir(&files).unwrap();
        for name in ["pg-spawnd", "plangraph", "pg-policy"] {
            std::fs::write(files.join(name), "#!/bin/sh\necho ran >> \"$MARK\"\n").unwrap();
        }
        std::fs::write(files.join("libpg_spawnd.so"), "library").unwrap();
        let (resolved, head, stderr) = bash("git rev-parse 'HEAD^{tree}'", &root(), &[]);
        assert!(resolved && !head.trim().is_empty(), "{stderr}");
        std::fs::write(files.join("tree"), tree.unwrap_or(&head)).unwrap();
        let wf = workflow();
        let sum = step_named(&wf["jobs"]["helper"], "State the SHA-256 of the helper").unwrap();
        let output = dir.path().join("output");
        let (stated, _, stderr) = bash(
            script(sum),
            dir.path(),
            &[
                ("RUNNER_TEMP", dir.path().to_str().unwrap()),
                ("GITHUB_OUTPUT", output.to_str().unwrap()),
            ],
        );
        assert!(stated, "{stderr}");
        let line = std::fs::read_to_string(output).unwrap();
        let sha256 = line.trim().strip_prefix("sha256=").unwrap().to_owned();
        Self { dir, sha256 }
    }

    /// Run the composite's own step; report success and whether any helper file was executed.
    fn take(&self, sha256: &str) -> (bool, bool) {
        let action = load(".github/actions/fleet-helper/action.yml");
        let take = step_named(&action["runs"], "Take the shared helper").unwrap();
        assert_eq!(take["if"], "inputs.shared == 'true'");
        assert_eq!(take["env"]["SHA256"], "${{ inputs.sha256 }}");
        assert!(take["continue-on-error"].is_null());
        let mark = self.dir.path().join("mark");
        let _ = std::fs::remove_file(&mark);
        let (passed, _, _) = bash(
            take["run"].as_str().unwrap(),
            &root(),
            &[
                ("RUNNER_TEMP", self.dir.path().to_str().unwrap()),
                ("MARK", mark.to_str().unwrap()),
                ("SHA256", sha256),
            ],
        );
        (passed, mark.exists())
    }
}

#[test]
fn a_shared_helper_runs_only_when_it_is_the_one_the_helper_job_stated() {
    let good = Helper::new(None);
    assert_eq!(good.take(&good.sha256), (true, true));
    assert_eq!(good.take(&"0".repeat(64)), (false, false), "another digest");
    assert_eq!(good.take(""), (false, false), "no digest");
    let files = good.dir.path().join("fleet-helper");
    std::fs::write(files.join("git"), "#!/bin/sh\n").unwrap();
    assert_eq!(good.take(&good.sha256), (false, false), "an added file");
    std::fs::remove_file(files.join("git")).unwrap();
    std::os::unix::fs::symlink("/usr/bin/true", files.join("git")).unwrap();
    assert_eq!(good.take(&good.sha256), (false, false), "an added link");
    std::fs::remove_file(files.join("git")).unwrap();
    std::fs::write(
        files.join("plangraph"),
        "#!/bin/sh\necho ran >> \"$MARK\"\n:\n",
    )
    .unwrap();
    assert_eq!(good.take(&good.sha256), (false, false), "a changed binary");
    std::fs::remove_dir_all(&files).unwrap();
    assert_eq!(good.take(&good.sha256), (false, false), "no artifact");
    let other = Helper::new(Some("0000000000000000000000000000000000000000\n"));
    assert_eq!(other.take(&other.sha256), (false, false), "another tree");
}

#[test]
fn a_producer_that_cannot_read_its_files_states_no_digest() {
    let wf = workflow();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("fleet-helper")).unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    // A listing that fails after its first name leaves a shorter list behind, which still hashes.
    pg_worker_core::executable_test_support::write_ready_script(
        &bin,
        "find",
        "#!/bin/sh\nprintf './tree\\0'\nexit 1\n",
    );
    std::fs::write(dir.path().join("fleet-helper/tree"), "tree").unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let output = dir.path().join("output");
    let empty = dir.path().join("empty");
    for (job, name, temp) in [
        ("helper", "State the SHA-256 of the helper", dir.path()),
        (
            "postgres-fixtures",
            "State the SHA-256 of the fixtures",
            empty.as_path(),
        ),
        (
            "rust",
            "State the SHA-256 of the test archive",
            empty.as_path(),
        ),
    ] {
        std::fs::write(&output, "").unwrap();
        let step = step_named(&wf["jobs"][job], name).unwrap();
        let shell = step["shell"]
            .as_str()
            .or_else(|| wf["jobs"][job]["defaults"]["run"]["shell"].as_str())
            .or_else(|| wf["defaults"]["run"]["shell"].as_str());
        // Actions runs `shell: bash` with pipefail, and a step that names no shell with `-e` only.
        let options = match shell {
            Some("bash") => "set -eo pipefail",
            None => "set -e",
            other => panic!("{job}: shell {other:?}"),
        };
        let script = format!("{options}\n{}", script(step));
        let (passed, _, _) = bash(
            &script,
            dir.path(),
            &[
                ("PATH", path.as_str()),
                ("RUNNER_TEMP", temp.to_str().unwrap()),
                ("GITHUB_OUTPUT", output.to_str().unwrap()),
            ],
        );
        assert!(!passed, "{job}");
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "", "{job}");
    }
}
