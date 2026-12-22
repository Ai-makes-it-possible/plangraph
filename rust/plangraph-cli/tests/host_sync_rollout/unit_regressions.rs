use super::{manifest_units, *};

/// Refuse an unresolved or unreadable role map before publishing the release binaries.
#[test]
fn missing_or_malformed_roles_refuse_before_replacing_binaries() {
    for malformed in [false, true] {
        let fixture = manifest_units::with_units();
        let config = fixture.home.join(".config/plangraph");
        fs::remove_file(config.join("host-roles")).unwrap();
        if malformed {
            fs::write(config.join("hosts.json"), "not valid JSON").unwrap();
        }
        Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
        let result = fixture.command(&[
            "host-sync",
            "--install-release",
            fixture.repo.to_str().unwrap(),
        ]);
        assert!(!result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(if malformed {
                "hosts.json"
            } else {
                "host roles are unknown"
            }),
            "{result:?}"
        );
        assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
    }
}

/// Publish extra candidate rows while retaining the host's current checkout.
pub(super) fn release_units(fixture: &mut Fixture, rows: &str, files: &[&str]) {
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let manifest = fixture.repo.join("deploy/manifest.toml");
    let old = fs::read_to_string(&manifest).unwrap();
    fs::write(manifest, format!("{old}\n{rows}")).unwrap();
    for file in files {
        fs::write(fixture.repo.join("deploy/systemd").join(file), "[Unit]\n").unwrap();
    }
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "additional fixture units",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
}

/// An unresolved role map keeps the current release without entering rollback.
#[test]
fn unknown_roles_refuse_before_rollout_mutation() {
    let mut fixture = super::hooks::candidate("fixture-bin");
    manifest_units::write_systemctl(&fixture);
    release_units(
        &mut fixture,
        r#"
[[unit]]
name = "fixture"
files = ["fixture.service"]
hosts = ["keeper"]
first_run = "observer runs"
"#,
        &["fixture.service"],
    );
    let output = fixture.run();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(error.contains("host roles are unknown"), "{error}");
    assert!(error.contains("PG_HOST_ROLES"), "{error}");
    assert!(!error.contains("rollback"), "{error}");
    assert!(!fixture.home.join("commands").exists());
    assert!(!fixture.home.join(super::hooks::PATH).exists());
    assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
}

/// Rolling back a published replacement returns the original symlink itself.
#[test]
fn rollback_restores_original_unit_symlink() {
    let fixture = manifest_units::with_units();
    let unit = fixture.home.join(".config/systemd/user/pg-feeder.service");
    fs::create_dir_all(unit.parent().unwrap()).unwrap();
    let old = Path::new("operator-unit.service");
    std::os::unix::fs::symlink(old, &unit).unwrap();
    fs::write(fixture.home.join("broken"), "").unwrap();
    let output = fixture.run();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("dry-run-spawn"),
        "{output:?}"
    );
    assert_eq!(fs::read_link(unit).unwrap(), old);
}

/// A disabled installed timer or its owner marker suppresses service activation.
#[test]
fn held_merge_close_timer_never_enables_or_starts_its_service() {
    for marker in [false, true] {
        let mut fixture = manifest_units::with_units();
        release_units(
            &mut fixture,
            r#"
[[unit]]
name = "pg-merge-close"
files = ["pg-merge-close.service", "pg-merge-close.timer"]
enable = "pg-merge-close.service"
hosts = ["keeper"]
hold_file = "merge-close.off"
first_run = "reports the merge scan"
"#,
            &["pg-merge-close.service", "pg-merge-close.timer"],
        );
        if marker {
            fs::write(fixture.home.join(".config/plangraph/merge-close.off"), "").unwrap();
        } else {
            let dir = fixture.home.join(".config/systemd/user");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("pg-merge-close.timer"), "installed").unwrap();
        }
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
        assert!(
            !commands.contains("enable pg-merge-close.service"),
            "{commands}"
        );
        assert!(
            !commands.contains("start --no-block pg-merge-close.service"),
            "{commands}"
        );
        assert_eq!(
            manifest_units::receipt(&fixture)["units"]["pg-merge-close"]["pg-merge-close.service"]
                ["skipped"],
            "owner_hold"
        );
    }
}

