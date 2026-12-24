//! Where the three jobs that may use the merge-queue pool run, for every event and attempt.
use super::{workflow, FORK_GUARD};
use expressions::{evaluate, Value};
use std::collections::BTreeMap;

#[path = "queue_expressions.rs"]
mod expressions;
#[cfg(target_os = "linux")]
#[path = "queue_pool_runs.rs"]
mod pool_runs;
#[cfg(target_os = "linux")]
#[path = "queue_steps.rs"]
mod steps;

const HOSTED: &str = "ubuntu-24.04";
const POOL: &str = "plangraph-queue-linux";
const ALL: &str = "rust rust-test-1 rust-test-2 rust-test-3 rust-spike";

/// The jobs that may use the pool, with the word each looks for in the hand-out.
const QUEUE_JOBS: [(&str, &str); 3] = [
    ("rust", "' rust '"),
    ("rust-test", "format(' rust-test-{0} ', matrix.shard)"),
    ("rust-spike", "' rust-spike '"),
];

fn legacy() -> String {
    format!("vars.CI_SELF_HOSTED == '1' && vars.CI_LINUX_RUNNER_LABELS != '' && !contains(vars.CI_LINUX_RUNNER_LABELS, 'plangraph-queue-') && {FORK_GUARD}")
}

fn placed(word: &str) -> String {
    format!("github.event_name == 'merge_group' && github.run_attempt == '1' && contains(format(' {{0}} ', needs.select.outputs.queue-linux-jobs), {word}) && startsWith(needs.select.outputs.queue-linux-runner, 'plangraph-queue-')")
}

/// The exact `runs-on` and `CI_SELF_HOSTED_RUN` of one of the three jobs.
pub(in super::super) fn expected(job: &str) -> Option<(String, String)> {
    let (_, word) = QUEUE_JOBS.iter().find(|(id, _)| *id == job)?;
    let (placed, legacy) = (placed(word), legacy());
    let pool = placed.strip_prefix("github.event_name == 'merge_group' && ")?;
    Some((
        format!("${{{{ github.event_name == 'merge_group' && ({pool} && needs.select.outputs.queue-linux-runner || '{HOSTED}') || ({legacy} && fromJSON(vars.CI_LINUX_RUNNER_LABELS) || '{HOSTED}') }}}}"),
        format!("${{{{ ({placed} || github.event_name != 'merge_group' && {legacy}) && '1' || '0' }}}}"),
    ))
}

struct Run {
    event: &'static str,
    head: &'static str,
    attempt: &'static str,
    handed: &'static str,
    label: &'static str,
    variable: &'static str,
}

impl Run {
    /// A first merge-queue attempt that handed every job a runner.
    fn queued() -> Self {
        Run {
            event: "merge_group",
            head: "o/r",
            attempt: "1",
            handed: ALL,
            label: POOL,
            variable: r#"["self-hosted","linux"]"#,
        }
    }

