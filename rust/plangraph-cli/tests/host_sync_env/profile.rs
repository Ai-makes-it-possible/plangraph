use super::*;

/// A profile update changes the drop-ins and restarts just the live unit with stale values.
#[test]
fn profile_rollout_reads_the_restarted_process_environment() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let profile = home.join("profile.toml");
    // Reuse the procfs mount that the rollout already reads for process environments.
    let mount = Path::new("/proc");
    let target = mount.join("plangraph/cargo-target");
    let spec = |order| {
        format!(
            "host = \"fixture\"\nwriter_places = 4\n[[drives]]\npath = {mount:?}\nroles = [\"build\", \"worktree\"]\norder = {order}\nmin_free_gb = 0\n",
        )
    };
    fs::write(&profile, spec(1)).unwrap();
    let mut before = Command::new("cat")
        .env_clear()
        .env("PLANGRAPH_BUILD_MOUNTS", "old")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut after = Command::new("cat")
        .env_clear()
        .env("PLANGRAPH_BUILD_MOUNTS", mount)
        .env("PLANGRAPH_WORKTREE_MOUNTS", mount)
        .env("PLANGRAPH_BUILD_DRIVE_POLICY", "most-free:0")
        .env("PLANGRAPH_WORKTREE_DRIVE_POLICY", "most-free:0")
        .env("PLANGRAPH_CARGO_TARGET_DIR", &target)
        .env("PLANGRAPH_WRITER_PLACES", "4")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let bin = home.join("systemctl");
    pg_worker_core::executable_test_support::write_private_executable(
        bin,
        format!(
            "#!/bin/sh\ncase \"$2\" in\n  show) case \"$5\" in\n    pg-spawnd-serve.service) pid={}; [ ! -f \"$HOME/restarted\" ] || pid={} ;;\n    *) pid=0 ;;\n  esac\n  printf 'LoadState=loaded\\nMainPID=%s\\n' \"$pid\" ;;\n  try-restart) printf '%s\\n' \"$3\" > \"$HOME/restarted\" ;;\n  daemon-reload) ;;\n  *) exit 1 ;;\nesac\n",
            before.id(), after.id()
        ),
    );
    let config = home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("plangraph.env"), b"UNRELATED=keep\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_host-sync"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", home)
        .arg("--install-host-profile")
        .arg(&profile)
        .output()
        .unwrap();
    for child in [&mut before, &mut after] {
        child.stdin.take().unwrap().flush().unwrap();
        child.wait().unwrap();
    }

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(home.join("restarted")).unwrap(),
        "pg-spawnd-serve.service\n"
    );
    let env = fs::read_to_string(config.join("plangraph.env")).unwrap();
    assert!(env.contains("UNRELATED=keep\n"));
    for key in ["PLANGRAPH_BUILD_MOUNTS", "PLANGRAPH_WORKTREE_MOUNTS"] {
        assert!(env.contains(&format!("{key}=\"{}\"\n", mount.display())));
    }
    for key in [
        "PLANGRAPH_BUILD_DRIVE_POLICY",
        "PLANGRAPH_WORKTREE_DRIVE_POLICY",
    ] {
        assert!(env.contains(&format!("{key}=\"most-free:0\"\n")));
    }
    assert!(env.contains(&format!(
        "PLANGRAPH_CARGO_TARGET_DIR=\"{}\"\n",
        target.display()
    )));
    for name in ["pg-spawnd-serve", "pg-feeder", "pg-disk-hygiene"] {
        let drop_in = home.join(format!(
            ".config/systemd/user/{name}.service.d/90-plangraph-host-profile.conf"
        ));
        assert!(fs::read_to_string(drop_in)
            .unwrap()
            .contains("EnvironmentFile=%h/.config/plangraph/host-profile.env"));
    }
}
