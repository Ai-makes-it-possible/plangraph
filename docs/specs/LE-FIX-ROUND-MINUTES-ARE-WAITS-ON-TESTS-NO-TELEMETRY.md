# LE-FIX-ROUND-MINUTES-ARE-WAITS-ON-TESTS-NO-TELEMETRY

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V1, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V1.
base commit: main (9b942c361cfe597f91bce5c4d73be8ab06c5d430) after phase-1 functional readiness.
card SHA-256: c5f8a412a1908c1b12a12e31b3958a82cafbe3271e63205355b4bb1a6a60ba7b
tree SHA-256: d3d900ec774ab573ebbc3ec6936d98985e38282272853c058271097ffbf8e040
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Measure resource use and Cargo and fast-check phases by execution host and stage over a complete two-week baseline.

## V1 instrumentation and baseline

### Decision sources

- Accepted plan §4 V1, §7 and D-a. Start after functional readiness of §§3.1–3.4 on main under D-z. The phase readiness receipt records decisions and deployed revisions. V2 and V3 consume this baseline before any live capacity or placement change.
- M2 controller samples and M2-ws samples are separate populations. M2-ws measured 163 workstation acquisition intervals, with a 66.469 s median. Cargo's lock-message samples measured a different interval. Confirmed in `rust/worker-core/src/cargo_pool_telemetry.rs::LockWaitTracker` and `rust/plangraph-cli/src/fast_check_queue.rs::acquire_slot_with_wait`. A timeout stays an outcome, and lack of an observation stays null. Keep the two wait names separate.
- Run identity comes from the supervisor's saved run ID and executing host, not from its submitter. Lease attempt and cache state come from the paths that make the decision. Classify `seed=hit|miss|not_applicable|unknown` at `cargo_run_target.rs::seed` based on a usable copy, and `warmth=warm|cold|unknown` from the target selected for this phase, independently. Retain the original five native stage names and fast-check phase names.

### State and ownership

- The executing host owns `round-telemetry` samples. Reuse upsert by round and add sample keys `(host, run_id, generation, stage, attempt, phase)`. Each sample records schema 1, interval UTC ms, wall ms, CPU seconds or null, queue wait ms or null, seed, warmth, and outcome including timeout, refused or interrupted. Timestamps from a worker monotonic clock back elapsed values. Group CPU is the measured delta including descendants, bounded to that interval. If the sampler cannot make that attribution, store null and a typed reason. Report inclusive phase measures separately so a parent and child are never added together. Existing readers tolerate missing fields in old records. A crash leaves interrupted or missing end evidence and cannot produce a zero measurement or duplicate a terminal sample. Existing lease acquisition and release stay in their owners.
- The operator supplies `--bundle DIR` to `pg-spawnd round-watch --state DIR --digest --bundle DIR` for offline replay. The evidence collector produces a hash manifest with revisions, windows, host aliases, query commands and counts, saved native/seat records, stage and lease samples and an independent completion inventory. Raw data stays private. The old one-day watchdog regression evidence in this spec remains independent of the V1 trial.

### Call paths

- Instrument the real native host command path, worker group terminal sampler, Cargo target acquisition, and fast-check CLI locally and on the chosen execution host. Initial, resumed and retry attempts have separate attempt keys. Read-only replay takes no lease, launches no process, and does not run the acting watchdog branch.

### Reuse

- Keep `resource.rs::Measurements`, `round_native.rs::rows`, `round_store.rs::upsert`, and `fast_check_readiness.rs::phase` as owners. Attended commit `03ef4f337` identifies the missing source reading. Its Python hunk is frozen, so carry the reading through the Rust records.

### Tests

- `round_watch_bundle_keeps_unknown_cpu_and_separates_waits` drives digest replay with zero, missing, timeout, overlapping stage and duplicate-generation fixtures. `restart_keeps_terminal_stage_keys_unique` drives native record restoration and round ingestion. `selected_seed_reports_hit_miss_and_refusal_separately` drives real target acquisition and failed copy. `fast_check_bundle_includes_lease_failure_and_test_start` drives the fast-check command. Each asserts new typed output missing on the base.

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
