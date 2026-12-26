use super::{manifest_units, unit_regressions::release_units, *};

/// A persistent mask takes precedence over an owner hold in preview and publication.
#[test]
fn masked_timer_with_owner_marker_preserves_family_and_activation() {
    let fixture = manifest_units::with_units();
    fs::write(fixture.home.join(".config/plangraph/observer.off"), "").unwrap();
    let dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    let timer = dir.join("pg-feeder.timer");
    std::os::unix::fs::symlink("/dev/null", &timer).unwrap();
    let service = dir.join("pg-feeder.service");
    fs::write(&service, "operator definition").unwrap();
    let enabled = fixture.home.join("enabled");
    let active = fixture.home.join("active");
    fs::write(&enabled, "").unwrap();
    fs::write(&active, "").unwrap();

    let preview = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(preview.status.success(), "{preview:?}");
    let preview = String::from_utf8_lossy(&preview.stdout);
    assert!(preview.contains("skip pg-feeder: masked"), "{preview}");
    assert!(
        !preview.contains("disable --now pg-feeder.timer"),
        "{preview}"
    );

    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_link(timer).unwrap(), Path::new("/dev/null"));
    assert_eq!(fs::read_to_string(service).unwrap(), "operator definition");
    assert!(enabled.exists() && active.exists());
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        !commands.lines().any(|line| {
            line.contains("pg-feeder")
                && matches!(
                    line.split_whitespace().nth(1),
                    Some("disable" | "enable" | "start" | "stop")
                )
        }),
        "{commands}"
    );
    let receipt = manifest_units::receipt(&fixture);
    for member in ["pg-feeder.timer", "pg-feeder.service"] {
        let record = &receipt["units"]["pg-feeder"][member];
        assert_eq!(record["skipped"], "masked");
        assert_eq!(record["installed"], false);
        assert_eq!(record["enabled"], false);
    }
}

/// A template timer mask protects both template files.
#[test]
fn masked_template_timers_preserve_their_families() {
    let mut fixture = manifest_units::with_units();
    release_units(
        &mut fixture,
        r#"
[[unit]]
name = "liveness-watchdog"
files = ["liveness-watchdog@.service", "liveness-watchdog@.timer"]
hosts = ["all"]
first_run = "run an instance"

[[unit]]
name = "pg-host-ssh-link"
files = ["pg-host-ssh-link@.service", "pg-host-ssh-link@.timer"]
enable = "pg-host-ssh-link@.timer"
hosts = ["keeper"]
first_run = "run an instance"
"#,
        &[
            "liveness-watchdog@.service",
            "liveness-watchdog@.timer",
            "pg-host-ssh-link@.service",
            "pg-host-ssh-link@.timer",
        ],
    );
    let dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    for family in ["liveness-watchdog", "pg-host-ssh-link"] {
        std::os::unix::fs::symlink("/dev/null", dir.join(format!("{family}@.timer"))).unwrap();
        fs::write(
            dir.join(format!("{family}@.service")),
            "operator definition",
        )
        .unwrap();
    }
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let receipt = manifest_units::receipt(&fixture);
    for family in ["liveness-watchdog", "pg-host-ssh-link"] {
        let timer = format!("{family}@.timer");
        let service = format!("{family}@.service");
        assert_eq!(
            fs::read_link(dir.join(&timer)).ok().as_deref(),
            Some(Path::new("/dev/null"))
        );
        assert_eq!(
            fs::read_to_string(dir.join(&service)).unwrap(),
            "operator definition"
        );
        for member in [timer, service] {
            assert_eq!(receipt["units"][family][&member]["skipped"], "masked");
        }
    }
}

/// Readback preserves an explicit request even if role and mask prevent publication.
#[test]
fn masked_explicit_copy_reads_back_on_a_role_skipped_family() {
    let fixture = manifest_units::with_units();
    fs::write(fixture.home.join(".config/plangraph/host-roles"), "worker").unwrap();
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["units"] = json!(["pg-feeder.service"]);
    fs::write(&fixture.config, config.to_string()).unwrap();
    let dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink("/dev/null", dir.join("pg-feeder.timer")).unwrap();
    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
    let receipt = manifest_units::receipt(&fixture);
    let family = &receipt["units"]["pg-feeder"];
    assert_eq!(family["pg-feeder.service"]["installed"], false);
    assert_eq!(family["pg-feeder.service"]["skipped"], "masked");
    assert_eq!(family["pg-feeder.timer"]["skipped"], "role_not_applicable");
    assert!(!dir.join("pg-feeder.service").exists());
}

