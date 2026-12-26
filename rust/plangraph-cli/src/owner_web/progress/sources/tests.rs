use super::*;
use serde_json::json;

// Compile the publisher's projector here so fixtures follow its actual output contract.
#[allow(dead_code)]
#[path = "../../../../../pg-spawnd/src/agent_view_projection.rs"]
mod agent_view_projection;

const NOW: i64 = 1_800_000_000;

/// Make the minimum complete view of a project with ready work.
fn observations() -> (Value, Value, Value, Value) {
    let at = chrono::DateTime::from_timestamp(NOW, 0)
        .unwrap()
        .to_rfc3339();
    let plan =
        json!({"generated":at,"items":[{"project":"sample-project","key":"sample-project:A"}]});
    let groups = json!({"schema":1,"projects":[{"project":"sample-project"}]});
    let agents = json!({"generated_at":at,"hosts":[{"host":"sample-host","collected_at":at,
        "readable":true,"agents":[],"resources":{"places":{"used":0,"allowed":1}}}]});
    let ready = json!({"items":[{"project":"sample-project","key":"sample-project:A"}]});
    (plan, groups, agents, ready)
}

/// Distinguish positive evidence of the three operational holds and an owner wait.
#[test]
fn project_sources_explain_each_cause() {
    let (plan, groups, mut agents, mut ready) = observations();
    let read = |agents: &Value, ready: &Value, quota| {
        sample(
            Some(&plan),
            Some(&groups),
            Some(agents),
            Some(ready),
            Some(quota),
            NOW,
            |_| Some(None),
        )
        .readings[0]
            .cause
    };
    assert_eq!(read(&agents, &ready, false), Cause::NoSession);
    assert_eq!(read(&agents, &ready, true), Cause::ModelUsedUp);
    agents["hosts"][0]["resources"]["places"]["used"] = json!(1);
    assert_eq!(read(&agents, &ready, false), Cause::NoFreeComputer);
    ready["items"][0]["operator"] = json!(true);
    assert_eq!(read(&agents, &ready, true), Cause::WaitsForOwner);
}

/// Missing or incomplete sources carry names and don't produce a no-work reading.
#[test]
fn project_sources_name_unread_inventory_and_ready() {
    let (plan, groups, mut agents, ready) = observations();
    agents["hosts"][0]["failed_sources"] = json!([{"source":"fixture-runner"}]);
    agents["hosts"][0]["resources"] = Value::Null;
    let result = sample(
        Some(&plan),
        Some(&groups),
        Some(&agents),
        Some(&ready),
        Some(false),
        NOW,
        |_| Some(None),
    );
    assert!(result.unread.contains("Writer inventory (agents.json)"));
    assert!(result
        .unread
        .contains("Writer inventory source fixture-runner"));
    assert!(result.unread.contains("Writer places (agents.json)"));
    assert_eq!(result.readings[0].ready, None);
    let result = sample(Some(&plan), Some(&groups), None, None, None, NOW, |_| None);
    assert!(result.unread.contains("Keeper ready items"));
    assert!(result.unread.contains("Feeder model budget decision"));
    assert_eq!(result.readings[0].ready, None);
}

struct ReadFixture {
    home: tempfile::TempDir,
    env: Env,
    plan: Value,
    groups: Value,
    agents: Value,
    at: i64,
}

