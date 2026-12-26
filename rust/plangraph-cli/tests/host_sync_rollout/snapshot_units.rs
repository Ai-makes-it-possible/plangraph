use super::{manifest_units, unit_regressions::publish_manifest_families, *};
use std::os::unix::fs::PermissionsExt;

/// The snapshot timer and its CLI are shipped by the same release.
#[test]
fn release_metadata_includes_the_og_memory_snapshot_cli() {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let memory = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "og-memory")
        .unwrap();
    let mut fixture = Fixture::new();
    publish_manifest_families(&mut fixture, &["og-memory-copy"]);
    let config = fixture.home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let credential = config.join("reader-credential");
    fs::write(&credential, "fixture reader").unwrap();
    fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        config.join("og-memory.env"),
        format!(
        "OG_MEMORY_BASE_URL=https://example.invalid/graphs/plangraph/\nOG_MEMORY_TOKEN_FILE={}\n",
        credential.display(),
    ),
    )
    .unwrap();
    fs::write(
        fixture.home.join("metadata.json"),
        json!({"packages":[memory, {"name":"controller",
            "metadata":{"plangraph":{"host-binaries":["plangraph","pg-spawnd"]}},
            "targets":[{"name":"plangraph","kind":["bin"]},{"name":"pg-spawnd","kind":["bin"]}]}]})
        .to_string(),
    )
    .unwrap();
    write_executable(
        fixture.home.join("snapshot-cli"),
        "#!/bin/sh\n[ \"$*\" = \"snapshot-pull --dry-run\" ]\n",
    );
    write_executable(
        fixture.tools.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  cat "$HOME/metadata.json"
else
  mkdir -p "$CARGO_TARGET_DIR/release"
  mv "$HOME/snapshot-cli" "$CARGO_TARGET_DIR/release/og-memory"
  /usr/bin/cp "$HOME/controller-release/plangraph" "$HOME/controller-release/pg-spawnd" "$CARGO_TARGET_DIR/release/"
fi
"#,
    );
    manifest_units::write_systemctl(&fixture);
    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
    let receipt = manifest_units::receipt(&fixture);
    assert!(receipt["binaries"]["og-memory"].is_string(), "{receipt}");
    assert_eq!(
        receipt["units"]["og-memory-copy"]["og-memory-copy.timer"]["enabled"],
        true
    );
}

#[test]
fn snapshot_preflight_withholds_empty_reader_token() {
    assert_snapshot_token_withheld("", fs::Permissions::from_mode(0o600));
}

#[test]
fn snapshot_preflight_withholds_public_reader_token() {
    assert_snapshot_token_withheld("fixture reader", fs::Permissions::from_mode(0o644));
}

/// An invalid reader credential withholds the timer without refusing the release.
fn assert_snapshot_token_withheld(contents: &str, permissions: fs::Permissions) {
    let mut fixture = manifest_units::with_units();
    publish_manifest_families(&mut fixture, &["og-memory-copy"]);
    let config = fixture.home.join(".config/plangraph");
    let credential = config.join("reader-credential");
    fs::write(&credential, contents).unwrap();
    fs::set_permissions(&credential, permissions).unwrap();
    fs::write(
        config.join("og-memory.env"),
        format!(
            "OG_MEMORY_BASE_URL=https://example.invalid/graphs/plangraph\nOG_MEMORY_TOKEN_FILE={}\n",
            credential.display()
        ),
    )
    .unwrap();
    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
    let receipt = manifest_units::receipt(&fixture);
    let timer = &receipt["units"]["og-memory-copy"]["og-memory-copy.timer"];
    assert_eq!(timer["installed"], false, "{timer}");
    assert_eq!(timer["enabled"], false, "{timer}");
    assert_eq!(
        timer["skipped"],
        "missing site inputs: OG_MEMORY_TOKEN_FILE"
    );
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        !commands.contains("start --no-block og-memory-copy.timer"),
        "{commands}"
    );
}
