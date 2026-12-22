# LEG-STATE-REPROBED-SO-NO-LEG-STAYS-DOWN-ON-OLD-EVIDENCE

Outcome. Re-probe legs when availability evidence expires.

- plan_source. LEG-STATE-REPROBED-SO-NO-LEG-STAYS-DOWN-ON-OLD-EVIDENCE item contract, pipeline-plan-1112 and attended-impl-1113. SHA-256 of this item's decision lines in the sb38b status report cb7aff055ada5050b94859134881ed28c6bf44fab916d8108143010f2288afc7
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. dd22321aed98a8da142ef0f2b0aa671fded29d899de1b03c02b57b56d4f352f1
- tree SHA-256. a7cf00e2a01d7ea56e22c6be7e9864a9bb2e2f4542fc4110f039b00b6ab7d272
- evidence_after_deploy. Capture the scheduled unit's per-leg probe timestamps and a review route receipt with the evidence ages. Require every named review leg to have an observed outcome less than one hour old and the free OpenCode probe to pass on a host serving that leg.

## Objective

Have scheduled and on-demand probes replace expired route evidence with a fresh observation of the exact leg.

## Decision sources

Use the host-local SQLite `leg_events` rows and their ordering and scope in `src/plangraph/routing_support/leg_state.py::LegStateStore.leg_status`. Keep exact harness, model, account, combo, quota pool and role/profile distinct. A dated down or limited observation at expiry becomes unknown with the existing explicit `reprobe` disposition and prior evidence. Use the recorded reset and the 30-minute TTL in the attended decision below. Do not let a successful generic liveness call clear a still-authoritative provider quota booking. Keep operator pauses, credentials, catalog eligibility, listener availability, role and family constraints in force. Separate fresh authoritative unavailability from an expired local row. Report an unavailable store or native decision as a scoped infrastructure reason.

Gateway composition currently returns healthy after a stored reprobe at `src/plangraph/routing_support/leg_state.py:806`. The service only annotates fallback reasons, the candidate bridge passes only snapshot errors, and prelaunch can exit before a review probe or reuse an old pass. See `src/plangraph/routing_support/leg_state_flag.py::service_plan` and `src/plangraph/spawner/leg_probe.py::route_probe_scope` and `src/plangraph/spawner/leg_probe.py::before_launch`. The new Rust command owns those decisions in addition to expiry and scheduled dispatch. This supersedes the prior card's fold-only and sweep-only permissions. The later harness-health spec may replace the timer transport while preserving this exact-leg and expiry contract. The Argon review exclusion applies to the registered review roster.

- PLACEMENT-R11-ROUTING-PORT shares the scoped expiry and provider-pool reservation policy when its native executor lands.
- CODEX-AGY-ACP-SPIKE-D6310 requires exact served-model evidence for the AGY ACP probe.

## State and ownership

Preserve the current database, existing row encodings and IDs, reservations, historical observations and active run records. Evaluate legacy rows at read time, with no rewrite or purge. Expiry invalidates a cached pass older than the failure being adjudicated. Keep recovery reservation and cap adjudication in the existing transactions at `src/plangraph/routing_support/leg_state.py::LegStateStore.reserve_quota_reprobe`. Serialize a forced exact-profile attempt across scheduled and routing callers on the same host. The native arbiter must issue bounded ownership keyed by host-local state root plus normalized leg/account/combo/profile. Reuse the reserved provider-pool window for its separate quota purpose. Release ownership after outcome, cancellation or verified owner death, and allow recovery after the deadline only after excluding a still-live attempt. Waiters use their own existing budget and observe the same outcome. A local dispatch fault does not book provider downtime. For a dispatched failure persist bounded, redacted stderr and exit classification using the existing row writer. Record the attempt time even if the failure is already reported. Distinguish a fresh attempt, a reused result and temporary deferral in receipt fields. Existing runs finish through their current runner, and new launches use the activated policy.

