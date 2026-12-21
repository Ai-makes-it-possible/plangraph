# LE-CI-DURATIONS-PIN-AND-EVIDENCE

- plan_source. Controller item `plangraph:LE-CI-DURATIONS-PIN-AND-EVIDENCE`, plan-order-0847, and D-7289.
- base commit. 2446a4e361a83fc0e3b630b50490ec8d083d2776
- card SHA-256. ee651cc3ab727418e8131f9bde2560010415604d35959c6e4143f69352308fa4
- tree SHA-256. 14a9de7dd5661bfd73bd22909d414fbbcae5343fa3e11fd597312c8c0fabdea1
- evidence_after_deploy. Ten matched pairs with timing source per suite, shard durations, helper build inventory and elapsed time to ci-gate.

## Objective

Keep measured weights available for both pytest suites and measure their effect through the current workflow.

## Decision sources

D-7289 retargets the item to the current dynamic weights and the fallback pins under `deploy/ci-watch/`. The `select` job in `.github/workflows/tests.yml:148-196` combines complete per-suite shard artifacts from one successful run attempt whose head is on main. It uploads the resulting pair as `pytest-durations-pin-<attempt>`. General and Postgres jobs prefer that artifact and otherwise use their checked-in fallback maps (`.github/workflows/tests.yml:565-577` and `:953-965`). Without usable weights they shard by hash. The full-run helper job builds the shared binaries (`.github/workflows/tests.yml:382-418`).

## State and ownership

Publish both fallback maps together in a data-only change at `deploy/ci-watch/pytest-durations-general.json` and `deploy/ci-watch/pytest-durations-postgres.json`. Select the newest eligible source with both complete suites from the same run attempt. Keep the source head, run and attempt, each shard artifact ID and its SHA-256, and the hashes of the two resulting maps. Require valid nonempty maps from canonical node IDs to finite nonnegative seconds, with each node ID occurring once per suite. Keep the previous pins in service when the source cannot be verified.

## Call paths

The full pytest jobs feed `PYTEST_SHARD_DURATIONS_FILE` into the existing shard assignment in `tests/_split_ci_environment.py::shard_items`. For every measured run record exact workflow and head, run/attempt, and the timing input actually consumed by each suite. Label each suite as dynamic artifact, checked-in fallback, or no usable weights. Bind a dynamic artifact by producing run, attempt and artifact identity and a fallback by commit and map hash.

## Reuse

Reuse the workflow's per-attempt validation and group-aware shard assignment. This item's evidence writer owns the pin and cohort replay against the current workflow. `plangraph:LE-CI-TRAIN-CACHE-PARTITION-ARTIFACT` owns the subsequent Rust dynamic selector, pair validation and fallback tests. That item depends on these pins. The historical verifier below documents the earlier workflow.

## Tests

- Run `tests/test_conftest_env.py::test_pytest_shards_balance_recorded_durations` for the current sharder. The card's `jq` check validates both fallback files as nonempty maps of finite nonnegative durations.
- For pin publication, the evidence writer records the `gh api`, `gh run download`, `jq`, `sha256sum` and `cmp` replay commands and their results in the evidence report. Replay from independently captured attempt, job and artifact records. Check provenance and shard completeness before rebuilding each map. Require both rebuilt maps to match the proposed pins and reject overlap, invalid times, and mismatched attempts or hashes.
- For cohort acceptance, the same writer records the `jq` filters that join the independent run and job captures, select the pairs by the rules below and compute the shard spread and after median. The reviewer reruns the recorded commands and checks the reported weight source against the consumer setup evidence for each suite. An omitted shard or build, duplicate or unmatched run, or breached threshold fails acceptance.

## Non-goals

Changes to the scheduler, workflow and artifact producer belong to their current owners. Publish the fallback maps together and keep the measured cohort in a separate report.

## Acceptance

Before publishing, verify the artifact identities, archive bytes and both reproduced pins. Freeze the UTC windows, eligibility rules and strata before comparing outcomes. Collect successful full runs and use attempt 1 as the primary observation. Keep all retries and exclusion reasons. Match by runner type and suite mix. Within each stratum pair runs in order of distance from the pin publication time, breaking ties by run ID. Rank pairs by the farther member's distance and then run IDs and take the first ten. The after arm must use the named timing source in both suites. A run that used dynamic weights cannot count as fallback-pin evidence.

For each pair report both suite shard ordinals and durations, all actual pg-spawnd builds and time from run creation to ci-gate completion. Require each after shard to be within 120 seconds of its suite median, one pg-spawnd build per after run and an after median below 600 seconds. Preserve the independent captures alongside the report hashes so the result can be replayed. The checkout supplies neither a qualifying current source capture nor the matched outcomes.

### Historical verifier

The reviewed verifier below documents the previous workflow and artifact contract for the Rust port. Its pins and artifact name apply to that workflow revision.

