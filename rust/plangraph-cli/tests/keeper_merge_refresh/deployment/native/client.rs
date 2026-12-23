//! Exercise the deployed profile launcher without a live Keeper.
use super::{fs, json, test_python, Command, Path, PermissionsExt, Value};
use pg_worker_core::executable_test_support::write_executable;

/// Run the existing profile command against a private offline snapshot.
fn profile(root: &Path, interpreter: &Path) -> Command {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let config_dir = root.join(".config/plangraph");
    fs::create_dir_all(&config_dir).unwrap();
    let token = root.join("token");
    fs::write(&token, "fixture\n").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(config_dir.join("site.toml"), format!(
        "[paths]\ncheckout = {:?}\n[keeper]\npython = {:?}\nurl = \"http://127.0.0.1:1\"\n[keeper.profiles.fixture]\ntoken_file = {:?}\n",
        checkout.to_str().unwrap(), interpreter.to_str().unwrap(), token.to_str().unwrap()
    )).unwrap();
    let snapshot = root.join("snapshot.json");
    fs::write(&snapshot, json!({"items":[
        {"key":"demo:TARGET","project":"demo","title":"Café — vérifier","kind":"lane","state":"done"},
        {"key":"demo:GOAL","project":"demo","title":"Follow-up","kind":"goal","state":"open",
         "depends_on":["demo:TARGET"],"depends_on_deployed":["demo:TARGET"]}
    ]}).to_string()).unwrap();
    let config = root.join("keeper.json");
    fs::write(&config, json!({"snapshot":snapshot}).to_string()).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    for (key, value) in test_python::command().get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    command
        .env("PLANGRAPH_SITE_CONFIG", config_dir.join("site.toml"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .env("PG_CONFIG", config)
        .args(["keeper", "--as", "fixture"]);
    command
}

/// Embedded show can write a Unicode title under a legacy locale.
#[test]
fn native_keeper_client_show_is_utf8_in_c_locale() {
    let root = tempfile::tempdir().unwrap();
    let python = test_python::command();
    let output = profile(root.path(), Path::new(python.get_program()))
        .env("LC_ALL", "C")
        .env("PYTHONUTF8", "0")
        .env("PYTHONCOERCECLOCALE", "0")
        .args(["show", "demo:TARGET"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Café — vérifier"));
}

/// A profile that cannot embed Python still serves legacy reads in the configured process.
#[test]
fn native_keeper_client_read_falls_back_on_incompatible_python() {
    let root = tempfile::tempdir().unwrap();
    let python = root.path().join("fixture-python");
    write_executable(
        &python,
        r#"#!/bin/sh
case "$*" in
  "-m sysconfig") printf '%s\n' "py_version_short = '3.99'" ;;
  "-m plangraph.keeper.cli show demo:TARGET") printf '%s\n' 'fallback show' ;;
  *) exit 3 ;;
esac
"#,
    );
    let output = profile(root.path(), &python)
        .args(["show", "demo:TARGET"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"fallback show\n");
    let warning = String::from_utf8_lossy(&output.stderr);
    assert_eq!(warning.lines().count(), 1, "{warning}");
    assert!(warning.contains("python_version_mismatch"), "{warning}");
}

/// `admin verify` keeps the former way where the interpreter cannot be embedded, and says so.
#[test]
fn native_keeper_client_verify_falls_back_on_incompatible_python() {
    let root = tempfile::tempdir().unwrap();
    let python = root.path().join("fixture-python");
    write_executable(
        &python,
        r#"#!/bin/sh
case "$*" in
  "-m sysconfig") printf '%s\n' "py_version_short = '3.99'" ;;
  "-m plangraph.keeper.cli admin verify") printf '%s\n' 'fallback verify' ;;
  *) exit 3 ;;
esac
"#,
    );
    let output = profile(root.path(), &python)
        .args(["admin", "verify"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"fallback verify\n");
    let warning = String::from_utf8_lossy(&output.stderr);
    assert!(
        warning.contains("does not know the close_reverted event"),
        "{warning}"
    );
}

/// Offline digest and alerts use the same deployed-edge readiness rule.
#[test]
fn native_keeper_client_offline_digest_agrees_with_alerts() {
    let root = tempfile::tempdir().unwrap();
    let python = test_python::command();
    let invoke = |verb| {
        let output = profile(root.path(), Path::new(python.get_program()))
            .args(["--json", verb])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(invoke("alerts")["stalled"], true);
    assert_eq!(invoke("digest")["projects"]["demo"]["stalled"], true);
}
