# LE-FIX-ROUND-MINUTES-ARE-WAITS-ON-TESTS-NO-TELEMETRY

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V1, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V1.
base commit: main (9b942c361cfe597f91bce5c4d73be8ab06c5d430) after phase-1 functional readiness.
card SHA-256: 45662d7a24863c4ba08b9d11e1ed4d95b4dbd81c0f1be353320fc0a9d7dabc35
tree SHA-256: bb17f00e1716adf54b8aaa3df06f634234b34a7c530a5b6a45864030cda611f9
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Measure resource use and Cargo and fast-check phases by execution host and stage over a complete two-week baseline.

## V1 instrumentation and baseline

### Decision sources

- Accepted plan §4 V1, §7 and D-a. Start after functional readiness of §§3.1–3.4 on main under D-z. The phase readiness receipt records decisions and deployed revisions. V2 and V3 consume this baseline before any live capacity or placement change.
- M2 controller samples and M2-ws samples are separate populations. M2-ws measured 163 workstation acquisition intervals, with a 66.469 s median. Cargo's lock-message samples measured a different interval. Confirmed in `rust/worker-core/src/cargo_pool_telemetry.rs::LockWaitTracker` and `rust/plangraph-cli/src/fast_check_queue.rs::acquire_slot_with_wait`. A timeout stays an outcome, and lack of an observation stays null. Keep the two wait names separate.
- Run identity comes from the supervisor's saved run ID and executing host, not from its submitter. Lease attempt and cache state come from the paths that make the decision. Classify `seed=hit|miss|not_applicable|unknown` at `cargo_run_target.rs::seed` based on a usable copy, and `warmth=warm|cold|unknown` from the target selected for this phase, independently. Retain the original five native stage names and fast-check phase names.

### State and ownership

- The executing host owns schema-1 stage samples keyed by (execution host, run ID, generation, stage, attempt, phase). Each stores interval UTC ms, monotonic wall ms, CPU seconds or null with reason, queue wait ms or null, seed, warmth and outcome. `native_writer_stage.rs:3–27` supplies the begin/end boundary for writing, fast checks, review, push and final gates. Bind an owned execution scope at the native host boundary, including the native writer path that starts its Codex child in `native_writer_session.rs:79–108`. At both boundaries read the same attempt scope's cumulative CPU milliseconds through a narrow Rust sampler backed by `run/resource.rs:67–107`. The stage producer records the nonnegative delta divided by 1000 only when both samples match the same verified scope and attempt. The monitor in `run/monitor.rs:337` keeps writing the supervised attempt total. Bind the native stage driver to the same verified group identity when supervised and to its own newly isolated scope for direct native launches. Retain the identity through final readout. A stage may include local descendants only when its work is isolated or serialized in that scope. A remotely executed phase measures its own scope on the remote host. Missing, reset or ambiguous counters yield null, and overlapping inclusive phases are reported without summing them. A crash leaves interrupted or missing end evidence. Old records remain readable.
- Extend `session/round_store.rs:9–26` under a sidecar lock covering the read, merge and atomic replacement. Keep the existing round identity and summary semantics. Within each round union stage samples by full key. Identical replay is idempotent and an older or partial snapshot cannot erase a terminal sample or another attempt. The execution-host owner assigns a monotonic revision to provisional samples. A terminal sample seals its key. Conflicting terminal observations fail ingestion with the previous row intact.
- The attended collector builds a schema-1 `completions.jsonl` independently of sampled durations and the round store. Inventory execution-host supervisor terminal records (run ID, attempt and generation). The native lifecycle owner writes an independent schema-1 stage-start marker before invoking each production stage, keyed by run, generation, stage, attempt and phase. Existing run/outcome transitions close those expected entries, without reading the CPU or timing sample stream. Record stages skipped before entry separately. If a started stage has a terminal run outcome and no stage outcome, retain its expected sample with a missing-stage-outcome reason. For fast checks inventory dispatch outcomes and the executing CLI's final receipt, including launch refusal and timeout. Each row binds execution host, run/dispatch ID, generation, attempt, expected stage and phase, start and terminal UTC ms, terminal outcome and source-record digest. Bind remote check IDs to the parent at dispatch. On uncertain dispatch retain an expected completion with a reason until resolved. Deduplicate mirrored records using dispatcher-issued identity and execution-host provenance. `session/round_cli.rs:137–152` currently labels records with the scanning host. Capture and validate the source host from the owned supervisor and dispatch records, and omit unverifiable mirrors from attribution. Each eligible inventory row contributes one to the coverage denominator even when the keyed terminal sample is absent. A conflicting join or unreadable inventory fails the capture. Incomplete runs and exclusions remain visible by reason.
- Replay with `pg-spawnd round-watch --state DIR --digest --bundle DIR`. The attended collector supplies a manifest with producer revisions, UTC window, host aliases, query commands, counts and file digests for completion inventory, saved records, samples and leases. The one-day watchdog evidence below remains a separate contract.

