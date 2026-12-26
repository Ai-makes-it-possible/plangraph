#![cfg(unix)]

#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{self, Command},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn install(target: &str, config: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["install-router-liveness", target])
        .arg(config)
        .output()
        .unwrap()
}

#[test]
fn hourly_router_heartbeat_stays_quiet_and_a_missed_beat_alerts_once() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "router-liveness-{}-{}",
        process::id(),
        now.as_nanos()
    )));
    fs::create_dir(&fixture.0).unwrap();
    let target = format!("fixture-{}", now.as_nanos());
    let config = fixture.0.join("liveness").join("router.toml");
    let result = install(&target, &config);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::metadata(&config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let parsed: toml::Value = fs::read_to_string(&config).unwrap().parse().unwrap();
    assert_eq!(parsed["targets"][0]["name"].as_str(), Some(target.as_str()));

    let stamp = fixture
        .0
        .join(".local/state/router-liveness")
        .join(format!("{target}.json"));
    fs::create_dir_all(stamp.parent().unwrap()).unwrap();
    let bin = fixture.0.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(env!("CARGO_BIN_EXE_plangraph"), bin.join("plangraph")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        bin.join("fleet-name"),
        "#!/bin/sh\n[ \"$1\" = lead ] && echo lead-0042\n",
    );
    let site = fixture.0.join(".config/plangraph");
    fs::create_dir_all(&site).unwrap();
    fs::write(
        site.join("site.toml"),
        "[oversight]\noverseer_role = \"lead\"\n",
    )
    .unwrap();
    let sender = fixture.0.join("code/plangraph/tools/fleet-msg");
    fs::create_dir_all(sender.parent().unwrap()).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        sender,
        "#!/bin/sh\nprintf '%s\\n' \"$2\" >> \"$HOME/deliveries\"\necho 'sent 1f seq=7'\n",
    );

    let tick = |age_min: u64| {
        fs::write(
            &stamp,
            format!("{{\"ts\":{}}}", now.as_secs() - age_min * 60),
        )
        .unwrap();
        let output = test_python::command()
            .arg(root.join("tools/liveness_watchdog.py"))
            .arg("--config")
            .arg(&config)
            .arg("--apply")
            .current_dir(&fixture.0)
            .env("HOME", &fixture.0)
            .env("XDG_CONFIG_HOME", fixture.0.join(".config"))
            .env("XDG_STATE_HOME", fixture.0.join(".local/state"))
            .env_remove("FLEET_MSG_INVENTORY")
            .env(
                "PLANGRAPH_OVERSIGHT_CHECKS",
                fixture.0.join("missing-checks.toml"),
            )
            .env("PLANGRAPH_ENV_FILE", fixture.0.join("empty.env"))
            .env("PLANGRAPH_SITE_CONFIG", site.join("site.toml"))
            .env("FLEET_MSG_SPOOL", fixture.0.join("spool"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    for _hour in 0..6 {
        for age in [0, 10, 20, 30, 40, 50, 55, 60] {
            assert!(tick(age).is_empty(), "healthy heartbeat at age {age}");
        }
    }
    assert!(tick(70).contains(&format!("{target}: alert")));
    for age in [80, 100, 120, 130] {
        assert!(
            !tick(age).contains(&format!("{target}: alert (")),
            "repeated alert at age {age}"
        );
    }
    assert!(tick(0).contains("episode reset"));
    assert!(tick(70).contains(&format!("{target}: alert")));
    let deliveries = fs::read_to_string(fixture.0.join("deliveries")).unwrap();
    assert_eq!(deliveries, "lead-0042\nlead-0042\n");
    let report = Command::new(bin.join("plangraph"))
        .env_clear()
        .env("HOME", &fixture.0)
        .args([
            "oversight",
            "inbox",
            "--role",
            "overseer",
            "--open",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(report.status.success(), "{report:?}");
    let stdout = String::from_utf8(report.stdout).unwrap();
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    let router: Vec<_> = rows
        .iter()
        .filter(|row| row["check"] == "router.liveness")
        .collect();
    assert_eq!(router.len(), 1, "{rows:?}");
    assert_eq!(router[0]["count"], 2);
    assert!(router[0]["summary"]
        .as_str()
        .unwrap()
        .contains("alert: target"));
    assert!(router[0]["owed"].is_null());
}

#[test]
fn installer_rejects_path_components_and_toml_metacharacters() {
    let fixture = tempfile::tempdir().unwrap();
    let config = fixture.path().join("router.toml");
    fs::write(&config, "previous").unwrap();
    for target in ["../different", "..", "a/b", "a\"b", ""] {
        let result = install(target, &config);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("invalid target"));
        assert_eq!(fs::read_to_string(&config).unwrap(), "previous");
    }
}
