use super::{first_cycle::known_good_fixture, manifest_units, unit_regressions::release_units, *};

/// Lifting an explicit hold resumes only timers that host sync disarmed.
#[test]
fn held_timer_resumes_after_its_marker_is_removed() {
    for operator_disabled in [false, true] {
        let fixture = manifest_units::with_units();
        if operator_disabled {
            let timer = fixture.home.join(".config/systemd/user/pg-feeder.timer");
            fs::create_dir_all(timer.parent().unwrap()).unwrap();
            fs::write(timer, "prior timer").unwrap();
        } else {
            assert!(fixture.run().status.success());
        }
        let marker = fixture.home.join(".config/plangraph/observer.off");
        fs::write(&marker, "").unwrap();
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        fs::remove_file(marker).unwrap();
        fs::remove_file(fixture.home.join("commands")).unwrap();
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        let timer = &manifest_units::receipt(&fixture)["units"]["pg-feeder"]["pg-feeder.timer"];
        let commands = fs::read_to_string(fixture.home.join("commands")).unwrap_or_default();
        assert_eq!(timer["enabled"], !operator_disabled, "{timer}");
        assert_eq!(
            commands.contains("start --no-block pg-feeder.timer"),
            !operator_disabled,
            "{commands}"
        );
    }
}

/// Both persistent and runtime masks suppress all writes and starts for the family.
#[test]
fn masked_timer_preserves_its_mask_and_family() {
    for state in ["masked", "masked-runtime"] {
        let fixture = manifest_units::with_units();
        let dir = fixture.home.join(".config/systemd/user");
        fs::create_dir_all(&dir).unwrap();
        let timer = dir.join("pg-feeder.timer");
        if state == "masked" {
            std::os::unix::fs::symlink("/dev/null", &timer).unwrap();
        }
        fs::write(dir.join("pg-feeder.service"), "operator definition").unwrap();
        fs::write(fixture.home.join("initial-enable-state"), state).unwrap();
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        if state == "masked" {
            assert_eq!(fs::read_link(timer).unwrap(), Path::new("/dev/null"));
        } else {
            assert!(!timer.exists());
        }
        assert_eq!(
            fs::read_to_string(dir.join("pg-feeder.service")).unwrap(),
            "operator definition"
        );
        let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
        assert!(
            !commands.contains("start --no-block pg-feeder"),
            "{commands}"
        );
    }
}

/// A dangling marker disarms both families that declare it in the deployment manifest.
#[test]
fn dangling_merge_close_marker_holds_both_timers() {
    let mut fixture = manifest_units::with_units();
    let manifest = super::unit_regressions::publish_manifest_families(
        &mut fixture,
        &["pg-merge-close", "pg-merge-close-continue"],
    );
    std::os::unix::fs::symlink(
        "missing-marker",
        fixture.home.join(".config/plangraph/merge-close.off"),
    )
    .unwrap();
    let run = fixture.run();
    assert!(run.status.success(), "{run:?}");
    let operations = fs::read_to_string(fixture.home.join("commands")).unwrap();
    let receipt = manifest_units::receipt(&fixture);
    for family in manifest.unit {
        let timer = family.installed_enable_unit().unwrap();
        assert!(
            operations.contains(&format!("disable --now {timer}")),
            "{operations}"
        );
        assert_eq!(
            receipt["units"][&family.name][timer]["skipped"],
            "owner_hold"
        );
        assert!(
            !operations.contains(&format!("start --no-block {timer}")),
            "{operations}"
        );
    }
}

/// Changes during compilation are observed before the first activation.
#[test]
fn hold_created_during_build_prevents_activation() {
    let fixture = manifest_units::with_units();
    let cargo = fixture.tools.join("cargo");
    let original = fs::read_to_string(&cargo).unwrap();
    write_executable(
        cargo,
        original.replacen(
            "else\n",
            "else\n  : > \"$HOME/.config/plangraph/observer.off\"\n",
            1,
        ),
    );
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(!fs::read_to_string(fixture.home.join("commands"))
        .unwrap()
        .contains("enable pg-feeder.timer"));
}

