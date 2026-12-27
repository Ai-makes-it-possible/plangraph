//! Host-run admission uses fresh readings from every eligible route.
use super::*;
use serde_json::Value;

/// Install deterministic launch-tool and probe evidence for the two fixture hosts.
pub(super) fn install(root: &Path) {
    let reports = root.join("xdg-state/plangraph/host-ready");
    fs::create_dir_all(&reports).unwrap();
    let now = chrono::Utc::now();
    for id in ["here", "far"] {
        fs::write(
            reports.join(format!("{id}.json")),
            json!({
                "host":id, "checked_at":now.to_rfc3339(), "ok":true,
                "run_root_ok":true, "target_dir_ok":true, "cargo_tools_ok":true
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            root.join(format!("probe-{id}.json")),
            json!({
                "host_id":id,"os":"linux","cpus":8,"load1":0.0,"load5":0.0,
                "mem_total_mb":32000,"mem_available_mb":28000,"swap_total_mb":0,"swap_free_mb":0,
                "swap_in_pages_per_s":0.0,"psi_mem_avg10":0.0,"cargo_tools_ok":true,
                "work_free_bytes": 80_u64 << 30,"cargo_free_bytes": 80_u64 << 30,
                "release":{"launch_protocol":1,"run_record_schema":1,"placement_record_schema":1,
                           "activation":"active","installed_at":now.timestamp(),"behind_main":0}
            })
            .to_string(),
        )
        .unwrap();
    }
    pg_worker_core::executable_test_support::write_executable(
        root.join("bin/pg-spawnd"),
        r#"#!/bin/sh
[ "$1" = probe ] || exit 2
case " $* " in
    *' --resources-only '*) ;;
    *) printf '%s\n' "generic-volume-probe" >> "$HOME/volume-reads" ;;
esac
for id do :; done
sed "s/^{/{\"ts_ms\":$(date +%s)000,/" "$HOME/probe-$id.json"
"#,
    );
}

#[test]
fn host_run_pins_an_explicit_host_and_ranks_the_unpinned_fleet() {
    let world = World::new();
    let root = world.dir.path();
    let site = root.join("site.toml");
    let config = fs::read_to_string(&site).unwrap();
    fs::write(&site, config.replace("host = \"here\"\n", "")).unwrap();
    let local = root.join("probe-here.json");
    let mut probe: Value = serde_json::from_slice(&fs::read(&local).unwrap()).unwrap();
    probe["mem_available_mb"] = json!(0);
    fs::write(local, probe.to_string()).unwrap();

    let checkout = world.local();
    let path = checkout.to_str().unwrap();
    let refused = world.run(&["--host", "here", path, "echo unexpected"]);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("here: mem 0 MiB"));
    assert!(!root.join("work").exists());
    let admitted = world.run(&[path, "echo chosen"]);
    assert!(admitted.status.success(), "{admitted:?}");
    let journal =
        fs::read_to_string(root.join("xdg-state/plangraph/placement/decisions.jsonl")).unwrap();
    let choice: Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(choice["decision"]["host"], "far", "{choice}");
}

#[test]
fn host_run_refuses_each_full_configured_volume() {
    for volume in ["work", "target"] {
        for host in ["here", "far"] {
            let world = World::new();
            let root = world.dir.path();
            for path in ["work", "target"] {
                fs::create_dir(root.join(path)).unwrap();
            }
            pg_worker_core::executable_test_support::write_executable(
                root.join("bin/df"),
                format!(
                    "#!/bin/sh\nfor dir do :; done\ncase \"$dir\" in\n  \"$HOME/{volume}\"|\"$HOME/{volume}/\"*) free=0 ;;\n  *) free=83886080 ;;\nesac\nprintf 'device 100 10 %s 1%% /\\n' \"$free\"\n"
                ),
            );
            let result = world.run(&[
                "--host",
                host,
                world.local().to_str().unwrap(),
                "echo unexpected",
            ]);
            assert!(!result.status.success(), "{host}/{volume}: {result:?}");
            let disk = if volume == "work" { "work" } else { "cargo" };
            assert!(
                String::from_utf8_lossy(&result.stderr).contains(&format!("{disk} disk")),
                "{host}/{volume}: {result:?}"
            );
            assert_eq!(fs::read_dir(root.join("work")).unwrap().count(), 0);
        }
    }
}

#[test]
fn host_run_measures_the_sibling_target_before_attaching() {
    for host in ["here", "far"] {
        let world = World::new();
        let root = world.dir.path();
        let site = root.join("site.toml");
        let config = fs::read_to_string(&site).unwrap();
        let config = config
            .lines()
            .map(|line| {
                if line.starts_with("target_dir =") {
                    "target_dir = \"../target\""
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&site, config).unwrap();
        fs::create_dir(root.join("work")).unwrap();
        fs::create_dir(root.join("work/target")).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            root.join("bin/df"),
            r#"#!/bin/sh
for dir do :; done
printf '%s\n' "${dir#"$HOME/"}" >> "$HOME/volume-reads"
case "$dir" in
  "$HOME/work/target")
    if [ -f "$HOME/allow-target" ]; then free=83886080; else free=0; fi ;;
  *) free=83886080 ;;
esac
printf 'device 100 10 %s 1%% /\n' "$free"
"#,
        );
        let result = world.run(&[
            "--host",
            host,
            world.local().to_str().unwrap(),
            "echo unexpected",
        ]);
        assert!(!result.status.success(), "{host}: {result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("cargo disk"),
            "{host}: {result:?}"
        );
        assert_eq!(
            fs::read_to_string(root.join("volume-reads")).unwrap(),
            "work\nwork/target\n"
        );
        assert_eq!(fs::read_dir(root.join("work")).unwrap().count(), 1);
        fs::write(root.join("allow-target"), "").unwrap();
        let started = world.run(&[
            "--host",
            host,
            world.local().to_str().unwrap(),
            "echo $CARGO_TARGET_DIR",
        ]);
        assert!(started.status.success(), "{started:?}");
        assert!(
            String::from_utf8_lossy(&started.stdout)
                .contains(root.join("work/target").to_str().unwrap()),
            "{started:?}"
        );
    }
}