/// Missing inputs withhold just the affected families and allow later reconciliation.
#[test]
fn missing_site_inputs_skip_families_without_refusing_release() {
    let mut fixture = manifest_units::with_units();
    release_units(
        &mut fixture,
        r#"
[[unit]]
name = "required-a"
files = ["required-a.service"]
hosts = ["all"]
env_files = ["a.env"]
first_run = "runs"

[[unit]]
name = "required-b"
files = ["required-b.service"]
hosts = ["all"]
env_files = ["b.env"]
first_run = "runs"
"#,
        &["required-a.service", "required-b.service"],
    );
    let output = fixture.run();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
    assert!(fixture.home.join(".local/bin/fixture-bin").is_file());
    let receipt = manifest_units::receipt(&fixture);
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    for (family, input) in [("required-a", "a.env"), ("required-b", "b.env")] {
        let service = format!("{family}.service");
        let unit = &receipt["units"][family][&service];
        assert_eq!(unit["installed"], false, "{receipt}");
        assert_eq!(unit["enabled"], false, "{receipt}");
        assert_eq!(unit["skipped"], format!("missing site inputs: {input}"));
        assert!(
            !commands.lines().any(|line| line.ends_with(&service)),
            "{commands}"
        );
    }

    fs::write(fixture.home.join(".config/plangraph/a.env"), "").unwrap();
    let reconciled = fixture.run();
    assert!(reconciled.status.success(), "{reconciled:?}");
    let receipt = manifest_units::receipt(&fixture);
    assert_eq!(
        receipt["units"]["required-a"]["required-a.service"]["enabled"],
        true
    );
    assert_eq!(
        receipt["units"]["required-b"]["required-b.service"]["installed"],
        false
    );
}

/// Site-dependent families report each withheld unit before the first activation.
#[test]
fn missing_site_config_skips_activation_with_receipt_reasons() {
    let mut fixture = manifest_units::with_units();
    let entries = [
        ("plangraph-prod-checkout", "prod-checkout.env"),
        ("pg-snapshot-pull", "reader.json"),
        ("pg-throughput-ready", "throughput.env"),
        ("plangraph-crit-path-stall", "crit-path-stall.env"),
        ("plangraph-quota-alarms", "quota-alarms.env"),
        ("og-memory-copy", "OG_MEMORY_TOKEN_FILE"),
    ];
    let names = entries.map(|(name, _)| name);
    let manifest = publish_manifest_families(&mut fixture, &names);
    let config = fixture.home.join(".config/plangraph");
    fs::write(config.join("host-roles"), "keeper worker").unwrap();
    fs::write(
        config.join("og-memory.env"),
        "OG_MEMORY_BASE_URL=https://example.invalid\n",
    )
    .unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let result = manifest_units::receipt(&fixture);
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    for (name, reason) in entries {
        let family = manifest.unit.iter().find(|row| row.name == name).unwrap();
        for member in &family.files {
            assert!(
                result["units"][name][member]["skipped"]
                    .as_str()
                    .is_some_and(|value| value.contains(reason)),
                "{member}: {result}"
            );
            assert!(
                !commands.contains(&format!("enable {member}")),
                "{commands}"
            );
            assert!(
                !commands.contains(&format!("start --no-block {member}")),
                "{commands}"
            );
        }
    }
}

/// Copy manifest rows with the fixture unit inventory derived from the same source.
pub(super) fn publish_manifest_families(
    fixture: &mut Fixture,
    families: &[&str],
) -> plangraph_cli::deploy_manifest::Manifest {
    let published = include_str!("../../../../deploy/manifest.toml");
    let mut rows = String::new();
    for name in families {
        let anchor = format!("\nname = \"{name}\"\n");
        let (_, tail) = published.split_once(&anchor).unwrap();
        rows.push_str(&format!(
            "\n[[unit]]{anchor}{}\n",
            tail.split("\n[[").next().unwrap()
        ));
    }
    let manifest = plangraph_cli::deploy_manifest::Manifest::parse(&rows).unwrap();
    let files: Vec<_> = manifest
        .unit
        .iter()
        .flat_map(|entry| entry.files.iter().map(String::as_str))
        .collect();
    release_units(fixture, &rows, &files);
    manifest
}