### Call paths

- Instrument the real native host commands and fast-check CLI locally and on the chosen execution host. Bind dispatch and worker receipts using `fast_check_dispatch.rs::dispatch` and `fast_check_fleet.rs::log_attempts`. Initial, resumed and retry attempts have separate attempt keys. Read-only replay takes no lease, launches no process and bypasses the acting watchdog branch.

### Reuse

- Keep `resource.rs::Measurements`, `round_native.rs::rows`, `round_store.rs::upsert`, and `fast_check_readiness.rs::phase` as owners. Attended commit `03ef4f337` identifies the missing source reading. Its Python hunk is frozen, so carry the reading through the Rust records.

### Tests

- `native_writer_records_two_stage_cpu_deltas_in_one_attempt` drives the real native writer command with controlled group readings and a test subprocess, asserting two distinct deltas, explicit missing-attribution output and an unchanged attempt total. `monitor_preserves_attempt_total_with_boundary_reads` exercises the worker supervisor/resource fixture with a missing or recycled group. `restart_keeps_terminal_stage_keys_unique` drives real round ingestion with two attempts, restart and stale partial replay. `round_watch_bundle_keeps_unknown_cpu_and_separates_waits` drives digest replay with zero, missing, timeout and overlapping-stage controls. `round_watch_inventory_counts_mirrors_remote_checks_and_missing_samples` drives collection and replay for a mirrored native run, a remote check and a missing terminal sample counted in coverage. `selected_seed_reports_hit_miss_and_refusal_separately` drives target acquisition. `fast_check_bundle_includes_lease_failure_and_test_start` drives the fast-check command. Each exercises a typed result absent on the base.

### Acceptance and experiment

- Collect one full 14-day UTC observation window. Read legacy and instrumented telemetry on the same recorded workload for paired coverage, and pre-run separate matched fixtures with collection on and off for overhead. Match host, stage and workload class. Benefit is at least 95% qualified terminal records with attributable CPU/phase observations per eligible host/stage and a 25 percentage-point gain versus pre-instrumentation from independent run inventory. Harm is more than 2% median added phase wall time in paired synthetic/controlled host replays or any new admission, timeout or correctness regression from queue/lease and gate records. At least 20 eligible observed runs per host/class, expose exclusions and sample sizes. Adopt collection if both limits pass. Drop on harm and keep old collection. Inconclusive on insufficient samples or mixed evidence, with cap/placement changes held. Retain raw and replayed aggregates with only a scrubbed summary in the repository. Run the card check and the independent synthetic replay, then the bound private bundle for deploy acceptance.

### Non-goals

- No capacity increase, cache rollout or placement policy change. The existing watchdog's limits and acting behavior retain their independent acceptance.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.


## Existing watchdog evidence contract

The prior one-day contract below remains the reference for the shipped watchdog. The archived verifier and original card are at `698c6047f` under this key. References below to its original card and checks describe that historical evidence contract.

### Objective

Verify the shipped fix-round timing and watchdog against one complete day of qualified writer evidence on both incident hosts.

### Decision sources

- This item shipped with PR 1304. The keeper readback still reports open. D-6911 records a full green CI head and D-6914 authorizes deploy with an exact main-CI condition, explicitly leaving a real wait action to be observed. The missing work is evidence. Use one UTC day and the authoritative host-local writer launches/session transcripts and native records to inventory completed rounds independently of the telemetry rows (`rust/pg-spawnd/src/session/round_cli.rs::run`, `round_native.rs::rows`).
- Join each round on host, session/run and round identity, with start/end and binary/source provenance. Count only rounds ending in the declared window. Retain ongoing/out-of-window rounds as exclusions with counts. Record the date, inventory command, query outputs/digests, host aliases, exact revision and exit status. A zero denominator, unreadable inventory or silent skip is a failed evidence window.
- For the stop use the real `round-wait-stopped` event and the matching recorded action and accepted-signal phase for the same owner and wait episode, with a bounded scrubbed command excerpt. An elapsed wait alone cannot witness an action (`rust/pg-spawnd/src/session/round_cli.rs::event`, `round_watch.rs::finish`).

### State and ownership

- On each host take a read-only, synchronized copy of the source inventory, private `round-telemetry/rows.jsonl` and matching action/journal evidence. Keep raw artifacts in the authorized evidence store with digests, exact binaries, run IDs and timestamps. The writer publishes only the scrubbed report and stable artifact identifiers. Do not run an acting watchdog tick or synthetic stop on a real writer (`round_cli.rs::main`, `round_store.rs::upsert`).