```python duration-verify
import hashlib
import json
import math
import os
import re
import statistics
import sys
import zipfile
from datetime import datetime, timedelta
from pathlib import Path

import yaml


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def stamp(value):
    instant = datetime.fromisoformat(value.replace("Z", "+00:00"))
    require(instant.utcoffset() == timedelta(0), "timestamp is not UTC")
    return instant


def digest(data):
    return hashlib.sha256(data).hexdigest()


def hash_ok(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)


def seconds(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def workflow_pins():
    jobs = yaml.safe_load(Path(".github/workflows/tests.yml").read_text(encoding="utf-8"))["jobs"]
    pins = {}
    require("build-spawnd" in jobs, "shared build-spawnd job is missing")
    for backend, job in (("sqlite", "pytest"), ("postgres", "pytest-postgres")):
        path = f".github/pytest-durations-{backend}.json"
        suite = jobs[job]
        require("build-spawnd" in suite["needs"], f"{job}: shared build dependency missing")
        require(any(step.get("uses") == "./.github/actions/fetch-spawnd" for step in suite["steps"]),
                f"{job}: shared build fetch is missing")
        steps = [step for step in suite["steps"] if step.get("id") == "pytest"]
        require(len(steps) == 1 and steps[0].get("env", {}).get("PYTEST_SHARD_DURATIONS_FILE") == path,
                f"{job}: pytest step does not read {path}")
        content = Path(path).read_bytes()
        rows = json.loads(content)
        require(isinstance(rows, dict) and rows and all("::" in node and seconds(value)
                                                        for node, value in rows.items()),
                f"{job}: invalid duration map")
        pins[backend] = content
    upload = [step for step in jobs["ci-gate"]["steps"]
              if step.get("with", {}).get("name") == "pytest-durations-combined"]
    require(len(upload) == 1 and upload[0].get("uses", "").startswith("actions/upload-artifact@")
            and "needs.select.outputs.full == 'true'" in upload[0].get("if", ""),
            "full-run combined artifact upload is missing")
    return pins


def verify_source(evidence, pins):
    source = json.loads((evidence / "source.json").read_bytes())
    candidates = source["eligible_sources"]
    identity = max(candidates, key=lambda row: (row["run_id"], row["attempt"]))
    run, job, upload, artifact = (source[name] for name in ("run", "job", "upload", "artifact"))
    require(identity == {"run_id": run["id"], "attempt": run["run_attempt"],
                         "artifact_id": artifact["id"], "head_sha": run["head_sha"]},
            "source is not the latest qualifying run attempt")
    require(source["full"] is True and run["head_branch"] == "main"
            and run["status"] == "completed" and run["conclusion"] == "success",
            "source is not green full main CI")
    require(job["run_id"] == run["id"] and job["run_attempt"] == run["run_attempt"]
            and job["name"] == "ci-gate" and job["conclusion"] == "success"
            and job["head_sha"] == run["head_sha"], "ci-gate does not match the source attempt")
    require(upload in job["steps"] and upload["name"] == "Upload the combined shard timings"
            and upload["conclusion"] == "success"
            and stamp(upload["started_at"]) <= stamp(artifact["created_at"]) <= stamp(upload["completed_at"]),
            "artifact upload is outside the source attempt")
    require(artifact["name"] == "pytest-durations-combined" and not artifact["expired"]
            and artifact["workflow_run"]["id"] == run["id"]
            and artifact["workflow_run"]["head_sha"] == run["head_sha"],
            "artifact metadata does not match the source run and head")
    archive = evidence / "artifact.zip"
    archive_hash = digest(archive.read_bytes())
    require(source["archive_sha256"] == archive_hash, "downloaded archive hash differs")
    with zipfile.ZipFile(archive) as z:
        for backend, content in pins.items():
            member = f"shard-durations-{backend}.json"
            require(z.namelist().count(member) == 1 and z.read(member) == content,
                    f"{backend}: pin differs from the source artifact bytes")
    return dict(identity, archive_sha256=archive_hash,
                pin_sha256={name: digest(content) for name, content in pins.items()})


def nearest_pairs(runs, excluded, windows, pin_time):
    buckets = {}
    identities = set()
    for row in [*runs, *excluded]:
        require(type(row["eligible"]) is bool, "each primary observation needs an eligibility decision")
        identity = (row["run_id"], row["attempt"])
        require(identity not in identities, "primary observation appears more than once or is both included and excluded")
        identities.add(identity)
        if not row["eligible"]:
            require(row not in runs, "an ineligible train was included")
            continue
        start, end = windows[row["phase"]]
        created = stamp(row["created_at"])
        require(start <= created < end and row["attempt"] == 1 and row["full"] is True
                and row["gate_conclusion"] == "success", "invalid eligible primary attempt")
        stratum = (row["runner_type"], tuple(sorted(row["suite_mix"])))
        phases = buckets.setdefault(stratum, {"before": [], "after": []})
        phases[row["phase"]].append((abs((created - pin_time).total_seconds()), row["run_id"]))
    candidates = []
    for bucket in buckets.values():
        for before, after in zip(sorted(bucket["before"]), sorted(bucket["after"])):
            candidates.append((max(before[0], after[0]), before[1], after[1]))
    return {(left, right) for _, left, right in sorted(candidates)[:10]}


def verify_report(evidence, source):
    path = Path("docs/evidence/LE-CI-DURATIONS-PIN-AND-EVIDENCE.md")
    fence = chr(96) * 3
    report = json.loads(path.read_text(encoding="utf-8").split(fence + "json duration-evidence\n")[1]
                        .split("\n" + fence)[0])
    raw = (evidence / "train-runs.json").read_bytes()
    capture = json.loads(raw)
    require(report["source"] == source and report["capture_sha256"] == digest(raw)
            and report["source_capture_sha256"] == digest((evidence / "source.json").read_bytes()),
            "report custody does not match the captures")
    require(all(capture[field] and capture[field] == report[field]
                for field in ("queries", "windows", "planned_at", "pin_committed_at", "runs")), "missing or altered evidence fields")
    require(all(field in capture and report[field] == capture[field]
                for field in ("excluded", "retry_attempts")), "excluded or retry rows are missing")
    require(all(isinstance(query, str) and query.strip() for query in report["queries"]),
            "the evidence queries are missing")
    windows = {name: tuple(map(stamp, report["windows"][name])) for name in ("before", "after")}
    pin_time = stamp(report["pin_committed_at"])
    require(stamp(report["planned_at"]) <= pin_time
            and windows["before"][0] < windows["before"][1] <= pin_time
            <= windows["after"][0] < windows["after"][1], "invalid measurement windows")
    expected_pairs = nearest_pairs(report["runs"], report["excluded"], windows, pin_time)
    require(all(row["run_id"] > 0 and row["attempt"] > 0 and row["reason"].strip()
                for row in report["excluded"]), "excluded runs need attempt identities and reasons")
    require(all(row["run_id"] > 0 and row["attempt"] > 1 and row["conclusion"]
                for row in report["retry_attempts"]), "retries need an attempt and outcome")
    pairs, walls = {}, {"before": [], "after": []}
    heads, attempts = set(), set()
    for row in report["runs"]:
        phase = row["phase"]
        window_start, window_end = windows[phase]
        created, gate_end = stamp(row["created_at"]), stamp(row["gate_completed_at"])
        run_key = (row["run_id"], row["attempt"])
        head = row["head_sha"]
        require(window_start <= created < window_end and gate_end >= created
                and row["full"] is True and row["gate_conclusion"] == "success"
                and row["run_id"] > 0 and row["attempt"] == 1 and run_key not in attempts
                and re.fullmatch("[0-9a-f]{40}", head) and head not in heads, "ineligible or duplicate train")
        heads.add(head)
        attempts.add(run_key)
        require(isinstance(row["suite_mix"], list) and {"sqlite", "postgres"} <= set(row["suite_mix"])
                and row["runner_type"] in {"hosted", "self-hosted"} and hash_ok(row["workflow_sha256"]),
                "missing runner, suite or workflow identity")
        sides = pairs.setdefault(row["pair"], {})
        require(phase not in sides, "duplicate side in matched pair")
        sides[phase] = (row["run_id"], row["runner_type"], sorted(row["suite_mix"]))
        wall = (gate_end - created).total_seconds()
        require(row["wall_seconds"] == wall, "reported wall time differs")
        walls[phase].append(wall)
        if phase == "after":
            require(row["pin_sha256"] == source["pin_sha256"] and len(row["spawnd_builds"]) == 1,
                    "after run lacks the expected pin or has a different build count")
        require(isinstance(row["spawnd_builds"], list) and all(row["spawnd_builds"]),
                "invalid build inventory")
        for backend, count in (("sqlite", 4 if row["runner_type"] == "self-hosted" else 3), ("postgres", 3)):
            shards = row["shards"][backend]
            require(sorted(shard["ordinal"] for shard in shards) == list(range(1, count + 1)),
                    f"{backend}: shard inventory is incomplete or duplicate")
            durations = []
            for shard in shards:
                started, completed = stamp(shard["started_at"]), stamp(shard["completed_at"])
                duration = (completed - started).total_seconds()
                require(created <= started <= completed <= gate_end and shard["seconds"] == duration,
                        f"{backend}: inconsistent job timestamps")
                durations.append(duration)
            if phase == "after":
                middle = statistics.median(durations)
                require(all(abs(value - middle) <= 120 for value in durations), f"{backend}: spread exceeds 120 seconds")
    require(len(pairs) == 10 and all(set(pair) == {"before", "after"}
                                     and pair["before"][1:] == pair["after"][1:] for pair in pairs.values()),
            "need ten matched pairs")
    observed_pairs = {(pair["before"][0], pair["after"][0]) for pair in pairs.values()}
    require(observed_pairs == expected_pairs, "report did not use the closest eligible matched pairs")
    medians = {phase: statistics.median(values) for phase, values in walls.items()}
    require(report["wall_median_seconds"] == medians and medians["after"] < 600,
            "incorrect medians or after median is at least 600 seconds")


evidence = Path(os.environ["PG_DURATION_EVIDENCE_DIR"])
source = verify_source(evidence, workflow_pins())
if sys.argv[1:] != ["pin"]:
    verify_report(evidence, source)
print("duration evidence verified")
```
