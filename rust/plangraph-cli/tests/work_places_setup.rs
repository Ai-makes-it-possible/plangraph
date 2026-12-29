#![cfg(target_os = "linux")]

use plangraph_cli::env;
use std::{fs, path::Path, process::Command};

/// The setup CLI projects the site roots once and diagnoses unsafe or missing settings by host.
#[test]
fn work_places_are_installed_from_site_and_operator_values_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let site = home.join("site.toml");
    let settings = home.join(".config/plangraph/hand-writer-reaper.env");
    let writers = home.join("writers");
    let build = home.join("build");
    let blocked = home.join("shared");
    fs::create_dir(&writers).unwrap();
    fs::create_dir(&blocked).unwrap();
    let run = |mode| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .env_clear()
            .env("HOME", home)
            .env("PLANGRAPH_HOST_NAME", "fixture-host")
            .env("PLANGRAPH_SITE_CONFIG", &site);
        if mode == "dry-run" {
            command.args(["setup", "apply", "--component", "work-places", "--dry-run"]);
        } else {
            command.args(["setup", mode, "--component", "work-places"]);
        }
        let output = command.output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };
    let write_site = |target: &Path| {
        fs::write(
            &site,
            format!(
                "[work_places]\nhand_writer_root = {:?}\nbuild_root = {:?}\nmust_not_grow = [{:?}]\n",
                writers, target, blocked
            ),
        )
        .unwrap();
    };
    let (code, rows) = run("check");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("fixture-host") && rows.contains("missing-site-value"),
        "{rows}"
    );
    write_site(&build);
    let (code, rows) = run("dry-run");
    assert_eq!(code, 1, "{rows}");
    assert!(!rows.contains("would-add"), "{rows}");
    let (code, rows) = run("check");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("fixture-host") && rows.contains("missing-directory"),
        "{rows}"
    );
    let denied = blocked.join("build");
    fs::create_dir(&denied).unwrap();
    write_site(&denied);
    let (code, rows) = run("apply");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("fixture-host") && rows.contains("must-not-grow"),
        "{rows}"
    );
    assert!(!settings.exists());

    fs::create_dir(&build).unwrap();
    write_site(&build);
    let config = settings.parent().unwrap();
    fs::create_dir_all(config).unwrap();
    let other = home.join("operator");
    fs::create_dir(&other).unwrap();
    let plangraph = config.join("plangraph.env");
    fs::write(
        &plangraph,
        format!("PLANGRAPH_CARGO_TARGET_DIR={}\n", other.display()),
    )
    .unwrap();
    let (code, rows) = run("apply");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_CARGO_TARGET_DIR operator-value"),
        "{rows}"
    );
    let partial = env::parse(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert!(!partial.contains_key("PLANGRAPH_CARGO_TARGET_DIR"));
    fs::remove_file(&plangraph).unwrap();
    assert_eq!(run("apply").0, 0);
    let original = fs::read_to_string(&settings).unwrap();
    let installed = env::parse(&original).unwrap();
    assert_eq!(
        installed["PLANGRAPH_HAND_WRITER_ROOT"],
        writers.to_str().unwrap()
    );
    assert_eq!(
        installed["PLANGRAPH_HAND_WRITER_ROOTS"],
        writers.to_str().unwrap()
    );
    assert_eq!(
        installed["PLANGRAPH_CARGO_TARGET_DIR"],
        build.to_str().unwrap()
    );
    assert_eq!(run("apply").0, 0);
    assert_eq!(fs::read_to_string(&settings).unwrap(), original);
    assert_eq!(run("check").0, 0);

    let disk_service = config.join("disk-hygiene-service.env");
    fs::write(
        &disk_service,
        format!("PLANGRAPH_HAND_WRITER_ROOTS={}\n", other.display()),
    )
    .unwrap();
    let (code, rows) = run("check");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_HAND_WRITER_ROOTS operator-value"),
        "{rows}"
    );
    fs::remove_file(&disk_service).unwrap();

    let override_text = original.replace(build.to_str().unwrap(), denied.to_str().unwrap());
    fs::write(&settings, &override_text).unwrap();
    let (code, rows) = run("apply");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_CARGO_TARGET_DIR") && rows.contains("kept"),
        "{rows}"
    );
    assert!(rows.contains("must-not-grow"), "{rows}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), override_text);
}