/// A failure from a never-running unit leaves the new release in service.
#[test]
fn first_start_failure_does_not_restore_previous_release() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    write_executable(
        fixture.tools.join("systemctl"),
        r#"#!/bin/sh
if [ "$3" = "--state=failed" ] && [ -x "$HOME/.local/bin/fixture-bin" ]; then
    printf 'first-start.service loaded failed failed First start\n'
fi
"#,
    );
    super::unit_health::persistent_manager(&fixture);
    let output = fixture.run();
    super::unit_health::assert_rerun(&fixture, None);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
}

/// A failing unit attributes the revert to the revision that shipped its changed definition.
#[test]
fn rollout_reverts_the_unit_change_instead_of_the_candidate_tip() {
    let mut fixture = super::first_cycle::known_good_fixture();
    let unit_change = fixture.tip.clone();
    release_units(&mut fixture, "# later release change", &[]);
    write_executable(
        fixture.tools.join("systemctl"),
        r#"#!/bin/sh
case "$3" in
    --state=active) printf 'fixture.service loaded active running Previous release\nrecovered.service loaded active running Peer\nunresolved.service loaded active running Peer\n' ;;
    --state=failed)
        if [ -x "$HOME/.local/bin/fixture-bin" ] || [ -e "$HOME/reruns" ]; then
            printf 'fixture.service loaded failed failed Candidate release\n'
        fi
        if [ -x "$HOME/.local/bin/fixture-bin" ]; then
            printf 'recovered.service loaded failed failed Peer\nunresolved.service loaded failed failed Peer\n'
        fi ;;
esac
"#,
    );
    super::unit_health::persistent_manager(&fixture);
    let manager = fixture.tools.join("systemctl");
    let script = fs::read_to_string(&manager).unwrap().replace(
        "    printf 'Id=%s",
        "    if [ \"$unit\" = recovered.service ] && [ \"$count\" -gt 0 ]; then\n        printf 'Id=recovered.service\\nType=oneshot\\nActiveState=inactive\\nResult=success\\nInvocationID=%032d\\n' \"$((count + 1))\"\n        exit 0\n    fi\n    if [ \"$unit\" = unresolved.service ]; then\n        printf 'Id=unresolved.service\\nType=oneshot\\nActiveState=activating\\nInvocationID=%032d\\n' \"$((count + 1))\"\n        exit 0\n    fi\n    printf 'Id=%s",
    );
    write_executable(manager, script);
    let journal = fixture.tools.join("journalctl");
    let script = fs::read_to_string(&journal).unwrap().replace(
        "  *\" --since=@\"*) exit 0 ;;",
        r#"  *" --since=@"*)
    case " $* " in
      *" USER_UNIT=recovered.service "*)
        count=$(/usr/bin/grep -xcF recovered.service "$HOME/reruns" || :)
        now=$(/usr/bin/date +%s%6N)
        printf '{"USER_UNIT":"recovered.service","INVOCATION_ID":"%032d","__REALTIME_TIMESTAMP":"%s","MESSAGE_ID":"7ad2d189f7e94e70a38c781354912448"}\n' "$((count + 1))" "$now" ;;
      *" USER_UNIT=unresolved.service "*)
        printf '{"USER_UNIT":"unresolved.service","INVOCATION_ID":"%032d","__REALTIME_TIMESTAMP":"1","MESSAGE_ID":"7ad2d189f7e94e70a38c781354912448"}\n' 2 ;;
    esac
    exit 0 ;;"#,
    );
    write_executable(journal, script);
    let gh = fixture.tools.join("gh");
    let script = fs::read_to_string(&gh).unwrap().replace(
        "    printf 'revert\\n' >> \"$HOME/requests\"",
        "    printf '%s\\n' \"$*\" >> \"$HOME/requests\"",
    ).replace(
        "  *pulls\\?*)",
        &format!("  *commits/{unit_change}/pulls\\?*) printf '[{{\"number\":18}}]\\n' ;;\n  *pulls/18) cat \"$HOME/owning-pull\" ;;\n  *pulls\\?*)"),
    );
    write_executable(gh, script);
    let pr = |merge: &str, node: &str| {
        json!({
            "merge_commit_sha": merge, "merged": true, "merged_at": "2026-01-01T00:00:00Z",
            "base": {"ref": "main", "repo": {"full_name": "example/fixture"}}, "node_id": node
        })
        .to_string()
    };
    fs::write(
        fixture.home.join("owning-pull"),
        pr(&unit_change, "unit-owner"),
    )
    .unwrap();
    fs::write(
        fixture.home.join("pulls"),
        pr(&fixture.tip, "unrelated-tip"),
    )
    .unwrap();
    let mut runs = Vec::new();
    for cycle in 0..2 {
        let output = fixture.run();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("units newly failed: fixture.service"),
            "{output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stderr
                .matches("WARN host-sync unit recovered: recovered.service")
                .count(),
            1,
            "{stderr}"
        );
        assert!(
            !stderr.contains("units newly failed: fixture.service, recovered.service"),
            "{stderr}"
        );
        assert!(
            stderr.contains("NOT VERIFIED unresolved.service"),
            "{stderr}"
        );
        runs.push(output);
        if cycle == 0 {
            let marker =
                fs::read_to_string(super::false_alarm::marker(&fixture, "pending")).unwrap();
            let generations: Vec<_> = marker
                .lines()
                .filter_map(|line| line.strip_prefix("pending generation: "))
                .collect();
            assert_eq!(generations.len(), 1);
            assert_eq!(generations[0].len(), 32);
            assert!(generations[0]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        }
    }
    assert_eq!(
        fs::read_to_string(fixture.home.join("reruns")).unwrap(),
        "fixture.service\nrecovered.service\nunresolved.service\nfixture.service\nrecovered.service\nunresolved.service\n"
    );
    assert!(!super::false_alarm::marker(&fixture, "pending").exists());
    let evidence = fs::read_to_string(
        fixture
            .home
            .join(".local/state/plangraph/rollout-unit-evidence.json"),
    )
    .unwrap();
    assert!(evidence.contains("unresolved.service"), "{evidence}");
    let request = fs::read_to_string(fixture.home.join("requests"))
        .unwrap_or_else(|error| panic!("revert was not requested: {error}: {runs:?}"));
    assert!(request.contains("id=unit-owner"), "{request}");
}

