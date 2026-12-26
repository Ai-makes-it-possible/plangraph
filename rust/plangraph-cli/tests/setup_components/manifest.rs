//! Validate setup component declarations against the deployment manifest.
use plangraph_cli::deploy_manifest::Manifest;

const DEPLOY: &str = include_str!("../../../../deploy/manifest.toml");

/// Setup shares the deployment parser and rejects undeclared shapes and literals.
#[test]
fn deployment_manifest_rejects_invalid_setup_components() {
    let manifest = Manifest::parse(DEPLOY).unwrap();
    for name in ["linux-packages", "land-app", "keeper-dump-folder"] {
        assert_eq!(manifest.setup_component(name).unwrap().name, name);
    }
    assert!(manifest.setup_component("Land-App").is_none());
    let declaration = r#"
[[setup_component]]
name = "linux-packages"
selector = { platform = "linux", roles = ["all"] }
kind = { type = "package", packages = [{ name = "jq", executable = "jq" }] }
"#;
    assert!(Manifest::parse(declaration).is_ok());
    assert!(Manifest::parse(&format!("{declaration}{declaration}")).is_err());
    for (old, new) in [
        ("linux-packages", "one-time"),
        ("linux-packages", "linux--packages"),
        ("linux-packages", "1-linux-packages"),
        ("linux-packages", "Linux-packages"),
        ("platform = \"linux\"", "platform = \"any\""),
        ("roles = [\"all\"]", "hosts = [\"../coding-vm\"]"),
        ("roles = [\"all\"]", "roles = [\"implement\"]"),
        ("roles = [\"all\"]", "roles = []"),
        ("executable = \"jq\"", "executable = \"/private/file\""),
        ("executable = \"jq\"", "value = \"fixture-value\""),
        ("name = \"jq\"", "name = \"--flag\""),
        ("type = \"package\"", "type = \"command\""),
        (
            "type = \"package\"",
            "type = \"package\", command = \"exec\"",
        ),
    ] {
        let invalid = declaration.replace(old, new);
        assert!(Manifest::parse(&invalid).is_err(), "{invalid}");
    }
    assert!(Manifest::parse(
        r#"[[setup_component]]
name = "land-app"
selector = { platform = "linux", hosts = ["coding-vm"] }
kind = { type = "site-presence", requirements = ["land_app.installation_id"] }
"#,
    )
    .is_err());
    assert!(Manifest::parse(
        r#"[[setup_component]]
name = "keeper-dump-folder"
selector = { platform = "linux", roles = ["keeper"] }
kind = { type = "directory", setting = "PG_KEEPER_BACKUP_DIR", path = "/private/file" }
"#,
    )
    .is_err());
}
