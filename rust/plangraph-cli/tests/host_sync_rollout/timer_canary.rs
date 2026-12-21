use super::*;

/// The systemd command loads the default policy and waits for the exact canary receipt.
#[test]
fn timer_waits_for_exact_canary_receipt_on_each_follower() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-host-sync.service");
    let command: Vec<_> = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))
        .unwrap()
        .split_whitespace()
        .skip(1)
        .collect();
    assert_eq!(command, ["host-sync", "run"]);

    for host in ["second", "third"] {
        let fixture = Fixture::new();
        fixture.checks(Some("success"));
        fixture.configure(host, "first");
        let policy = fixture.home.join(".config/plangraph/host-sync.json");
        fs::create_dir_all(policy.parent().unwrap()).unwrap();
        fs::rename(&fixture.config, policy).unwrap();
        let fleet = fixture.shared.join("example~fixture");
        fs::create_dir_all(&fleet).unwrap();
        let current = fleet.join(format!("{}.first.good", fixture.tip));
        fs::write(
            fleet.join(format!("{}.first.good", fixture.base)),
            &fixture.base,
        )
        .unwrap();
        for contents in [None, Some(&fixture.base)] {
            if let Some(contents) = contents {
                fs::write(&current, contents).unwrap();
            }
            let output = fixture.command(&command);
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("waiting for the canary receipt"),
                "{output:?}"
            );
            assert_eq!(
                Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
                fixture.base
            );
            assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
        }
        fs::write(&current, &fixture.tip).unwrap();
        let output = fixture.command(&command);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.tip
        );
        assert!(fleet.join(format!("{}.{host}.good", fixture.tip)).is_file());
    }
}