/// Clearing a marker or changing the failed invocation prevents the old rerun from carrying forward.
#[test]
fn stale_pending_unit_generation_never_grants_a_residual_start() {
    for clear in [true, false] {
        let fixture = super::first_cycle::known_good_fixture();
        fixture.checks(Some("success"));
        write_executable(
            fixture.tools.join("systemctl"),
            r#"#!/bin/sh
case "$3" in
    --state=active) printf 'fixture.service loaded active running Previous release\n' ;;
    --state=failed)
        if [ -x "$HOME/.local/bin/fixture-bin" ] || [ -e "$HOME/reruns" ]; then
            printf 'fixture.service loaded failed failed Candidate release\n'
        fi ;;
esac
"#,
        );
        super::unit_health::persistent_manager(&fixture);
        assert!(!fixture.run().status.success());
        let pending = super::false_alarm::marker(&fixture, "pending");
        assert!(pending.is_file());
        let local = fixture
            .home
            .join(".local/state/plangraph/rollout-unit-evidence.json");
        let saved = fs::read(&local).unwrap();
        let reruns = fixture.home.join("reruns");
        if clear {
            let cleared = fixture.command(&[
                "host-sync",
                "--clear-bad",
                fixture.repo.to_str().unwrap(),
                &fixture.tip,
                "--reason",
                "fixture clear",
                fixture.config.to_str().unwrap(),
            ]);
            assert!(cleared.status.success(), "{cleared:?}");
            assert!(!pending.exists());
            assert_eq!(fs::read(local).unwrap(), saved);
        } else {
            let manager = fixture.tools.join("systemctl");
            let script = fs::read_to_string(&manager)
                .unwrap()
                .replace("$((count + 1))", "$((count + 2))");
            write_executable(manager, script);
        }
        let repeat = fixture.run();
        assert!(repeat.status.success(), "{repeat:?}");
        assert_eq!(fs::read_to_string(reruns).unwrap(), "fixture.service\n");
        assert!(!super::false_alarm::marker(&fixture, "bad").exists());
    }
}
