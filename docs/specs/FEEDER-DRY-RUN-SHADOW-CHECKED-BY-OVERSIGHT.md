# FEEDER-DRY-RUN-SHADOW-CHECKED-BY-OVERSIGHT

plan_source: Keeper digest, D-7220, and the feeder shadow tranche f23e983a.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 8482c3a1e9e7b4e59c8bb1f35741673094f966522e79430fd5cadb0b5e844291

tree SHA-256: 850270dae6cdca350ec263a912820363818b615d49f7718977b86742163c7af0

evidence_after_deploy: On every registered feeder host, attest one installed due tick and one attended all-host comparison over the following 30 minutes. Include a no-launch and no-claim readback.

## Objective

Make every scheduled feeder decision observable as a dry-run proposal or refusal and surface placement disagreements from every feeder host during attended oversight.

## Decision sources

D-7220 remains in force. The shipped service already sets dry-run, shadow recording and live facts in deploy/systemd/pg-feeder.service. The attended checklist already calls for a 30-minute comparison on every host in skills/plangraph-oversight/SKILL.md:63. Keep live facts as read inputs. Use the existing policy, Keeper eligibility and slot rules from rust/plangraph-cli/src/feeder/runtime.rs::decide and rust/plangraph-cli/src/feeder/workflow.rs::tick, with the kill switch passed through as a reported deployment hold in dry mode. The production command rejects any request whose normalized mode can launch before contacting the claim or spawn doors, even if the local hold file is absent. Preserve the dry-equivalent `plangraph feed --once --live-facts --readback` in runtime.rs:82 and docs/writer-feeder.md:305. It can read live inputs and report the full decision with the kill switch present. It cannot claim, reserve, launch, release or publish a scheduled shadow sample. Authorization to lift the production freeze belongs to the operator.

## State and ownership

Extend the existing local atomic shadow file in rust/plangraph-cli/src/feeder/shadow.rs::record. Record one timed observation per installed invocation, including terminal policy/source failures, a stable reason code, canonical host, every proposed batch, and attributable idle places and refusals. Add an outcome class to the existing Shadow row with values proposed, refused, excluded or unavailable. Missing class in older rows means legacy coverage. The per-host projection never treats an unavailable sample as an evaluated proposal or as proof the unit is healthy. Readers accept old records. A missing commit of the observation makes the tick fail visibly. A dry tick makes zero claims, reservations, launches or releases. Failed or missing source data stays incomplete, including stale quota and an unavailable landing-backlog source. A fresh terminal failure remains visible beside successful samples. Keep the 30-minute window inclusive of the cutoff and exclude future rows.

## Call paths

The shipped unit invokes the native feed command. Through rust/plangraph-cli/src/feeder/runtime.rs::run, preserve structured refusals and record outcomes even when decision construction fails. Through rust/plangraph-cli/src/oversight/checks/feeder_shadow.rs::evaluate, compare the latest window to real writer placements. Extend the report to show failed ticks even when another tick in the window proposed work, and surface any feeder-origin live writer as an alarm using the native run's attributable feeder evidence, including active writers that started before the comparison window. Unattributable origin is an explicit coverage gap. Through rust/plangraph-cli/src/oversight/collect.rs and the existing all-host inbox, show each scheduled host's freshness and missing coverage, including the local host. Export checkpoint evidence independently of findings. The check emits only active conditions; separate keys clear after covered healthy passes. A complete native-run inventory can clear a live alarm even while the shadow source is unavailable. The attended skill consumes that output on each pass and verifies the effective unit, including overrides.

## Reuse

Keep the current sorted host and item-set comparison, rejection of dry, queued and remote-origin duplicate records, and idle reasons in feeder_shadow.rs::comparison. Use the existing oversight runner, collection inventory and inbox.

## Tests

- feeder_safety::a_scheduled_policy_failure_is_recorded_without_mutation drives the built feed command with the shipped flags, a kill switch, and a malformed policy. Require the new unavailable outcome and a typed reason, and assert zero write-door calls. A non-dry production call with no switch file must also refuse before mutation. Drive the documented readback command with both switch states and assert zero write-door calls and no shadow sample. Preserve the existing rejection of `--readback --record-shadow`. A valid policy under the same switch records the full counterfactual and zero write calls.
- oversight::feeder_shadow_exports_failed_ticks_and_missing_host_coverage drives the normal comparison and all-host inbox with a healthy host, a failed tick next to a healthy tick, and an absent host. Assert wrong-host differences, refusal reasons, idle places and a live feeder placement alarm. `feeder_shadow_alarm_clears_and_notifies_again` verifies healthy evidence, an older active writer, acknowledgement, clear and renewed notification. `healthy_remote_feeder_coverage_does_not_depend_on_findings` exercises the remote protocol and freshness.

## Non-goals

Live rollout, placement changes, and a second report store are outside this slice.

## Acceptance

Run the card command and verify effective service arguments, zero dry mutations, and all-host disagreement and coverage output using the installed timer and attended pass.
