use super::*;
use std::path::PathBuf;
use std::process::Child;

pub(super) struct Fixture {
    root: PathBuf,
    previous: Child,
    digest: String,
}

impl Fixture {
    /// Start one executable and replace its installed path with a different build.
    pub(super) fn new(root: &Path) -> Self {
        let program = root.join(".local/bin/plangraph");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        write_executable(&program, fs::read("/usr/bin/sleep").unwrap());
        let digest = pg_worker_core::host_command::output(
            Command::new("sha256sum").arg(&program),
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        let digest = String::from_utf8(digest)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        let previous = Command::new(&program).arg("60").spawn().unwrap();
        fs::write(root.join("native-pid"), previous.id().to_string()).unwrap();
        let mut candidate = fs::read(&program).unwrap();
        candidate.extend_from_slice(b"fixture candidate build");
        fs::remove_file(&program).unwrap();
        write_executable(program, candidate);
        Self {
            root: root.into(),
            previous,
            digest,
        }
    }

    /// Hash the executable of the process the manager actually started after rollback.
    pub(super) fn assert_restored(&self) {
        let pid = fs::read_to_string(self.root.join("native-pid")).unwrap();
        assert_ne!(pid.trim(), self.previous.id().to_string());
        let executable = format!("/proc/{}/exe", pid.trim());
        let output = Command::new("sha256sum").arg(executable).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .next(),
            Some(self.digest.as_str())
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(pid) = fs::read_to_string(self.root.join("native-pid")) {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
        let _ = self.previous.wait();
    }
}

/// A failed native smoke test starts the original image even though the old file was deleted.
#[test]
fn keeper_deploy_rolls_back_to_the_previous_native_digest() {
    deploy(ResultMode::NativeSmokeFailure);
}
