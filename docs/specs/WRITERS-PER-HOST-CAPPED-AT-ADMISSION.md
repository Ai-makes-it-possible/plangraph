# WRITERS-PER-HOST-CAPPED-AT-ADMISSION

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V2, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V2.
base commit: main 9b942c361cfe597f91bce5c4d73be8ab06c5d430; named readiness and live dependencies apply.
card SHA-256: 8aeefeb49ca7ab78c4d67516cff91a3d9ed0b4207532be395e56969b8ea47730
tree SHA-256: a7d914d7e3c61194f4c609bc47106aa781eb32470ca8e8957d55037fb2aed90f
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Use the feeder to compare approved workstation writer limits 3, 5 and 8 against current capacity.

## Decision sources

- Accepted plan §4 V2, §6.2 and §6.5, §7, D-7251 and B19. Start from main after V1 telemetry is available. Changes to live feeder admission require the owner's separate, recorded V2 grant and absolute p90 limit. Propose the stricter of the accepted absolute limit and baseline p90 plus 10%, with 10% as the allowed relative degradation pending the absolute decision. Neither a grant for V3 nor a synthetic fixture authorizes V2.
- Use `deploy/feeder/policy.toml` and the private site policy passed to `feeder/runtime.rs::load_policy` for the control. In a granted arm clamp eligible writer headroom by arm minus active host writers and the existing lower RAM/disk/CPU/quota/due/admission limit. Unknown or stale live occupancy suspends the arm. `d2a3ff320` on attended alpha implements the measured headroom seam: cherry-pick if still missing, scoped to the production feeder; preserve existing private host mappings. M2-ws §4's running intervals and lease counts are evidence about the comparison, not policy.

## State and ownership

- The feeder owns the active arm under its existing live tick serialization. The operator supplies a private, approved, schema-1 window receipt with cohort, workstation alias, chosen arm, lower/upper UTC timestamps, baseline digest, approved absolute p90 milliseconds, and decision reference to the site authority. Feed validates receipt and policy revision before each live tick. Save arm, effective cap, exclusions, policy digest and stop cause in the existing feeder decision stream. Once an arm is stopped it cannot reactivate on retry or restart. Already running writers finish under their existing ownership. Dry-run/replay reads supplied `--bundle DIR` and takes no activation lease or writer claim. Write only scrubbed aggregate evidence.

## Call paths

- `plangraph feed --once` and the existing feeder loop both pass through `feeder/runtime.rs::run` and `capacity.rs::apply`; replay uses the same capacity inputs and decision evaluator without entering launch/claim. Recheck an expired/stopped plan before releasing a pending launch reservation. Keep the existing rollback to control policy on missing eligibility, phase end and stop. No review seat is launched or counted by this change.

## Reuse

- Extend `feeder/mod.rs::writer_limit`, `capacity.rs::apply`, and the feeder's emitted capacity reason. Source attempts and lease outcomes from V1 JSON, observed accepted green item heads and first required gate results from the keeper/CI bound head records, and OOM from attributable terminal outcomes corroborated by the host. The private evidence manifest binds all query outputs by digest.

## Tests

- `live_trial_caps_apply_after_measured_headroom` drives production feeder decisions at 3/5/8 and baseline, with independent lower physical headroom and active work. `feed_trial_stops_on_oom_timeout_or_expiry_across_restart` drives live tick with synthetic state and proves immediate future admissions return to control. `feed_trial_replay_requires_matching_grant_and_window` drives CLI with absent, expired, wrong-host and mismatched-grant inputs, plus dry-run with zero claims. These behaviors are absent on the base.

## Acceptance

- Use two weeks of blocked switchback across four arms, matching weekday/UTC shift, queue class, reviewer load and deployed revision. Randomize blocks before observing outcomes and preassign each completed item to the arm at admission. Count deduplicated green item heads/day and p90 first-required-gate duration with failures/censoring reported. Require at least 10 eligible terminal writers and five occupied blocks per arm and at least 10% more green items/day over control. Compare per-writer lease timeout rate against control from same scope, and stop on one attributable OOM, any rise in lease timeout rate, or breach of the authorized p90 ceiling. Among passing arms take most green items/day, ties to lower cap. Drop failing arms, retain current cap on inconclusive data. Run card checks and publish before/after, workload, costs, and stop decisions from the private replay.

## Non-goals

- V3's host ranking and worker/resource safety floors are owned by their current policies.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. The candidate's legacy capability-registry hunk stays with S1/DUP-GATES. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: none (V3 has a separate live permission and uses the placement path)