/// The scheduled shortcut verifies the receipt for an already activated unit.
#[test]
fn receipted_release_completes_when_a_required_input_disappears() {
    let mut fixture = manifest_units::with_units();
    release_units(
        &mut fixture,
        r#"
[[unit]]
name = "required"
files = ["required.service"]
hosts = ["keeper"]
env_files = ["required.env"]
first_run = "runs"
"#,
        &["required.service"],
    );
    let input = fixture.home.join(".config/plangraph/required.env");
    fs::write(&input, "").unwrap();
    let first = fixture.run();
    assert!(first.status.success(), "{first:?}");
    let log = fixture.home.join("commands");
    fs::remove_file(&log).unwrap();
    fs::remove_file(input).unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains("RELEASE INSTALLED"),
        "{output:?}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("at {} installed ", fixture.tip)),
        "{stdout}"
    );
    let commands = fs::read_to_string(log).unwrap();
    assert!(
        commands
            .lines()
            .any(|line| line == "--user is-enabled required.service"),
        "{commands}"
    );
}

/// A bad marker may never request a revert without unambiguous unit attribution.
#[test]
fn unit_reverts_withhold_incomplete_conflicting_and_mixed_attribution() {
    for (first, second, expected) in [
        (
            "newly-failed-units: detail unavailable",
            "newly-failed-units: detail unavailable",
            "no attributable unit names",
        ),
        (
            "newly-failed-units: units newly failed: ../fixture.service",
            "newly-failed-units: units newly failed: ../fixture.service",
            "invalid failed unit name",
        ),
        (
            "newly-failed-units: units newly failed: fixture.service",
            "newly-failed-units: units newly failed: another.service",
            "different landings",
        ),
        (
            "newly-failed-units: units newly failed: absent.service",
            "newly-failed-units: units newly failed: absent.service",
            "no landed unit file",
        ),
        (
            "binary-health: unavailable",
            "newly-failed-units: units newly failed: another.service",
            "mixed",
        ),
    ] {
        let mut fixture = known_good_fixture();
        release_units(&mut fixture, "# another definition", &["another.service"]);
        let marker = fixture
            .shared
            .join("example~fixture")
            .join(format!("{}.bad", fixture.tip));
        fs::write(marker, format!(
            "first cycle: {first}\nlast receipted release: {}\nsecond cycle: {second}\nlast receipted release: {}",
            fixture.base, fixture.base
        )).unwrap();
        let output = fixture.run();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(!fixture.home.join("requests").exists(), "{stderr}");
        assert!(
            stderr.contains("revert withheld") && stderr.contains(expected),
            "{stderr}"
        );
    }
}

/// An unchanged unit cannot point at its older, already receipted landing.
#[test]
fn unit_revert_stops_at_the_last_receipted_release() {
    let mut fixture = known_good_fixture();
    let installed = fixture.tip.clone();
    release_units(&mut fixture, "# unrelated candidate", &[]);
    let shared = fixture.shared.join("example~fixture");
    fs::write(shared.join(format!("{installed}.first.good")), &installed).unwrap();
    fs::write(shared.join(format!("{}.bad", fixture.tip)), format!(
        "first cycle: newly-failed-units: units newly failed: fixture.service\nlast receipted release: {installed}\nsecond cycle: newly-failed-units: units newly failed: fixture.service\nlast receipted release: {installed}"
    )).unwrap();
    let output = fixture.run();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!fixture.home.join("requests").exists(), "{stderr}");
    assert!(
        stderr.contains("revert withheld") && stderr.contains("no landed unit file"),
        "{stderr}"
    );
}

/// The immutable card can execute its Cargo checks from the repository root.
#[test]
fn host_units_card_checks_use_the_locked_workspace_manifest() {
    let card: Value = serde_json::from_str(include_str!(
        "../../../../docs/specs/HOST-UNITS-ON-CURRENT.card.yaml"
    ))
    .unwrap();
    let checks = card["cards"]["HOST-UNITS-ON-CURRENT"]["check_cmd"]
        .as_str()
        .unwrap();
    for command in checks.split(" && ") {
        assert!(
            command.contains("--manifest-path rust/Cargo.toml"),
            "{command}"
        );
        if !command.starts_with("cargo fmt") {
            assert!(command.contains("--locked"), "{command}");
        }
    }
}
