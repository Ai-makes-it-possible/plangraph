//! Retired units leave a host without a failed state.
use super::manifest_units::with_units;
use super::*;

/// Release sync stops and disarms a retired timer already installed on a host.
#[test]
fn release_disarms_installed_retired_landing_timer() {
    let fixture = with_units();
    let dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    for suffix in ["service", "timer"] {
        fs::write(dir.join(format!("pg-land-train-tick.{suffix}")), "retired").unwrap();
    }
    for marker in ["retired-enabled", "retired-active", "retired-installed"] {
        fs::write(fixture.home.join(marker), "").unwrap();
    }
    fs::write(
        fixture.home.join("failed-units"),
        "pg-gone.service not-found failed failed pg-gone.service\n\
         pg-land-train-tick.service loaded failed failed Retired\n\
         pg-kept.service loaded failed failed Kept\n\
         other.service not-found failed failed other.service\n",
    )
    .unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        commands.contains("disable --now pg-land-train-tick.timer\n"),
        "{commands}"
    );
    assert!(!fixture.home.join("retired-enabled").exists());
    assert!(!fixture.home.join("retired-active").exists());
    // A removed unit keeps no failed state; a unit that still has its file does.
    for unit in ["pg-gone", "pg-land-train-tick"] {
        assert!(
            commands.contains(&format!("reset-failed {unit}.service\n")),
            "{commands}"
        );
    }
    assert!(!commands.contains("reset-failed pg-kept"), "{commands}");
    assert!(!commands.contains("reset-failed other"), "{commands}");
}

/// A release that cannot clear, or cannot list, a removed unit's failed state reports failure.
#[test]
fn release_fails_while_a_removed_unit_may_stay_failed() {
    for broken in ["listing-broken", "reset-broken", "state-broken"] {
        let fixture = with_units();
        let dir = fixture.home.join(".config/systemd/user");
        fs::create_dir_all(&dir).unwrap();
        let retired = dir.join("pg-land-train-tick.service");
        fs::write(&retired, "retired").unwrap();
        fs::write(fixture.home.join(broken), "").unwrap();
        fs::write(
            fixture.home.join("failed-units"),
            "pg-gone.service not-found failed failed pg-gone.service\n\
             pg-land-train-tick.service loaded failed failed Retired\n",
        )
        .unwrap();
        let output = fixture.run();
        assert!(!output.status.success(), "{broken}: {output:?}");
        // A retired file stays until its state is read and cleared, so a retry finds it again.
        assert_eq!(retired.exists(), broken != "listing-broken", "{broken}");
    }
}

/// A retired service on its way up or down is stopped like an active one, and every state
/// systemd documents allows the removal; an answer outside them keeps the file.
#[test]
fn release_removes_a_retired_service_in_every_documented_state() {
    for (active, stated, removed) in [
        ("activating", "activating", true),
        ("reloading", "reloading", true),
        ("deactivating", "deactivating", true),
        ("maintenance", "maintenance", true),
        ("active", "gibberish", false),
    ] {
        let fixture = with_units();
        let dir = fixture.home.join(".config/systemd/user");
        fs::create_dir_all(&dir).unwrap();
        let retired = dir.join("pg-land-train-tick.service");
        fs::write(&retired, "retired").unwrap();
        fs::write(fixture.home.join("retired-active"), active).unwrap();
        fs::write(fixture.home.join("retired-state"), format!("{stated}\n")).unwrap();
        let output = fixture.run();
        assert_eq!(output.status.success(), removed, "{active}: {output:?}");
        assert_eq!(retired.exists(), !removed, "{active} {stated}");
        let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
        assert_eq!(
            commands.contains("stop pg-land-train-tick.service\n"),
            active != "maintenance",
            "{active}: {commands}"
        );
    }
}
