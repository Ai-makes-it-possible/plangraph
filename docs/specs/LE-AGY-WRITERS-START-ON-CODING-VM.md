# Place plan-order writers on eligible workers before the controller

plan_source: Keeper digest for plangraph:LE-AGY-WRITERS-START-ON-CODING-VM and D-6731. Imported from 7dd88b79f, with router/DECISIONS.md rules 3.99 and 3.100 (D-6967 and D-6969).
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: cb27dd3901dc8c5331e533ad4e58d55df93269c12edd542e44ed66b5c977a86e
tree SHA-256: 07a2eca22a895cf6d5b829fac76e487d198035ef007d6eb4694c44a8543c0cd2
evidence_after_deploy: Capture the deployed plan-order caller, source-matched worker revision, placement reason and destination execution record for a real agy writer.

## Objective

Launch plan-order agy, native Codex and Claude writers through one repository command that admits an eligible worker before considering the controller.

## Decision sources

- D-6731 described five agy writer refusals at the controller's full Cargo target. Rules 3.99 and 3.100 subsequently replaced fixed controller placement with load-balanced placement from fresh measured RAM, CPU and disk. Enforce the repository scope, configured floors, installed harness, target availability and current launch policy before ranking. Among eligible worker hosts, select the greatest available memory above floor after promises and use configured registry order for ties. The controller is last resort only after every worker is definitively ineligible or refused, and only if the controller passes its own floors. Its local disk cap cannot refuse work already admitted on a worker. Use current operator harness policy when Claude is gated.
- Build candidates with `rust/worker-core/src/package_placement.rs::load_for_role` for implement, from the configured host registry, state and tick time. It takes the latest host-matched fleet-series sample and `Record::read` readiness and refreshes the local sample. Use the resulting full candidate for RAM, cores/load, disk, freshness, reachability and harness readiness via `::refusal`, `::ranked` and `::placement_reason`. The compact placement admission report is observation only. Apply registry policy caps, subtract held memory in the admitted snapshot, mark the controller as fallback and leave preferred_host unset for this intent. Order input by configured registry order for stable ties. The imported review required the B14 resource-policy and LE-SEAT-RUN-CARRIES-ITEM-KEYS-AND-HEAD prerequisites, installed readiness and external caller cutover. Confirm those interfaces and evidence before activation. The base already has shared Rust ranking and the Python chooser, so use the available Rust interface instead of reproducing the imported Python policy.
- Preserve the earlier design review's requirements for verified repository registration, exact payload and harness, a single selected destination on an ambiguous start, and fixture assertions at the actual transport. An ambiguous acknowledgement is distinct from a definitive refusal.

## State and ownership

The public wrapper owns no state beyond validated input and the returned receipt. The existing spawner owns forwarding markers, checkout and run state. The destination checks capability and registered checkout again before running. Preserve exact card keys and requested checked-out head across forwarding and restart. Each requested placement records host, reason and measured memory headroom. Definite failure may advance to the next eligible worker after cleanup. Once acknowledged or uncertain, keep that host and do not attempt another launch. Preview uses the same sample and selection inputs and creates no bookings, checkouts or remote execution.

## Call paths

1. Add `plangraph spawn-writer --card FILE --prompt-file FILE [--wait SECONDS] [--dry-run]`. Pass the validated card and exact prompt bytes using the established spawner transport and implement role. Carry a typed worker-first intent via the launch card, validated at the admitted repository boundary. No caller host, command or bypass flags. An accepted card chooses the admitted harness via the existing routing/card rules. Native Codex continues into its existing Rust lifecycle, while agy and permitted Claude use their current harness execution paths.
2. The current `src/plangraph/spawner/seat_spawn.py::admit` may take a healthy local shortcut, and `src/plangraph/spawner/overflow.py::decide` has separate Python ranking. Move the chooser operation to Rust around the existing readiness and ranking owner, keeping the existing decision shape for other callers. Replace the Python chooser body with one invocation and deletions. At the shared admission boundary invoke the Rust worker-first branch before any local shortcut for the typed intent. Include chooser preview, path-specific launch guards and named destination refusals. Pass the existing measured inputs and registered identity, preserve the established compatibility matrix, and reuse the forwarding/staging path `overflow.py::remote_spawn`. Convert the affected Python launch selection block to one invocation plus deletions under D-7207.
3. The plan-order caller cuts over to the installed command as an attended deployment action outside this repository. Save the destination record and original output to the same rollout evidence. Confirm active readiness on both the calling and executing hosts.

## Reuse

Reuse `rust/worker-core/src/host_overflow.rs::spawn` for ordered actual attempts, as in `rust/worker-core/src/bin/pg-package-host.rs` with `rust/worker-core/src/host_launch.rs::launch_with_state` and the existing destination adapter. Started returns the receipt. Only Refused advances. Waiting holds the current selection. Uncertain returns the attempted host and ambiguity from the adapter and terminates. Preview uses the same policy and `package_placement::choose` without calling spawn. Retain the existing resolver, wrapperless callers, destination-side admission, transport and placement writeback. Duplicating the external handoff script would leave two entry points.

## Tests

- `spawn_writer_requests_placement_and_preserves_the_admitted_harness` drives the real CLI with three admitted harness fixture cards, captures role, typed intent, exact JSON and prompt bytes and checks the structured preview/receipt, correct errors and zero preview launches.
- `agy_writer_prefers_ready_worker_over_a_healthy_controller` reaches the existing spawner transport. Cover real selection from fake readiness for multiple workers, stale/unready rows, tie order, an over-cap controller, explicit last resort and an ambiguous remote acknowledgement. The base may choose local before testing eligible workers.
- `native_codex_and_claude_use_the_same_worker_first_admission` checks successful transfer, original harness discriminator and identical ranking through the same entry. A disallowed harness, repository mismatch or uncertain host acceptance yields no alternate dispatch.
- The ignored Rust acceptance test `live_plan_order_launch_executes_on_the_selected_worker` reads only the pre-recorded attended JSON artifact named by `PLANGRAPH_WRITER_LIVE_EVIDENCE`. It does not launch a writer. The offline card command excludes this target. The separately selected `--ignored --exact` run fails on an unset environment variable, malformed evidence or skipped proof and validates the attended evidence object including source revision, installed heads, readiness, launch result and same-id destination attempt. Require actual execution, no skipped host in the requested roster and an agy destination worker.

## Non-goals

Changing fleet policy, external script contents, new host aliases and turning off controller safeguards are outside this implementation.

## Acceptance

Run the card command. After the caller migrates and the disposition is authorized, capture one actual agy writer from the normal plan-order path. Run `PLANGRAPH_WRITER_LIVE_EVIDENCE="$EVIDENCE" cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test writer_launch_live -- --ignored --exact live_plan_order_launch_executes_on_the_selected_worker` and require exactly one passing test. The caller result and destination record must match the run id, registered repo and selected worker, and include the readiness and placement proof. A controller execution, preview or origin-only receipt cannot close the incident.
