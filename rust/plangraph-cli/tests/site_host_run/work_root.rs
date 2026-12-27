//! Exercise destination profile selection with isolated host-run work directories.
use super::profile_drives::profile_world;
use super::*;

#[test]
fn a_profiled_host_run_uses_the_managed_work_root() {
    let w = World::new();
    let root = w.dir.path();
    let mount = root.join("drive-a");
    let work = mount.join("project-storage");
    let managed = work.join("plangraph/worktrees/origin/runs");
    fs::create_dir_all(work.join("plangraph/worktrees")).unwrap();
    let profiles = root.join("remote-main/configuration/hosts");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("far.toml"),
        format!(
            "host = \"far\"\n[selection]\nworktree = \"ordered\"\n[[drives]]\npath = {:?}\nroles = [\"worktree\"]\norder = 1\n",
            work.to_str().unwrap()
        ),
    )
    .unwrap();
    let registry = root.join("hosts.json");
    let remote_registry = root.join("remote-hosts.json");
    let mut remote: serde_json::Value =
        serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    remote["self"] = json!("far");
    fs::write(&remote_registry, remote.to_string()).unwrap();
    let remote_site = root.join("remote-site.toml");
    fs::write(
        &remote_site,
        format!(
            "[paths]\nhosts = {:?}\ncheckout = {:?}\n",
            remote_registry.to_str().unwrap(),
            root.join("remote-main").to_str().unwrap()
        ),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("bin/ssh"),
        format!("#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift 2\nexport PLANGRAPH_SITE_CONFIG='{}'\nexec sh -c \"$*\"\n", remote_site.display()),
    );
    pg_worker_core::executable_test_support::write_executable(
        root.join("bin/mountpoint"),
        format!("#!/bin/sh\n[ \"$3\" = '{}' ] || exit 32\n", mount.display()),
    );
    pg_worker_core::executable_test_support::write_executable(
        root.join("bin/df"),
        r#"#!/bin/sh
for dir do :; done
case "$dir" in "$HOME/drive-a/"*) touch "$HOME/duplicate-work-reading" ;; esac
printf 'device 100 10 83886080 1%% /\n'
"#,
    );
    let local = w.local();
    let request = ["--host", "far", local.to_str().unwrap(), "pwd"];
    let out = w.run(&request);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(&format!("{}/host-run-", managed.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains("host-run work root source=host-profile"),
        "{stdout}"
    );
    assert_eq!(fs::read_dir(&managed).unwrap().count(), 0);
    assert!(!root.join("duplicate-work-reading").exists());

    fs::remove_dir_all(&work).unwrap();
    let refused = w.run(&request);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("disk_low"),
        "{refused:?}"
    );
    assert!(!root.join("work").exists());
}

/// An older work-root uses the site fallback and can still attach and detach the checkout.
#[test]
fn a_legacy_work_root_uses_the_site_config() {
    let w = World::new();
    let root = w.dir.path();
    let bin = root.join("bin/plangraph");
    let exe = env!("CARGO_BIN_EXE_plangraph");
    pg_worker_core::executable_test_support::write_executable(
        &bin,
        format!(
            r#"#!/bin/sh
if [ "$1:$2" = work-root:--host-run ]; then
    echo 'plangraph work-root: usage: plangraph work-root --project ID --kind runs' >&2
    exit 2
fi
exec '{exe}' "$@"
"#
        ),
    );
    let out = w.run(&[w.local().to_str().unwrap(), "pwd"]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("host-run work root source=site-config"),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("{}/work/host-run-", root.display())),
        "{stdout}"
    );
    assert_eq!(fs::read_dir(root.join("work")).unwrap().count(), 0);
}

#[test]
fn ordered_build_ignores_the_round_robin_counter_but_round_robin_reports_write_errors() {
    for (rule, success) in [("ordered", true), ("round-robin", false)] {
        let w = profile_world(rule);
        let state = w.dir.path().join("xdg-state/plangraph/host-profile-cursor");
        fs::create_dir_all(state.parent().unwrap()).unwrap();
        fs::write(&state, "the cursor directory is obstructed").unwrap();
        let checkout = w.local();
        let out = w.run(&[checkout.to_str().unwrap(), "true"]);
        assert_eq!(
            out.status.success(),
            success,
            "{rule}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if !success {
            assert!(String::from_utf8_lossy(&out.stderr).contains("drive cursor"));
        }
    }
}