### Call paths

- Daily digest uses the existing `pg-spawnd round-watch --state DIR --digest` against a staged copy containing only the joined window's rows. Report the median and share per cause for each host, recomputed from the same matched rows. Collect actual action via the scheduled tick referenced in `src/plangraph/spawner/stall_watchdog.py:356`. The report carries one sanitized watchdog log line and an exact artifact reference (`round_time.rs::RoundRow::to_json`, `round_store.rs::digest`).

### Reuse

- Use the existing reader, attribution categories, native stage intervals and digest. The fixture cases already shipped and remain read-only. Follow the historical evidence pattern in `docs/evidence/LE-PROBE-BUDGET-POST-LANDING-EVIDENCE.md`.

### Tests

- `twenty_minute_wait_on_a_background_test_is_booked_once_as_wait_test` and `a_round_of_only_edits_books_no_wait` drive the recorded transcript reader. `the_scheduled_pass_ends_one_task_blocks_the_second_wait_and_ends_the_session_after_delivery` drives the scheduled command ports. These tests already pass on the landing path. This spec's primary check fails at the bound base because the day-level evidence report is absent.
- Set `ROUND_FROM_MS` and `ROUND_TO_MS` to the UTC day boundaries. The writer supplies the captured inputs for `check_cmd`. The reviewer independently recaptures or verifies their provenance and supplies the inputs again for `heldout_check`. `ROUND_INVENTORY` is a JSON array from host writer launches, `ROUND_ROWS` is the staged stream of actual JSONL rows and `ROUND_ACTIONS` is a JSON array joining journal and accepted-signal receipts. `ROUND_HOSTS` is a two-entry array with exactly `host`, `source_head`, `binary_sha256`, `inventory_command`, `inventory_exit`, `skipped_checks` and `excluded_rounds`. `ROUND_HASHES` is a checksum manifest listing all four inputs, the two verified binaries and the underlying journal, action and host captures. The action join includes host, session, round key, rule, measured wait, wait-call and signal-wait-call identity and accepted-signal flag. Include `at_ms`, a bounded sanitized `journal_line` and its `journal_sha256`, plus `action_sha256` for the raw action. Report one exact entry from that independently joined array. Compare each saved host digest to `pg-spawnd round-watch --state DIR --digest` on the staged rows. Negative controls reject a placeholder, omitted host, altered day or digest, dropped or duplicate round, forged action and changed report totals. Review r1 ROUND-REPORT applied.

### Non-goals

- The code, watchdog limits, signal policy, deployment process and keeper state are outside the write set.

### Acceptance

1. Run the card's `check_cmd` with the captured evidence. It checks all artifact hashes, extracts the verifier below and validates the published report before running the three named existing fixtures. The missing report fails this command at base.
2. Run `heldout_check` with independently corroborated captures. It reads the same published Markdown and refuses an absent or malformed evidence block, an identity mismatch or unmet evidence. The verifier lives in this spec outside the report writer's write set.

The report contains exactly one fenced `json round-evidence` block. Set `utc_date`, `from_ms` and `to_ms` to the UTC window. Key `input_sha256` by `inventory`, `rows`, `actions` and `hosts`. Include both host objects sorted by `host`, enriched with `rounds`, `median_round_min` and `share_pct`. Include the independently corroborated `stop` record. Derive the median and rounded cause shares as in `rust/pg-spawnd/src/session/round_store.rs::digest`.

### Protected report verification