impl ReadFixture {
    /// Install a Keeper ready response and a registered local Git checkout.
    fn new() -> Self {
        use pg_worker_core::{executable_test_support::write_script, git_test_support};

        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        assert!(git_test_support::command(root)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        let at = NOW - 7200;
        let date = format!("@{at} +0000");
        let commit = git_test_support::command(root)
            .args(["commit", "--allow-empty", "-qm", "fixture", "--date", &date])
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .unwrap();
        assert!(
            commit.status.success(),
            "{}",
            String::from_utf8_lossy(&commit.stderr)
        );
        git_test_support::host_registry(&root.join(".config"), root, root);
        let (mut plan, mut groups, mut agents, mut ready) = observations();
        for row in [
            &mut plan["items"][0],
            &mut groups["projects"][0],
            &mut ready["items"][0],
        ] {
            row["project"] = json!("plangraph");
        }
        plan["items"][0]["key"] = json!("plangraph:A");
        ready["items"][0]["key"] = json!("plangraph:A");
        let stamp = chrono::DateTime::from_timestamp(NOW, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        agents["generated_at"] = json!(stamp);
        agents["hosts"][0]["collected_at"] = json!(stamp);
        fs::write(root.join("token"), "fixture-token").unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        write_script(
            &bin,
            "curl",
            &format!(
                r#"#!/bin/sh
for arg do
    if [ "$arg" = 'http://fixture.invalid/v1/ready?fmt=json&all=1' ]; then
        printf '%s\n200\napplication/json\n%s' '{ready}' '{}'
        exit 0
    fi
done
exit 1
"#,
                ready.to_string().len()
            ),
        );
        let env = Env::from([
            ("HOME".into(), root.display().to_string()),
            ("PATH".into(), bin.display().to_string()),
            ("PG_URL".into(), "http://fixture.invalid".into()),
            (
                "PG_TOKEN_FILE".into(),
                root.join("token").display().to_string(),
            ),
            (
                "PLANGRAPH_FEEDER_SHADOW".into(),
                root.join("shadow.json").display().to_string(),
            ),
        ]);
        Self {
            home,
            env,
            plan,
            groups,
            agents,
            at,
        }
    }

    /// Record the feeder's decision to the same shadow file that Now reads.
    fn selection(&self, at: i64, chosen: Option<&str>, reasons: &[&str]) {
        let skipped: Vec<_> = reasons
            .iter()
            .enumerate()
            .map(|(i, reason)| json!({"model":format!("fixture-{i}"), "reason":reason}))
            .collect();
        crate::feeder::shadow::record(
            &self.home.path().join("shadow.json"), at,
            &json!({"decision":"refused","writer_selection":{"chosen_model":chosen,"skipped":skipped}}),
        ).unwrap();
    }

    /// Publish a run through the local row and stored inventory projections before sampling.
    fn read(&self, run: Option<Value>) -> Projects {
        let mut agents = self.agents.clone();
        if let Some(run) = run {
            agents["hosts"][0]["agents"] = json!([agent_view_projection::project(
                &run,
                "sample-host",
                Some("spawner-run"),
                Some(NOW as f64),
            )]);
        }
        let agents = agent_view_projection::project_view(&agents);
        read(
            &self.env,
            Some(&self.plan),
            Some(&self.groups),
            Some(&agents),
            NOW,
        )
    }
}

/// A chosen fallback resolves stale and unknown skips while a complete ceiling explains a hold.
#[test]
fn project_sources_read_keeper_git_and_the_recorded_writer_budget() {
    let fixture = ReadFixture::new();
    fixture.selection(NOW - MAX_AGE - 1, None, &["ceiling"]);
    let result = fixture.read(None);
    assert!(result.unread.contains("Feeder model budget decision"));
    assert_eq!(result.readings[0].ready, Some(true));
    assert_eq!(result.readings[0].last_commit, Some(fixture.at));

    fixture.selection(NOW - 2, None, &["ceiling", "ceiling"]);
    let result = fixture.read(None);
    assert!(result.unread.is_empty(), "{:?}", result.unread);
    assert_eq!(result.readings[0].cause, Cause::ModelUsedUp);

    fixture.selection(NOW - 1, None, &["ceiling", "stale"]);
    assert!(fixture
        .read(None)
        .unread
        .contains("Feeder model budget decision"));

    fixture.selection(NOW, Some("fixture-fallback"), &["stale", "unknown"]);
    let result = fixture.read(None);
    assert!(result.unread.is_empty(), "{:?}", result.unread);
    assert_eq!(result.readings[0].cause, Cause::NoSession);
}

/// A projected writer clears its alarm. A reviewer or completed writer leaves it in place.
#[test]
fn project_sources_projected_writer_ends_a_standstill() {
    let mut fixture = ReadFixture::new();
    fixture.selection(NOW, None, &["ceiling"]);
    let mut state = crate::feeder::no_progress::State::default();
    let run = |role, status, item_key| json!({"run_id":"run-fixture","role":role,"status":status,"item_key":item_key});
    let initial = fixture.read(None);
    assert!(state.observe(NOW - 3600, &initial.readings).is_empty());
    let alarms = state.observe(NOW, &initial.readings);
    assert_eq!(alarms.len(), 1);
    for (role, status) in [("review", "running"), ("implement", "completed")] {
        let other = fixture.read(Some(run(role, status, Some("plangraph:A"))));
        assert_eq!(state.observe(NOW, &other.readings), alarms);
    }
    let collected = std::mem::replace(
        &mut fixture.agents["hosts"][0]["collected_at"],
        json!(chrono::DateTime::from_timestamp(NOW - MAX_AGE - 1, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
    );
    let stale = fixture.read(Some(run("implement", "running", Some("plangraph:A"))));
    assert_eq!(state.observe(NOW, &stale.readings), alarms);
    fixture.agents["hosts"][0]["collected_at"] = collected;
    let mut uncertain = crate::feeder::no_progress::State::default();
    uncertain.observe(NOW - 3600, &initial.readings);
    let unlocated = fixture.read(Some(run("implement", "running", None)));
    let writer = fixture.read(Some(run("implement", "running", Some("plangraph:A"))));
    assert!(state.observe(NOW, &writer.readings).is_empty());
    assert!(writer.readings[0].writer);
    assert!(unlocated.unread.contains("Project of an active writer"));
    assert_eq!(unlocated.readings[0].ready, None);
    assert!(uncertain.observe(NOW, &unlocated.readings).is_empty());
}