## Call paths

1. Add a typed stdin/stdout `plangraph routing-policy leg-liveness` command in `rust/plangraph-cli/src/routing_policy.rs::run` with fold, gateway composition, candidate annotation, prelaunch disposition and scheduled disposition inputs. Return the existing status and evidence fields plus a structured probe reason and an age anchored to the exact matching observation. Keep the Python SQLite query and transport. Replace its fold and the gateway final healthy branch with single native calls per replaced block. An expired local state may survive a healthy gateway response, but may never override a current host, catalog or provider refusal.
2. Apply the native annotation decision in `src/plangraph/routing_support/leg_state_flag.py::service_plan` for both enabled and disabled gateway modes. Carry the structured reason and age from the real status read through the candidate and `src/plangraph/spawner/leg_probe.py::route_probe_scope`. Keep snapshot errors actionable independently of expiry. Expose the age for review route output through the existing result serialization. A pinned leg reads the same disposition at admission even when it has no candidate annotation. Preserve a usable reprobe result when `src/plangraph/spawner/leg_probe.py::read_status` considers the alternate AGY identity.
3. In `src/plangraph/spawner/leg_probe.py::before_launch`, use native disposition before the review/TTL early return and the cached-pass test. When expired, drive the existing probe transport for review as well as writer and bypass older proof. Re-read effective limits and exact provider evidence before admitting. Preserve dry-run, budget, fallthrough and hard refusals. At `src/plangraph/spawner/runner.py:1019` keep MiMo's inline-payload-first behavior and evaluate forced disposition at the host-probe boundary in `src/plangraph/spawner/runner.py:447` after the complete inline payload and its provider bound have passed. Native launches enter the legacy bridge at `src/plangraph/spawner/launch_spec.py:337`; replace that host-probe call with the one-line native boundary for exact-profile admission, after the existing payload and environment are available. For Python pinned, disposable and fallthrough launches in `src/plangraph/spawner/service.py::_spawn`, pass the card's account and combo with the selected profile through one Rust call at the launch preparation seam. A successful passive check does not satisfy an active probe that is due.
4. Use the existing scheduled service and timer. Its CLI enters `src/plangraph/spawner/cli.py::main` then `src/plangraph/spawner/leg_probe.py::probe_many`. Set the service's installed `PLANGRAPH_BIN` explicitly. Pass both writer and reviewer coverage and retain named and review-only invocation compatibility. For a dual-role leg, retain independent profile evidence where review requires a different proof. Drive due stale down and limited observations as indicated by the native decision. Continue past one failure and persist each outcome before advancing. Budget and order the sweep from the oldest actionable observation, with a cursor or equivalent persisted ordering from observation times. Keep the 15-minute schedule and fit the whole sweep under the existing service deadline, or resume fairly in the next cycle. Keep management-key check and JSON result shape.
5. Keep `src/plangraph/spawner/leg_probe.py::probe` as the existing transport seam. Replace profile selection with a native call and run an AGY ACP probe via the new native probe module using the exact selectable ID reported by that session and the registered effort. Treat a model listing, wrong ID or fallback as failure. For legacy OpenCode free, run the same executable and provider-qualified model as a writer smoke and record that profile expressly. If a tool-capable review proof is separately required, use that admitted profile and keep its outcome independent. OpenCode Go uses its own provider identity. Codex and MiMo use their registered executable/profile. Never re-enter launch admission for the synthetic probe itself.

## Reuse

Use `LegStateStore.record_probe_fail`, `LegStateStore.record_probe_pass`, `LegStateStore.reserve_quota_reprobe` in `src/plangraph/routing_support/leg_state.py`, and the existing deadline, cancellation and redaction in `src/plangraph/spawner/leg_probe.py::probe`. Port only replaced decisions. A Python edit consists of removals and the single direct call into Rust at each replaced seam, with existing transport and callers retained. The same command and result types serve scheduling and route admission. Dispatch this before the later placement and harness-health ports or reconcile their overlapping cards before dispatch.