    fn context(&self, shard: &str) -> BTreeMap<String, String> {
        [
            ("github.event_name", self.event),
            ("github.event.pull_request.head.repo.full_name", self.head),
            ("github.repository", "o/r"),
            ("github.run_attempt", self.attempt),
            ("vars.CI_SELF_HOSTED", "1"),
            ("vars.CI_LINUX_RUNNER_LABELS", self.variable),
            ("needs.select.outputs.queue-linux-runner", self.label),
            ("needs.select.outputs.queue-linux-jobs", self.handed),
            ("matrix.shard", shard),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
    }

    /// The runner of each job (each shard), after checking that its gate names the same place.
    fn places(&self) -> Vec<(String, Value)> {
        let wf = workflow();
        let mut places = vec![];
        for (id, _) in QUEUE_JOBS {
            let shards: &[&str] = if id == "rust-test" {
                &["1", "2", "3"]
            } else {
                &[""]
            };
            for shard in shards {
                let context = self.context(shard);
                let job = &wf["jobs"][id];
                let runner = evaluate(job["runs-on"].as_str().unwrap(), &context);
                let gate = job["env"]["CI_SELF_HOSTED_RUN"].as_str().unwrap();
                let own = runner != Value::Text(HOSTED.into());
                assert_eq!(
                    evaluate(gate, &context),
                    Value::Text(if own { "1" } else { "0" }.into()),
                    "{id} {shard}: the gate disagrees with the runner"
                );
                places.push((format!("{id} {shard}").trim().replace(' ', "-"), runner));
            }
        }
        places
    }

    /// The jobs that run on the pool label.
    fn on_pool(&self) -> Vec<String> {
        self.places()
            .into_iter()
            .filter(|(_, runner)| {
                // GitHub matches runner labels without regard to case.
                let labels = format!("{runner:?}").to_lowercase();
                labels.contains("plangraph-queue-")
            })
            .map(|(job, _)| job)
            .collect()
    }
}

/// Every job of the hand-out runs on exactly the label it was given.
fn assert_all_on_the_pool(run: &Run) {
    let places = run.places();
    let jobs: Vec<_> = places.iter().map(|(job, _)| job.as_str()).collect();
    assert_eq!(jobs, ALL.split(' ').collect::<Vec<_>>());
    for (job, runner) in places {
        assert_eq!(runner, Value::Text(POOL.into()), "{job}");
    }
}

#[test]
fn queue_pool_labels_are_reachable_only_from_a_merge_group() {
    for variable in [
        r#"["self-hosted","linux"]"#,
        r#"["self-hosted","plangraph-queue-linux"]"#,
        r#""PLANGRAPH-QUEUE-LINUX""#,
    ] {
        for (event, head) in [
            ("pull_request", "o/r"),
            ("pull_request", "fork/r"),
            ("push", ""),
            ("workflow_dispatch", ""),
        ] {
            let run = Run {
                event,
                head,
                variable,
                ..Run::queued()
            };
            assert!(run.on_pool().is_empty(), "{event} {head} {variable}");
        }
    }
    assert_all_on_the_pool(&Run::queued());
}

/// Other events keep the runners they had: the legacy labels for trusted code, hosted for a fork.
#[test]
fn queue_placement_leaves_other_events_where_they_were() {
    let legacy = Value::List(vec!["self-hosted".into(), "linux".into()]);
    for (event, head, want) in [
        ("pull_request", "o/r", legacy.clone()),
        ("pull_request", "fork/r", Value::Text(HOSTED.into())),
        ("push", "", legacy.clone()),
        ("workflow_dispatch", "", legacy.clone()),
    ] {
        let run = Run {
            event,
            head,
            ..Run::queued()
        };
        for (job, runner) in run.places() {
            assert_eq!(runner, want, "{event} {head} {job}");
        }
    }
}

#[test]
fn queue_placement_gives_a_runner_only_to_the_handed_jobs() {
    for (handed, label, want) in [
        ("rust", POOL, vec!["rust"]),
        ("rust rust-test-1", POOL, vec!["rust", "rust-test-1"]),
        (
            "rust-test-3 rust-spike",
            POOL,
            vec!["rust-test-3", "rust-spike"],
        ),
        ("", POOL, vec![]),
        ("", HOSTED, vec![]),
        (ALL, "", vec![]),
        (ALL, "self-hosted", vec![]),
    ] {
        let run = Run {
            handed,
            label,
            ..Run::queued()
        };
        assert_eq!(run.on_pool(), want, "{handed} {label}");
        for (job, runner) in run.places() {
            let pool = want.contains(&job.as_str());
            assert_eq!(
                runner,
                Value::Text(if pool { POOL } else { HOSTED }.into()),
                "{job}"
            );
        }
    }
}

/// The runbook clears the legacy label variable before the pool is enabled: the legacy branch is then never
/// evaluated, so other events stay hosted and the pool jobs of a merge group still reach the pool.
#[test]
fn queue_placement_works_with_the_legacy_labels_cleared() {
    for (event, head) in [
        ("pull_request", "o/r"),
        ("push", ""),
        ("workflow_dispatch", ""),
    ] {
        let run = Run {
            event,
            head,
            variable: "",
            ..Run::queued()
        };
        for (job, runner) in run.places() {
            assert_eq!(runner, Value::Text(HOSTED.into()), "{event} {job}");
        }
    }
    let queued = Run {
        variable: "",
        ..Run::queued()
    };
    assert_all_on_the_pool(&queued);
}

/// A repeat of failed jobs reuses the first attempt's outputs, so the expression itself asks for the attempt.
#[test]
fn queue_repeats_go_to_github() {
    for attempt in ["2", "3", "11"] {
        let run = Run {
            attempt,
            ..Run::queued()
        };
        for (job, runner) in run.places() {
            assert_eq!(runner, Value::Text(HOSTED.into()), "{attempt} {job}");
        }
    }
}
