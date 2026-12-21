# WORK-COPIES-REAPED-AND-SPACE-BALANCED

plan_source: Supplied WORK-COPIES-REAPED-AND-SPACE-BALANCED digest and disk incidents. Requires WORK-COPY-REGISTRY-ALL-HOSTS.
base commit: 00bd13543
card SHA-256: 5f964fb073a702c8ab14f9014d26610110fbba19ef2c8400ed04bc4cc25e4f00
tree SHA-256: 97b92e6d4e67554cb4b46235415a348f988b496284499457f0e9d6b74dc6befd
evidence_after_deploy: Capture one ordinary hygiene interval across all enrolled hosts, with writer, train and review eligibility and removal receipts. Capture per-project usage and one day of per-device floor observations.

## Objective

Reap eligible registered work copies within one hygiene interval and withdraw pressure-bound hosts before placement exhausts their drives.

## Decision sources

Main already exposes reaping and per-project usage through the public work-copy module and a systemd hygiene timer and per-project action rows. Extend the existing pass. A writer needs verified terminal ownership and a durably published exact head. Interpret the digest's historical alpha wording using AGENTS.md's current policy: the verified publication can be a durable writer PR ref or containment on main. A train needs a terminal landed or dropped receipt, and a review needs the recorded verdict or authoritative terminal disposition if the owner explicitly approves that case. All removable copies must pass current dirty/unpushed, run, pin, process, unit and protected-project checks. Use configured profile floors and the existing high-water calculation. Never treat failed telemetry as a healthy sample.

## State and ownership

Reuse the database row and checkout mutation lock. Revalidate identity, publication and protection at apply after the report. Only a completed deletion advances the registry removal state. A crash between disk removal and state update reconciles as vanished and is reported. Run target directories follow their existing end/lease checks. Report reclaimed bytes and per-project observed bytes, with completeness or refusal per device. Treat an incomplete process inventory as a refusal for destructive work, preserving the read-only diagnostics described in the hygiene spec.

## Call paths

E1 extends the existing hygiene timer's pass and its dry-run output. E2 applies the disk gate to package placement before queue dispatch. A configured alternate disk may admit if it has room and host policy permits it. E3 uses project_usage for periodic reporting and the existing work-root --usage listing. The ordinary worktree reaper retains its separately approved abandoned-head flow.

## Reuse

Call rust/worker-core/src/work_copies/reap.rs::reap_disposable and reuse project_usage in the hygiene binary (both re-exported by work_copies). Reuse rust/worker-core/src/work_disks/placement.rs::below_high_water and the existing host placement refusal path. Keep workroot selection in its owner.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 E3 | B1 | `rust/worker-core/src/work_copies_tests.rs` | changed | `hygiene_reaps_terminal_writer_train_review_and_reports_kept_copies` | Exercise one hygiene pass over three eligible kinds plus a live, unpushed, protected and probe-unavailable copy. Verify exact registry dispositions, one logged removal per eligible copy and usage by project. Fail the selected case when the required PostgreSQL fixture is unavailable. |
| X2 | E2 | B2 | `rust/worker-core/tests/package_placement.rs` | changed | `pressure_withdraws_host_until_current_sample_recovers` | Present a high-water, stale and recovered sample. Require the dispatcher to skip the unsafe host, choose an eligible host, and readmit only from a current healthy sample. |

## Non-goals

Protected projects retain their owner-authorized cleanup. Any live checkout migration needs an independent design.

## Acceptance

Run the card command with the PostgreSQL fixture available. Live, show writer, train and review removal within one timer interval of eligibility and show logged refusals for preserved copies. Report every configured drive's minimum headroom over a full day and usage per project per host.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one pg-worker-core --features test-support --lib hygiene_reaps_terminal_writer_train_review_and_reports_kept_copies; one pg-worker-core --test package_placement pressure_withdraws_host_until_current_sample_recovers'
```

## Open questions

- Q1. When an idle copy occupies a pressured drive, should hygiene reap eligible copies only or also migrate retained copies with an ownership transfer? Default: reap eligible copies and rebuildable caches first, defer retained-copy migration until a separate authorization.
- Q2. For WSL-only deployment, test leftover Windows ACL handling through a separately approved feature-enabled lane or Windows owner remediation of historical copies? Default: owner remediation for historical copies and keep the existing conditional ACL logic, coordinated with WINDOWS-NATIVE-SUPPORT-DISABLED-WSL-ONLY.