## Entry points

- E1. Run a real review route and launch through the service and native bridge.
- E2. Run the shipped scheduled systemd ExecStart through the existing probe CLI.

## Tests

- X1. E1, changed. cargo target review_probe_path::liveness::expired_gateway_leg_forces_fresh_review_probe. Asserts B1's observable result. New test in new file `rust/pg-spawnd/tests/review_probe_path/liveness.rs`. It uses a production service route and launch, with a healthy gateway and a seeded 30-day-old 429 plus an older pass. Assert a candidate with age, a real fresh attempt before launching, exact profile, a live pass and preserved rank. Run on enabled, disabled and hand-pinned paths, including the native launch bridge.
- X2. E2, changed. cargo target review_probe_path::liveness::scheduled_service_probes_registered_profiles. Asserts B2's observable result. New test in new file `rust/pg-spawnd/tests/review_probe_path/liveness.rs`. It consumes shipped ExecStart, uses controlled executables, covers AGY ACP and free OpenCode, Go, Codex and MiMo, and records an exact AGY failure with redacted stderr while remaining legs finish. Include a served free writer profile and an unrelated missing harness.
- X3. E1, changed. cargo target review_probe_path::liveness::route_retains_fresh_provider_booking. Asserts B3's observable result. New test in new file `rust/pg-spawnd/tests/review_probe_path/liveness.rs`. It drives real route and prelaunch at the deadline boundary, with an active cap, past reset, missing reset, dry run and unreadable state. No launch may bypass an active cap.
- X4. E1, changed. cargo target review_probe_path::liveness::parallel_routes_share_due_probe. Asserts B4's observable result. New test in new file `rust/pg-spawnd/tests/review_probe_path/liveness.rs`. It drives two actual admissions plus a scheduled tick, one timeout and the next attempt. Require one probe for the exact key, no shared lease across unrelated profiles, and budget/cleanup evidence.

The route fixtures must supply an admissible card and family, current base and build target, clean cwd, served catalog and working credentials. The pin and native bridge must pass the existing scoped availability check and the required review payload, since a hard hold or a missing diff can exit before the test observes a probe. For the scheduled fixture, run the service ExecStart with both flags and stage at least one discoverable executable so probe_many passes its all-missing early return. Isolate environment and state. Keep one intentionally missing executable to check that its failure stays local. Inject time, SQLite data, provider replies and harness execution at the existing external boundaries. Do not replace the route, disposition, prelaunch or scheduler functions. Build the policy CLI before running the pg-spawnd integration target. Locate it through `rust/test_support/python.rs::cargo_binary` as `rust/pg-spawnd/tests/review_route_policy.rs::planner` does, and require the fixture to use that executable. Check that `plangraph route --role review --json` carries probe ages. The pinned tests in the same target continue to drive the real service command.

## Non-goals

Provider ordering, effort selection, removal of explicit operator excludes, new liveness database and real seats during implementation.

## Attended decisions

- attended-impl-1113 kept each live provider cap through its valid reset while allowing separately due liveness probes. Without a valid reset use the 30-minute TTL. A past valid reset has expired. An ordinary down observation expires at the earlier valid reset or TTL.
- attended-impl-1113 authorized deletions and one direct Rust invocation per replaced Python seam.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep an expired candidate and obtain fresh exact-profile evidence before any launch. | X1 |
| B2 | E2 | Exercise the selected harness profiles and retain the independently reported failure and stderr. | X2 |
| B3 | E1 | Retain a live provider cap and re-probe expired evidence without making dry runs write. | X3 |
| B4 | E1 | Converging route and timer attempts share one exact-profile probe and recover after timeout. | X4 |

Run the card's exact production-path cases, then capture the named deployment evidence. Resolve the docs-map placeholders against the source paths in the tree using `CONTRIBUTING.md:518`.
