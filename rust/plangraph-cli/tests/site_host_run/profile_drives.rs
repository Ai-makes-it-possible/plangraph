//! Build-drive selection in a host-run.
use super::*;

pub(super) fn profile_world(rule: &str) -> World {
    let w = World::new();
    let p = w.dir.path();
    for name in ["drive-a", "drive-b"] {
        fs::create_dir_all(p.join(name)).unwrap();
    }
    let product = p.join("product");
    fs::create_dir_all(product.join("configuration/hosts")).unwrap();
    fs::write(
        product.join("configuration/hosts/here.toml"),
        format!(
            "host = \"here\"\n[selection]\nbuild = \"{rule}\"\n[[drives]]\npath = \"{a}\"\nroles = [\"build\"]\norder = 1\n[[drives]]\npath = \"{b}\"\nroles = [\"build\"]\norder = 2\nmin_free_gb = 100000\n",
            a = p.join("drive-a").display(),
            b = p.join("drive-b").display(),
        ),
    )
    .unwrap();
    let site = fs::read_to_string(p.join("site.toml")).unwrap();
    fs::write(
        p.join("site.toml"),
        site.replacen(
            "[paths]",
            &format!("[paths]\ncheckout = \"{}\"", product.display()),
            1,
        ),
    )
    .unwrap();
    w
}

#[test]
fn the_profile_rule_picks_the_build_drive_by_free_space_on_the_host() {
    // The second drive demands more room than any disk has, so it is never eligible.
    let w = profile_world("round-robin");
    let local = w.local();
    for _ in 0..2 {
        let out = w.run(&[
            local.to_str().unwrap(),
            "echo $CARGO_TARGET_DIR; echo $PLANGRAPH_CARGO_TARGET_DIR",
        ]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}");
        assert!(
            stdout
                .matches(&format!(
                    "{}/plangraph/cargo-target\n",
                    w.dir.path().join("drive-a").display()
                ))
                .count()
                >= 2,
            "{stdout}"
        );
    }
    let pinned = profile_world("pinned");
    let missing = pinned.dir.path().join("drive-a");
    fs::remove_dir_all(&missing).unwrap();
    let local = pinned.local();
    let out = pinned.run(&[local.to_str().unwrap(), "true"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no build drive with room"));
}

#[test]
fn admission_reuses_the_selected_build_drive_reading() {
    let world = profile_world("pinned");
    let root = world.dir.path();
    fs::create_dir(root.join("work")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("bin/df"),
        r#"#!/bin/sh
for dir do :; done
printf '%s\n' "${dir#"$HOME/"}" >> "$HOME/volume-reads"
printf 'device 100 10 83886080 1%% /\n'
"#,
    );
    let output = world.run(&[world.local().to_str().unwrap(), "true"]);
    assert!(output.status.success(), "{output:?}");
    let reads = fs::read_to_string(root.join("volume-reads")).unwrap();
    for path in ["drive-a", "drive-b", "work"] {
        assert_eq!(
            reads.lines().filter(|read| *read == path).count(),
            1,
            "{reads}"
        );
    }
    assert_eq!(reads.lines().count(), 3, "{reads}");
}
