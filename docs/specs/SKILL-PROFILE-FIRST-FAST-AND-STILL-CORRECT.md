# SKILL-PROFILE-FIRST-FAST-AND-STILL-CORRECT

- plan_source: Accepted pipeline plan v1.1, §5 F7, §§7 and 12; MAP2 F7, keeper done criteria and R5 §4.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after F1; F1 orders delivery only).
- card SHA-256: a3f05d14d4f6ca59c720a7f566190dc9652c6ae72be8d967ef25619c13b9682d
- tree SHA-256: 065336605518471d3536cb5d2422bdebb868c87064ad58f4125da89bf63892ee
- evidence_after_deploy: Attach paired capture summaries for the same workload with an output equality receipt and a list of unavailable metrics.

## Objective

Capture one command's resource use and host traits in a versioned report suitable for an equivalent before and after comparison.

## Decision sources

R5 §4 matches the current output-comparison procedure in `skills/profiling/SKILL.md` and the configured traits in `rust/worker-core/src/host_profile.rs::HostProfile`. The command accepts argv after the delimiter and records monotonic wall time, process CPU user/system time, peak RSS and disk input/output with explicit units. On Linux use child resource usage at wait and label its scope as waited child plus collected descendants. Forked work that outlives the child is outside that measurement. Sample network RX/TX and disk device bytes where available from kernel counters immediately before and after, explicitly labelled as host deltas. Sample GPU utilization and memory through an available device probe, labelled with its scope; retain the sample times and peak observed memory. Fields are tagged measured with units and source, or unavailable with stable reason (unsupported, permission, missing device, invalid sample or counter reset). Zero is reserved for an observed zero. The effective configured traits use the existing optional host profile; detected OS, architecture, logical CPU count and RAM use platform probes. Keep repository paths, environment values and raw hardware identifiers out of the report.

## State and ownership

The capture process owns one child and one output write. Probe failures mark fields and preserve child execution, but output publication or launch failure produces an explicit nonzero wrapper exit. Write complete JSON atomically using the existing private writer. Preserve the observed child status including signal and timeout if present. Release handles on error and on completion. An interrupted capture cannot masquerade as a completed one. The report retains argv shape via a caller-supplied workload ID plus argv digest; privately captured streams remain separate.

## Call paths

The operator runs `plangraph profile capture --out FILE -- COMMAND ARG...` twice for the same pinned fixture, captures expected output separately and verifies exact equality or the existing preregistered numeric tolerance before comparing resource use. This is a local CLI with no service start or scheduler path. Unsupported platforms execute the child and mark unsupported counters.

## Reuse

Use `rust/plangraph-cli/src/site/host_profile.rs` and `rust/worker-core/src/host_profile.rs` for configured traits, and `rust/worker-core/src/run/record_io.rs::atomic_write_private` for publication. Keep the existing profiling skill workflow for identifying CPU hotspots.

## Tests

- `profile_capture_reports_metrics_and_equivalent_output` invokes both captures through the CLI against two equivalent synthetic implementations and checks output digest equality, measured wall/CPU/peak, trait attribution, counter units, and network/disk/GPU scope.
- `profile_capture_distinguishes_zero_missing_and_failed_child` runs the CLI with deterministic probe fixtures for observed zero, unavailable devices, resets and permission failures, and exercises failed command status, signal and invalid output publication. On main both cases fail because the command is absent.
- Existing host-profile and skill lint expectations are preserved. Run the existing skill checks and verify the current AGENTS index and docs map still point to the skill.

## Non-goals

Fleet collection, build or job scheduling, full-system attribution, and interchangeable comparison of host-level and per-process counters.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test profile_capture`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

The existing capabilities table is carried by phase-1 alpha (`b4857ed62`). Extend that table once it is on the writer base. The discovery and test logic has no dependency on the table.

Ship with: none (standalone measurement command)