```python round-verify
import hashlib
import json
import os
import re
import sys
from datetime import datetime, timezone
from math import floor
from pathlib import Path
from statistics import median

CAUSES = set(("model_wait model_write test build gate tool_other wait_test wait_build "
              "wait_gate wait_other wait_sleep harness native_turn review push between_rounds unknown").split())


def require(valid, message):
    if not valid:
        raise ValueError(message)


def read(name):
    return Path(os.environ[name]).read_bytes()


def digest(value):
    return hashlib.sha256(value).hexdigest()


def is_sha(value, size=64):
    return isinstance(value, str) and bool(re.fullmatch(f"[0-9a-f]{{{size}}}", value))


def identity(row):
    return tuple(row[field] for field in ("host", "session", "round_key", "started_ms", "ended_ms"))


def nonnegative(value):
    return type(value) is int and value >= 0


def one_decimal(value):
    return floor(value * 10 + 0.5) / 10


def verify():
    report_file = Path(sys.argv[1])
    blocks = re.findall(r"^\x60{3}json round-evidence\n(.*?)^\x60{3}[ \t]*$", report_file.read_text(), re.M | re.S)
    require(len(blocks) == 1, "expected one round-evidence block")
    report = json.loads(blocks[0])
    require(type(report) is dict, "report evidence must be an object")
    start, end = (int(os.environ[key]) for key in ("ROUND_FROM_MS", "ROUND_TO_MS"))
    require(start % 86400000 == 0 and end - start == 86400000, "expected one UTC day")
    utc_date = datetime.fromtimestamp(start / 1000, timezone.utc).date().isoformat()

    blobs = {key: read(f"ROUND_{key.upper()}") for key in ("inventory", "rows", "actions", "hosts")}
    manifest = set(read("ROUND_HASHES").decode().splitlines())
    verified_digests = {line.split()[0] for line in manifest if line.split()}
    input_hashes = {key: digest(content) for key, content in blobs.items()}
    require(set(input_hashes.values()) <= verified_digests, "input digest missing from manifest")
    inventory, actions, hosts = (json.loads(blobs[key]) for key in ("inventory", "actions", "hosts"))
    rows = [json.loads(line) for line in blobs["rows"].splitlines() if line.strip()]
    require(type(inventory) is list and type(actions) is list and type(hosts) is list, "invalid capture layout")
    host_ids = {entry["host"] for entry in hosts}
    require(len(hosts) == len(host_ids) == 2 and {row["host"] for row in rows} == host_ids,
            "both independently inventoried hosts must have rounds")
    require(sorted(map(identity, inventory)) == sorted(map(identity, rows)), "round inventory mismatch")
    keys = {(row["host"], row["session"], row["round_key"]) for row in rows}
    require(len(keys) == len(rows), "duplicate round")
    for row in rows:
        causes = row["causes"]
        require(all(isinstance(value, str) and value.strip() for value in identity(row)[:3])
                and all(nonnegative(row[field]) for field in ("started_ms", "ended_ms", "wall_ms"))
                and row["started_ms"] <= row["ended_ms"]
                and start <= row["ended_ms"] < end, "round outside the declared day or invalid identity")
        require(set(causes) == CAUSES and all(map(nonnegative, causes.values()))
                and row["wall_ms"] == sum(causes.values()) - causes["between_rounds"], "invalid cause totals")

    summaries = []
    for host in sorted(hosts, key=lambda entry: entry["host"]):
        require(is_sha(host["source_head"], 40) and is_sha(host["binary_sha256"])
                and host["binary_sha256"] in verified_digests
                and isinstance(host["inventory_command"], str) and host["inventory_command"].strip()
                and nonnegative(host["inventory_exit"]) and host["inventory_exit"] == 0
                and nonnegative(host["skipped_checks"]) and host["skipped_checks"] == 0
                and nonnegative(host["excluded_rounds"]), "invalid host provenance or missing coverage")
        matched = [row for row in rows if row["host"] == host["host"]]
        totals = {cause: sum(row["causes"][cause] for row in matched) for cause in CAUSES}
        total = sum(totals.values())
        require(total > 0, "zero host digest denominator")
        summaries.append({**host, "rounds": len(matched),
                          "median_round_min": one_decimal(median(row["wall_ms"] for row in matched) / 60000),
                          "share_pct": {cause: one_decimal(value * 100 / total) for cause, value in totals.items()}})

    stop = report["stop"]
    require(stop in actions and stop["rule"] == "round-wait-stopped" and stop["accepted_signal"] is True
            and nonnegative(stop["waited_ms"]) and stop["waited_ms"] > 900000
            and isinstance(stop["wait_call"], str) and stop["wait_call"].strip()
            and stop["wait_call"] == stop["signal_wait_call"]
            and nonnegative(stop["at_ms"]) and start <= stop["at_ms"] < end
            and isinstance(stop["journal_line"], str) and len(stop["journal_line"]) <= 512
            and "round-wait-stopped" in stop["journal_line"] and "\n" not in stop["journal_line"]
            and all(is_sha(stop[key]) and stop[key] in verified_digests
                    for key in ("journal_sha256", "action_sha256")), "unverified watchdog stop")
    require(any((row["host"], row["session"], row["round_key"]) ==
                (stop["host"], stop["session"], stop["round_key"])
                and row["started_ms"] <= stop["at_ms"] <= row["ended_ms"] for row in rows),
            "watchdog stop is outside its matched round")
    expected = {"utc_date": utc_date, "from_ms": start, "to_ms": end,
                "input_sha256": input_hashes, "hosts": summaries, "stop": stop}
    require(json.dumps(report, sort_keys=True) == json.dumps(expected, sort_keys=True),
            "published report differs from the verified captures")
    print(f"round evidence: {utc_date}, {len(rows)} joined rounds on two hosts, verified stop")


try:
    verify()
except (KeyError, TypeError, ValueError, OSError) as error:
    raise SystemExit(f"round evidence: {error}")
```

Ship with: none (V1 produces the baseline required by later trials)
