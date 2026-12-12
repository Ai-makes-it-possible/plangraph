use super::*;
use std::os::unix::process::CommandExt;

/// A transient service's permissive umask must not reach commands run by fast checks.
#[test]
fn fast_checks_uses_the_same_mask_under_group_writable_and_standard_launches() {
    let repo = Repo::new();
    write_executable(
        repo.root.join(DECLARATION),
        "#!/bin/sh\nmask=$(umask)\nprintf 'check mask %s\\n' \"$mask\"\ntest \"$mask\" = 0022\n",
    );
    let base = repo.commit("check umask");
    for mask in [0o002, 0o022] {
        let mut command = repo.command(env!("CARGO_BIN_EXE_plangraph"));
        command.args(["fast-checks", "--base", &base]);
        // SAFETY: umask is async-signal-safe and this runs only in the spawned child.
        unsafe {
            command.pre_exec(move || {
                libc::umask(mask);
                Ok(())
            });
        }
        let output = command.output().unwrap();
        assert_exit(&output, 0);
        assert!(String::from_utf8_lossy(&output.stdout).contains("check mask 0022"));
    }
}
