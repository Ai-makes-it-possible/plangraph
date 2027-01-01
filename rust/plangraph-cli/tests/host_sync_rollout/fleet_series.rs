use super::*;

/// Worker, WSL and keeper releases enable the sampler through its deployed unit row.
#[test]
fn release_enables_the_fleet_sampler_from_its_unit_row() {
    let deploy = include_str!("../../../../deploy/manifest.toml");
    let family = deploy
        .split("\n[[")
        .find(|row| row.starts_with("unit]]\nname = \"pg-fleet-series\"\n"))
        .expect("fleet sampler unit row");
    assert!(plangraph_cli::deploy_manifest::Manifest::parse(deploy)
        .unwrap()
        .setup_component("pg-fleet-series")
        .is_none());
    let units = [
        (
            "pg-fleet-series.service",
            include_str!("../../../../deploy/systemd/pg-fleet-series.service"),
        ),
        (
            "pg-fleet-series.timer",
            include_str!("../../../../deploy/systemd/pg-fleet-series.timer"),
        ),
    ];
    for role in ["worker", "wsl", "keeper"] {
        let fixture = deploy_units("systemd", role, &format!("[[{family}"), &units);
        let output = fixture.run();
        assert!(output.status.success(), "{role}: {output:?}");
        let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
        assert!(
            commands.contains("--user enable pg-fleet-series.timer\n"),
            "{role}: {commands}"
        );
        assert_eq!(
            receipt(&fixture)["units"]["pg-fleet-series"]["pg-fleet-series.timer"]["enabled"],
            true
        );
    }
}
