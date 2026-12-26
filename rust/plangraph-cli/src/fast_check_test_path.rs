//! Narrow the executable search path of test processes in writer fast checks.

pub(super) const MODE_ENV: &str = "PG_FAST_CHECK_CI_PATH";

/// Configure Cargo's Unix test runner while leaving the build process on its normal PATH.
pub(super) fn configure(args: &mut Vec<String>, reduced: bool) {
    if reduced && cfg!(unix) {
        // The fast-check replay keeps the manifest in its original position and
        // copies options up to and including the first package.
        args.splice(
            4..4,
            [
                "--config".into(),
                format!(
                    "target.'cfg(unix)'.runner = '/usr/bin/env -u {MODE_ENV} PATH=/usr/bin:/bin'"
                ),
            ],
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{env, process::Command};

    /// Keep the reduced runner in Cargo's option list, ahead of the libtest delimiter.
    #[test]
    fn reduced_path_is_set_only_for_the_test_runner() {
        let original = [
            "cargo",
            "test",
            "--manifest-path",
            "rust/Cargo.toml",
            "-p",
            "fixture",
            "--",
            "--exact",
            "case",
        ]
        .map(String::from);
        let mut args = original.to_vec();
        configure(&mut args, false);
        assert_eq!(args, original);
        configure(&mut args, true);
        assert_eq!(
            args,
            [
                "cargo",
                "test",
                "--manifest-path",
                "rust/Cargo.toml",
                "--config",
                "target.'cfg(unix)'.runner = '/usr/bin/env -u PG_FAST_CHECK_CI_PATH PATH=/usr/bin:/bin'",
                "-p",
                "fixture",
                "--",
                "--exact",
                "case",
            ]
        );
    }

    /// A program installed on the calling host cannot satisfy a test's PATH lookup.
    #[test]
    fn reduced_runner_exposes_host_only_executable_dependency() {
        let executable = env::current_exe().unwrap();
        let host = executable.parent().unwrap();
        let program = executable.file_name().unwrap().to_str().unwrap();
        let fixture = "PG_TEST_CI_PATH_HOST_DEPENDENCY";
        if env::var_os(fixture).as_deref() == Some(executable.as_os_str()) {
            assert!(
                Command::new(program)
                    .arg("--list")
                    .output()
                    .is_ok_and(|result| result.status.success()),
                "could not run the caller's executable by name"
            );
            return;
        }
        let (_, module) = module_path!().split_once("::").unwrap();
        let test = format!("{module}::reduced_runner_exposes_host_only_executable_dependency");
        let probe = |runner: &[&str]| {
            let mut command = Command::new(runner[0]);
            command
                .env("PATH", host)
                .env(fixture, &executable)
                .args(&runner[1..])
                .arg(&executable)
                .args(["--exact", &test])
                .output()
                .unwrap()
        };
        let ordinary = probe(&["/usr/bin/env"]);
        assert!(ordinary.status.success());
        assert!(String::from_utf8_lossy(&ordinary.stdout).contains("1 passed"));

        let mut args = ["cargo", "test", "--manifest-path", "rust/Cargo.toml"]
            .map(String::from)
            .to_vec();
        configure(&mut args, true);
        let runner: Vec<_> = args[5]
            .strip_prefix("target.'cfg(unix)'.runner = '")
            .unwrap()
            .strip_suffix('\'')
            .unwrap()
            .split_whitespace()
            .collect();
        let missing = probe(&runner);
        assert_eq!(missing.status.code(), Some(101));
        assert!(String::from_utf8_lossy(&missing.stdout)
            .contains("could not run the caller's executable by name"));
    }
}
