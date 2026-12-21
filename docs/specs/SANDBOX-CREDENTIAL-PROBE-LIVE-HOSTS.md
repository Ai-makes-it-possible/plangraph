# SANDBOX-CREDENTIAL-PROBE-LIVE-HOSTS

- plan_source. Supplied keeper contract for `plangraph:SANDBOX-CREDENTIAL-PROBE-LIVE-HOSTS`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `d75b471724eca27909ed07b72a482b97efe1036d6da693f73b5a6dd125258e03`.
- tree SHA-256. `138da8810c10849c2c9e7d0175325dd2427df6a6b65bbdbab64fc3857653221d`.
- evidence_after_deploy. Three sanitized per-host records from the installed release.

## Objective

Record the deployed credential-isolation probe result on each of the three named fleet hosts.

## Decision sources

Run after the parent isolation feature is merged and installed. A binary that is unavailable before installation leaves the live check pending. The base CLI parser at `rust/worker-core/src/bin/pg-host-readiness.rs::run` does not expose this probe.

## State and ownership

The authorized host owner executes the deployed command from the writer identity on the controller, secondary worker and workstation. The probe handles the real configured path inventory. Capture classifications and exit code only, then redact operational paths from the repository report. Keep any exact diagnostic needed for routing in approved host evidence.

## Call paths

On each named host invoke `pg-host-readiness --credential-probe`, with `--codex` only when selecting the intended installed binary. A denied config directory plus an unreadable control fails E1. Supported platform limits follow B1.

## Reuse

Use the parent probe and existing configuration inventory in `src/plangraph/config/secret_paths.json`. The older host-readiness spec draft is input. Replace its off-base citations with the current parser anchor and the explicit parent dependency.

## Tests

The acceptance observations below run against the requested evidence source.

- E1. Run the installed probe and verify `ISOLATED`, the config-directory denial, a readable control and exit zero.
- B1. If the probe exits one, verify and record the exact WSL, AppArmor or old Codex profile limitation with sanitized diagnostic output.

## Non-goals

This slice produces live evidence. Product code, deny policies and deploy units are owned by the parent.

## Acceptance

Record exactly one row per host role with role, status, UTC, installed revision, exit, probe classifications and blocked reason or evidence reference. Record an allowed BLOCKED status only with the exact platform limitation. Run the card command against the report, then verify each row against E1 or B1.

Run `awk -F '|' '/^\| (controller|worker|workstation) \| (ISOLATED|BLOCKED) \|/ { if (seen[$2]++ || NF < 8 || $0 ~ /\|[[:space:]]*\|/) bad=1; n++ } END { exit !(n==3 && !bad) }' docs/evidence/SANDBOX-CREDENTIAL-PROBE-LIVE-HOSTS.md`.