/// Owner holds disarm runtime links and restore their original enablement when lifted.
#[test]
fn runtime_timer_hold_disables_and_resumes_the_runtime_link() {
    let fixture = manifest_units::with_units();
    let systemctl = fixture.tools.join("systemctl");
    let original = fs::read_to_string(&systemctl).unwrap();
    let temporary_link_model = original.replacen(
        "case \"$2\" in\n  enable)",
        r#"if [ "$2" = disable ] && [ -f "$HOME/initial-enable-state" ] &&
    [ "$(cat "$HOME/initial-enable-state")" = enabled-runtime ] &&
    [ "$4" != --runtime ]; then
    /usr/bin/rm -f "$HOME/active"
    exit 0
fi
if [ "$2" = enable ] && [ "$3" = --runtime ]; then
    printf 'enabled-runtime\n' > "$HOME/initial-enable-state"
    exit 0
fi
case "$2" in
  enable)"#,
        1,
    );
    assert_ne!(temporary_link_model, original);
    write_executable(systemctl, temporary_link_model);
    let state = fixture.home.join("initial-enable-state");
    fs::write(&state, "enabled-runtime\n").unwrap();
    fs::write(fixture.home.join("active"), "").unwrap();
    let marker = fixture.home.join(".config/plangraph/observer.off");
    fs::write(&marker, "").unwrap();
    let held = fixture.run();
    assert!(held.status.success(), "{held:?}");
    assert!(!state.exists());
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        commands.contains("disable --now --runtime pg-feeder.timer"),
        "{commands}"
    );
    fs::remove_file(marker).unwrap();
    let resumed = fixture.run();
    assert!(resumed.status.success(), "{resumed:?}");
    assert!(!fixture
        .home
        .join(".local/state/plangraph/unit-holds/pg-feeder.timer")
        .exists());
    assert_eq!(fs::read_to_string(state).unwrap(), "enabled-runtime\n");
    assert_eq!(
        manifest_units::receipt(&fixture)["units"]["pg-feeder"]["pg-feeder.timer"]["enabled"],
        true
    );
}

/// Readback reports known companion timer states and rejects an unknown state.
#[test]
fn companion_timer_resume_reconciles_the_receipt() {
    for (before_resume, expected) in [("disabled", "enabled"), ("static", "static")] {
        let mut fixture = manifest_units::with_units();
        release_units(
            &mut fixture,
            r#"
[[unit]]
name = "paired"
files = ["paired.service", "paired.timer"]
enable = "paired.service"
hosts = ["keeper"]
hold_file = "paired.off"
first_run = "runs"
"#,
            &["paired.service", "paired.timer"],
        );
        let systemctl = fixture.tools.join("systemctl");
        let original = fs::read_to_string(&systemctl).unwrap();
        let paired_timer = r#"case "$*" in
  *paired.timer*)
    case "$2" in
      is-enabled) cat "$HOME/paired-mode"; exit 0 ;;
      is-active) printf 'inactive\n'; exit 3 ;;
      disable) printf 'disabled\n' > "$HOME/paired-mode" ;;
      enable) printf 'enabled\n' > "$HOME/paired-mode" ;;
    esac
    exit 0 ;;
esac"#;
        write_executable(
            systemctl,
            original.replacen(
                "case \"$*\" in",
                &format!("{paired_timer}\ncase \"$*\" in"),
                1,
            ),
        );
        let mode = fixture.home.join("paired-mode");
        fs::write(&mode, "enabled\n").unwrap();
        let marker = fixture.home.join(".config/plangraph/paired.off");
        fs::write(&marker, "").unwrap();
        let held = fixture.run();
        assert!(held.status.success(), "{held:?}");
        fs::write(&mode, format!("{before_resume}\n")).unwrap();
        fs::remove_file(marker).unwrap();
        let resumed = fixture.run();
        assert!(resumed.status.success(), "{resumed:?}");
        assert!(!fixture
            .home
            .join(".local/state/plangraph/unit-holds/paired.timer")
            .exists());
        assert_eq!(fs::read_to_string(&mode).unwrap().trim(), expected);
        let receipt = manifest_units::receipt(&fixture);
        let timer = &receipt["units"]["paired"]["paired.timer"];
        assert_eq!(timer["enabled"], expected == "enabled", "{timer}");
        if expected == "static" {
            assert_eq!(timer["skipped"], "static");
        }
        fs::write(&mode, "bad\n").unwrap();
        let readback = fixture.command(&[
            "host-sync",
            "--check-release",
            fixture.repo.to_str().unwrap(),
            &fixture.tip,
        ]);
        assert!(!readback.status.success(), "{readback:?}");
        assert!(
            String::from_utf8_lossy(&readback.stderr)
                .contains("paired.timer: cannot determine enablement from \"bad\""),
            "{readback:?}"
        );
    }
}

/// A corrupt hold record withholds only its family.
#[test]
fn invalid_timer_hold_record_withholds_only_its_family() {
    let fixture = manifest_units::with_units();
    let holds = fixture.home.join(".local/state/plangraph/unit-holds");
    fs::create_dir_all(&holds).unwrap();
    let hold = holds.join("pg-feeder.timer");
    fs::write(&hold, "invalid").unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(fixture.home.join(".local/bin/fixture-bin").is_file());
    let receipt = manifest_units::receipt(&fixture);
    let timer = &receipt["units"]["pg-feeder"]["pg-feeder.timer"];
    assert_eq!(
        timer["skipped"],
        "invalid host-sync hold state for pg-feeder.timer"
    );
    assert_eq!(fs::read_to_string(hold).unwrap(), "invalid");
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(!commands.contains("enable pg-feeder.timer"), "{commands}");
}

#[path = "full_ci.rs"]
mod full_ci;
